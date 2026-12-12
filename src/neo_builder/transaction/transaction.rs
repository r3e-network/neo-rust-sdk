use std::{
	hash::{Hash, Hasher},
	time::Duration,
};

use base64::Engine;
use getset::{CopyGetters, Getters, MutGetters, Setters};
use primitive_types::U256;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_with::{DisplayFromStr, PickFirst, serde_as};

use crate::{
	Bytes,
	builder::{
		BuilderError, Signer, TransactionAttribute, TransactionAttributeExt, TransactionError,
		VerificationScript, Witness, WitnessExt,
	},
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt, Secp256r1Signature},
	neo_clients::{APITrait, JsonRpcProvider, ProviderError, RpcClient},
	neo_protocol::{ApplicationLog, RawTransaction},
	neo_types::NameOrAddress,
};
use neo3_codec::{BinaryWriter, MemoryReader, Serializable};
use neo3_protocol::payloads::Transaction as CanonicalTransaction;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubmissionState {
	Uncertain,
	Accepted,
	AlreadyMined,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Submission {
	hash: primitive_types::H256,
	first_block: u32,
	state: SubmissionState,
}

/// A Neo N3 blockchain transaction.
///
/// The `Transaction` struct represents a transaction on the Neo N3 blockchain. It contains
/// all the necessary information for a transaction, including version, nonce, validity period,
/// signers, fees, attributes, script, and witnesses.
///
/// # Fields
///
/// * `network` - An optional reference to an RPC client for network operations.
/// * `version` - The transaction version.
/// * `nonce` - A random number to prevent transaction duplication.
/// * `valid_until_block` - The block height until which the transaction is valid.
/// * `signers` - A list of transaction signers.
/// * `size` - The size of the transaction in bytes.
/// * `sys_fee` - The system fee for the transaction.
/// * `net_fee` - The network fee for the transaction.
/// * `attributes` - Transaction attributes.
/// * `script` - The transaction script.
/// * `witnesses` - Transaction witnesses (signatures).
/// * Submission tracking is local to this transaction and is omitted from JSON and wire bytes.
///
/// # Examples
///
/// ```rust,no_run
/// use neo3::neo_builder::{Transaction, TransactionBuilder};
/// use neo3::neo_clients::{HttpProvider, RpcClient};
///
/// fn example() -> Result<(), Box<dyn std::error::Error>> {
///     // Create a new transaction using TransactionBuilder
///     // let tx = tx_builder.build()?;
///
///     // Transactions are typically created using the TransactionBuilder
///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
///     let client = RpcClient::new(provider);
///     // let mut tx_builder = TransactionBuilder::with_client(&client);
///     Ok(())
/// }
/// ```
///
/// JSON uses Base64 for the script and decimal strings for fees. Signers
/// carry their public transaction data. Reattach the RPC client and any
/// required local signing accounts after importing a transaction.
#[serde_as]
#[derive(Serialize, Deserialize, Getters, Setters, MutGetters, CopyGetters, Debug, Clone)]
#[serde(bound = "")]
pub struct Transaction<'a, P: JsonRpcProvider + 'static> {
	#[serde(skip)]
	#[getset(get = "pub", set = "pub")]
	pub network: Option<&'a RpcClient<P>>,

	#[serde(rename = "version")]
	#[getset(get = "pub", set = "pub")]
	pub version: u8,

	#[serde(rename = "nonce")]
	#[getset(get = "pub", set = "pub")]
	pub nonce: u32,

	#[serde(rename = "validuntilblock")]
	#[getset(get = "pub", set = "pub")]
	pub valid_until_block: u32,

	#[serde(rename = "signers")]
	#[getset(get = "pub", set = "pub")]
	pub signers: Vec<Signer>,

	/// Snapshot of the complete wire size when decoded or signed. Zero while
	/// assembling witnesses. Use [Self::wire_size] after editing public fields.
	#[serde(rename = "size")]
	#[getset(get = "pub", set = "pub")]
	pub size: i32,

	#[serde_as(as = "PickFirst<(DisplayFromStr, _)>")]
	#[serde(rename = "sysfee")]
	#[getset(get = "pub", set = "pub")]
	pub sys_fee: i64,

	#[serde_as(as = "PickFirst<(DisplayFromStr, _)>")]
	#[serde(rename = "netfee")]
	#[getset(get = "pub", set = "pub")]
	pub net_fee: i64,

	#[serde(rename = "attributes")]
	#[getset(get = "pub", set = "pub")]
	pub attributes: Vec<TransactionAttribute>,

	#[serde(serialize_with = "serialize_script", deserialize_with = "deserialize_script")]
	#[getset(get = "pub", set = "pub")]
	pub script: Bytes,

	#[serde(rename = "witnesses")]
	#[getset(get = "pub", set = "pub")]
	pub witnesses: Vec<Witness>,

	// #[serde(rename = "blocktime")]
	// #[getset(get = "pub", set = "pub")]
	// pub block_time: Option<i32>,
	#[serde(skip)]
	pub(crate) submission: Option<Submission>,
}

impl<'a, P: JsonRpcProvider + 'static> Default for Transaction<'a, P> {
	fn default() -> Self {
		Transaction {
			network: None,
			version: Default::default(),
			nonce: Default::default(),
			valid_until_block: Default::default(),
			signers: Default::default(),
			size: Default::default(),
			sys_fee: Default::default(),
			net_fee: Default::default(),
			attributes: Default::default(),
			script: Default::default(),
			witnesses: Default::default(),
			// block_time: Default::default(),
			submission: None,
		}
	}
}

fn serialize_script<S: Serializer>(script: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
	serializer.collect_str(&base64::display::Base64Display::new(
		script,
		&base64::engine::general_purpose::STANDARD,
	))
}

fn deserialize_script<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Bytes, D::Error> {
	// Older SDK exports represented the script as an array of bytes.
	#[derive(Deserialize)]
	#[serde(untagged)]
	enum Script {
		Base64(String),
		Bytes(Bytes),
	}
	match Script::deserialize(deserializer)? {
		Script::Base64(text) => base64::engine::general_purpose::STANDARD
			.decode(text)
			.map_err(serde::de::Error::custom),
		Script::Bytes(bytes) => Ok(bytes),
	}
}

impl<'a, P: JsonRpcProvider + 'static> Hash for Transaction<'a, P> {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.version.hash(state);
		self.nonce.hash(state);
		self.valid_until_block.hash(state);
		self.signers.hash(state);
		self.sys_fee.hash(state);
		self.net_fee.hash(state);
		// The canonical `TransactionAttribute` and `Witness` do not implement
		// `Hash`; hashing their canonical binary encodings is content-equivalent.
		for attribute in &self.attributes {
			attribute.try_to_bytes().unwrap_or_default().hash(state);
		}
		self.script.hash(state);
		for witness in &self.witnesses {
			witness.try_to_array().unwrap_or_default().hash(state);
		}
	}
}

impl<'a, T: JsonRpcProvider + 'static> Transaction<'a, T> {
	pub fn new() -> Self {
		Self::default()
	}

	/// Convenience function for sending a new payment transaction to the receiver.
	#[deprecated(
		note = "Use TransactionBuilder instead; Transaction::pay returns an empty default transaction"
	)]
	pub fn pay<K: Into<NameOrAddress>, V: Into<U256>>(_to: K, _value: V) -> Self {
		Transaction { ..Default::default() }
	}

	/// Append a witness without checking its position or signatures.
	/// Call [Self::verify_witnesses] once all witnesses are attached.
	pub fn add_witness(&mut self, witness: Witness) {
		self.witnesses.push(witness);
		self.size = if self.witnesses.len() == self.signers.len() {
			i32::try_from(self.wire_size()).unwrap_or_default()
		} else {
			0
		};
	}

	/// Measure the current transaction in bytes, including the witness count
	/// and any witnesses attached so far. Does not encode or validate the payload.
	#[must_use]
	pub fn wire_size(&self) -> usize {
		use neo3_codec::serializable::helper::{
			get_var_size_bytes, get_var_size_for_slice, get_var_size_serializable_slice,
		};
		neo3_protocol::payloads::transaction::HEADER_SIZE
			+ get_var_size_for_slice(&self.signers, NeoSerializable::size)
			+ get_var_size_serializable_slice(&self.attributes)
			+ get_var_size_bytes(&self.script)
			+ get_var_size_serializable_slice(&self.witnesses)
	}

	// Signing helpers must leave the original transaction unchanged if a
	// final signature takes the payload over the node's byte limit.
	pub(crate) fn append_signing_witness(
		&mut self,
		witness: Witness,
	) -> Result<(), TransactionError> {
		if self.witnesses.len() >= self.signers.len() {
			return Err(TransactionError::SignerConfiguration(
				"No remaining signer for this witness".into(),
			));
		}
		self.witnesses.push(witness);
		if let Err(err) = self.refresh_signed_size() {
			self.witnesses.pop();
			return Err(err);
		}
		Ok(())
	}

	pub(super) fn refresh_signed_size(&mut self) -> Result<(), TransactionError> {
		self.size = if self.witnesses.len() == self.signers.len() {
			let size = self.wire_size();
			if size > NeoConstants::MAX_TRANSACTION_SIZE as usize {
				return Err(TransactionError::TxTooLarge);
			}
			size as i32
		} else {
			0
		};
		Ok(())
	}

	/// Construct the 36-byte signing payload without an RPC client. The first
	/// four bytes are the network magic in little-endian order, followed by the
	/// unsigned transaction hash in wire order. Sign these bytes directly.
	pub fn get_hash_data_for_network(&self, network_magic: u32) -> Result<Bytes, TransactionError> {
		Ok(signing_payload(self.unsigned_hash()?, network_magic))
	}

	fn next_signature_data(&self, network_magic: u32) -> Result<(&Signer, Bytes), BuilderError> {
		let signer = self.signers.get(self.witnesses.len()).ok_or_else(|| {
			BuilderError::SignerConfiguration("No remaining signer for this witness".into())
		})?;
		if signer.as_contract_signer().is_some() {
			return Err(BuilderError::SignerConfiguration(
				"The next signer is a deployed contract".into(),
			));
		}
		let hash = self.checked_signing_hash()?;
		let data = signing_payload(hash, network_magic);
		self.check_existing_witnesses(&data)?;
		Ok((signer, data))
	}

	/// Verify an externally produced signature for the next signer and
	/// append its standard witness. Use [Self::get_hash_data_for_network]
	/// to produce the message to sign. This also checks all earlier standard
	/// witnesses and leaves the transaction unchanged on failure.
	pub fn add_single_sig_witness(
		&mut self,
		network_magic: u32,
		key: &Secp256r1PublicKey,
		signature: &Secp256r1Signature,
	) -> Result<(), BuilderError> {
		let (signer, data) = self.next_signature_data(network_magic)?;
		let script = VerificationScript::try_from_public_key(key)?;
		if script.hash() != *signer.get_signer_hash() {
			return Err(BuilderError::SignerConfiguration(
				"Public key does not match the next signer".into(),
			));
		}
		if signer.as_account_signer().is_some_and(|s| s.account().is_locked) {
			return Err(BuilderError::SignerConfiguration("Signing account is locked".into()));
		}
		key.verify(&data, signature).map_err(|_| {
			BuilderError::SignerConfiguration(
				"Signature does not match the transaction and network".into(),
			)
		})?;
		let invocation = super::InvocationScript::from_signature(signature.clone());
		self.append_signing_witness(Witness::from_scripts_obj(invocation, script))?;
		Ok(())
	}

	/// Verify participant signatures and append a multisig witness for the
	/// next signer. The script must match that signer's hash. Signatures may
	/// arrive in any order. Only distinct participants with valid signatures
	/// for this transaction and network count toward the threshold.
	///
	/// This does not contact a node, re-estimate fees or change the unsigned
	/// fields. Failure leaves all existing witnesses unchanged.
	pub fn add_multi_sig_witness(
		&mut self,
		network_magic: u32,
		script: &VerificationScript,
		signatures: &[(Secp256r1PublicKey, Secp256r1Signature)],
	) -> Result<(), BuilderError> {
		let (signer, data) = self.next_signature_data(network_magic)?;
		let witness = super::witness::checked_multi_sig_witness(
			script,
			*signer.get_signer_hash(),
			signer.as_account_signer().map(|s| s.account()),
			signatures,
			&data,
		)?;
		self.append_signing_witness(witness)?;
		Ok(())
	}

	fn checked_signing_hash(&self) -> Result<neo3_primitives::UInt256, TransactionError> {
		let bytes = self.try_to_unsigned_array()?;
		Ok(crate::neo_types::uint256_from_h256(&transaction_id_from_unsigned(&bytes)))
	}

	pub(crate) async fn checked_signing_data(
		&self,
		expected: Option<u32>,
	) -> Result<Bytes, TransactionError> {
		let hash = self.checked_signing_hash()?;
		let client = self.network.ok_or_else(|| {
			TransactionError::TransactionConfiguration(
				"Transaction network magic is not set".into(),
			)
		})?;
		let data = signing_payload(hash, client.signing_network(expected).await?);
		self.check_existing_witnesses(&data)?;
		Ok(data)
	}

	/// Build the signing payload using the attached client's network magic.
	pub async fn get_hash_data(&self) -> Result<Bytes, TransactionError> {
		let network = self.network.ok_or_else(|| {
			TransactionError::TransactionConfiguration(
				"Transaction network magic is not set".to_string(),
			)
		})?;

		let hash = self.unsigned_hash()?;
		Ok(signing_payload(hash, network.network().await?))
	}

	fn unsigned_hash(&self) -> Result<neo3_primitives::UInt256, TransactionError> {
		self.validate_unsigned_fields()?;
		self.unsigned_payload().try_hash().map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to encode transaction: {err}"
			))
		})
	}

	fn get_tx_id(&self) -> Result<primitive_types::H256, TransactionError> {
		Ok(crate::neo_types::h256_from_uint256(&self.unsigned_hash()?))
	}

	/// Returns the transaction identifier (hash) as used by Neo nodes.
	///
	/// This is derived from the unsigned transaction payload (witnesses are not included).
	pub fn tx_id(&self) -> Result<primitive_types::H256, TransactionError> {
		self.get_tx_id()
	}

	// Draft transactions may still be missing a script, signers or witnesses.
	// Drafts may use custom versions until prepared for signing or submission.
	fn validate_unsigned_fields(&self) -> Result<(), TransactionError> {
		if self.script.len() > NeoConstants::MAX_TRANSACTION_SCRIPT_SIZE as usize {
			return Err(TransactionError::TxTooLarge);
		}
		Signer::validate_list(&self.signers)?;
		if self.sys_fee < 0 || self.net_fee < 0 || self.sys_fee.checked_add(self.net_fee).is_none()
		{
			return Err(TransactionError::TransactionConfiguration(
				"Transaction fees must be non-negative and their sum must fit in i64".into(),
			));
		}
		if self.attributes.len().saturating_add(self.signers.len())
			> NeoConstants::MAX_TRANSACTION_ATTRIBUTES as usize
		{
			return Err(TransactionError::TransactionConfiguration(
				"Too many transaction attributes and signers".into(),
			));
		}
		for (i, attribute) in self.attributes.iter().enumerate() {
			attribute.try_size()?;
			if !attribute.allow_multiple()
				&& self.attributes[..i].iter().any(|a| a.type_id() == attribute.type_id())
			{
				return Err(TransactionError::TransactionConfiguration(format!(
					"Duplicate transaction attribute: {:?}",
					attribute.type_id()
				)));
			}
		}
		Ok(())
	}

	fn encode_unsigned(&self) -> Result<Encoder, TransactionError> {
		self.validate_unsigned_fields()?;
		let mut binary_writer = BinaryWriter::new();
		self.unsigned_payload().serialize_unsigned(&mut binary_writer).map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to encode transaction: {err}"
			))
		})?;
		Ok(Encoder::from_writer(binary_writer))
	}

	// Keep the boundary so submission can hash the actual bytes sent to the node.
	fn encode_payload(&self) -> Result<(Bytes, usize), TransactionError> {
		let mut writer = self.encode_unsigned()?;
		let unsigned_len = writer.size();
		writer.write_var_int(self.witnesses.len() as i64).map_err(|e| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to encode transaction witnesses length: {}",
				e
			))
		})?;
		for witness in &self.witnesses {
			witness.try_encode(&mut writer).map_err(|err| {
				let message = match err {
					BuilderError::InvalidScript(message) => message,
					other => other.to_string(),
				};
				TransactionError::TransactionConfiguration(format!(
					"Failed to encode transaction witness: {}",
					message
				))
			})?;
		}
		Ok((writer.into_bytes(), unsigned_len))
	}

	/// Append a transaction. An encoding error leaves the caller's buffer unchanged.
	pub fn try_encode(&self, writer: &mut Encoder) -> Result<(), TransactionError> {
		writer.write_bytes(&self.try_to_array()?);
		Ok(())
	}

	/// Encode the transaction, including any witnesses already attached.
	pub fn try_to_array(&self) -> Result<Vec<u8>, TransactionError> {
		self.encode_payload().map(|(bytes, _)| bytes)
	}

	fn validate_payload_size_and_fields(&self, size: usize) -> Result<(), TransactionError> {
		if self.script.is_empty() {
			return Err(TransactionError::EmptyScript);
		}
		self.validity_window(u32::MAX)?;
		if size > NeoConstants::MAX_TRANSACTION_SIZE as usize {
			return Err(TransactionError::TxTooLarge);
		}
		Ok(())
	}

	/// Encode the unsigned transaction used in a Neo signing context.
	/// Any witnesses and the witness count are omitted. This checks the
	/// required fields without consulting the current chain height.
	pub fn try_to_unsigned_array(&self) -> Result<Bytes, TransactionError> {
		if self.signers.is_empty() {
			return Err(TransactionError::NoSigners);
		}
		super::policy::check_version(self.version)?;
		let bytes = self.encode_unsigned()?.into_bytes();
		self.validate_payload_size_and_fields(bytes.len())?;
		Ok(bytes)
	}

	/// Read exactly one canonical unsigned transaction, without a witness
	/// count. The result has no RPC client or witnesses. The final signed
	/// size is unknown and is set to zero.
	pub fn from_unsigned_bytes(bytes: &[u8]) -> Result<Self, TransactionError> {
		let mut tx = Self::from_canonical(decode_exact_unsigned(bytes)?);
		tx.size = 0;
		Ok(tx)
	}

	pub(crate) fn prepare_broadcast(
		&self,
	) -> Result<(Bytes, primitive_types::H256), TransactionError> {
		if self.signers.is_empty() {
			return Err(TransactionError::NoSigners);
		}
		if self.signers.len() != self.witnesses.len() {
			return Err(TransactionError::TransactionConfiguration(
				"The transaction does not have the same number of signers and witnesses.".into(),
			));
		}
		super::policy::check_version(self.version)?;
		let (bytes, unsigned_len) = self.encode_payload()?;
		self.validate_payload_size_and_fields(bytes.len())?;
		let hash = transaction_id_from_unsigned(&bytes[..unsigned_len]);
		Ok((bytes, hash))
	}

	/// Decode exactly one complete Neo N3 transaction, including its witnesses.
	///
	/// The input must use canonical wire encoding and contain no trailing bytes.
	/// This checks the structure only. It does not verify signatures or consult a
	/// node. Use `NeoSerializable::decode` when reading a stream of transactions.
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, TransactionError> {
		let (canonical, _) = decode_exact_transaction(bytes)?;
		Ok(Self::from_canonical(canonical))
	}

	/// Converts the transaction into the canonical node payload. The RPC
	/// client reference, the RPC `size` field and the local submission details
	/// are not part of the wire form and are dropped.
	#[must_use]
	pub fn to_canonical(&self) -> CanonicalTransaction {
		let mut canonical = self.unsigned_payload();
		canonical.set_witnesses(self.witnesses.clone());
		canonical
	}

	// Hashing and unsigned encoding do not need copies of witness scripts.
	fn unsigned_payload(&self) -> CanonicalTransaction {
		let mut canonical = CanonicalTransaction::new();
		canonical.set_version(self.version);
		canonical.set_nonce(self.nonce);
		canonical.set_system_fee(self.sys_fee);
		canonical.set_network_fee(self.net_fee);
		canonical.set_valid_until_block(self.valid_until_block);
		canonical.set_signers(self.signers.iter().map(Signer::to_canonical).collect());
		canonical.set_attributes(self.attributes.clone());
		canonical.set_script(self.script.to_vec());
		canonical
	}

	/// Restores an SDK transaction from the canonical node payload (the
	/// inverse of the canonical conversion); the network client is left
	/// unset.
	#[must_use]
	pub(crate) fn from_canonical(canonical: CanonicalTransaction) -> Self {
		Self {
			network: None,
			version: canonical.version(),
			nonce: canonical.nonce(),
			valid_until_block: canonical.valid_until_block(),
			size: Serializable::size(&canonical) as i32,
			sys_fee: canonical.system_fee(),
			net_fee: canonical.network_fee(),
			signers: canonical.signers().iter().cloned().map(Signer::from_canonical).collect(),
			attributes: canonical.attributes().to_vec(),
			script: canonical.script().to_vec(),
			witnesses: canonical.witnesses().to_vec(),
			submission: None,
		}
	}

	/// Sends the transaction to the Neo N3 network.
	///
	/// This method checks standard signatures against the destination network
	/// before broadcasting. Deployed contracts and custom scripts still need
	/// node execution. See [Self::verify_witnesses] for offline checks.
	/// If the response is lost, [`Self::submitted_hash`]
	/// and [`Self::track_tx_with_timeout`] can help recover the outcome.
	///
	/// # Returns
	///
	/// A `Result` containing the `RawTransaction` response if successful,
	/// or a `TransactionError` if an error occurs.
	///
	/// # Errors
	///
	/// Returns an error if:
	/// * The number of signers does not match the number of witnesses
	/// * The transaction exceeds the maximum transaction size
	/// * The returned hash differs from the local ID. Check the local ID
	///   on another endpoint before resubmitting.
	/// * The network client encounters an error when sending the transaction
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::{ScriptBuilder, ScriptBuilderExt, AccountSigner, TransactionBuilder, CallFlags};
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	/// use neo3::neo_protocol::{Account, AccountTrait};
	/// use neo3::neo_types::{
	///     Address, AddressExtension, ContractParameter, ContractParameterExt, ScriptHash,
	/// };
	/// use std::str::FromStr;
	///
	/// async fn submit_transfer(account: &Account, to_address: &str) -> Result<(), Box<dyn std::error::Error>> {
	///     // Connect to Neo N3 TestNet
	///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	///     let client = RpcClient::new(provider);
	///
	///     let amount = 100_000_000i64; // 1 GAS in the smallest unit
	///
	///     let mut script_builder = ScriptBuilder::new();
	///     let script = script_builder.contract_call(
	///         &ScriptHash::from_str("d2a4cff31913016155e38e474a2c06d08be276cf")?, // GAS token
	///         "transfer",
	///         &[
	///             ContractParameter::h160(&account.get_script_hash()),
	///             ContractParameter::h160(&Address::from_str(to_address)?.address_to_script_hash()?),
	///             ContractParameter::integer(amount.into()),
	///             ContractParameter::any()
	///         ],
	///         Some(CallFlags::ALL)
	///     )?;
	///
	///     // Build the transaction with proper fee calculation
	///     let account_signer = AccountSigner::called_by_entry(account)?;
	///     let tx_builder = TransactionBuilder::with_client(&client)
	///         .extend_script(script.to_bytes())
	///         .set_signers(vec![account_signer.into()])?; // The builder derives expiry from the network.
	///
	///     let mut transaction = tx_builder.sign().await?;
	///     let response = transaction.send_tx().await?;
	///     println!("Transaction ID: {:#x}", response.hash);
	///     println!("Submitted a transfer of 1 GAS to {to_address}");
	///
	///     Ok(())
	/// }
	/// ```
	pub async fn send_tx(&mut self) -> Result<RawTransaction, TransactionError> {
		self.broadcast(false).await
	}

	// Duplicate responses belong to sendrawtransaction only. Never interpret
	// an error from a preliminary RPC as evidence of a successful submission.
	pub(crate) async fn broadcast(
		&mut self,
		accept_known: bool,
	) -> Result<RawTransaction, TransactionError> {
		let network = self.network.ok_or_else(|| {
			TransactionError::IllegalState("Transaction network is not set".to_string())
		})?;

		let (raw_bytes, expected, first_block) = self.prepare_for_network(network).await?;

		// Once the request is in flight, cancellation or a transport error can
		// leave its outcome unknown. Keep the earliest possible inclusion block
		// for an identical payload, even when a later attempt succeeds.
		let previous = self.submission;
		let mut submission = previous.filter(|s| s.hash == expected).unwrap_or(Submission {
			hash: expected,
			first_block,
			state: SubmissionState::Uncertain,
		});
		self.submission = Some(submission);
		let result = network.send_prepared_transaction(&raw_bytes, expected).await;
		match &result {
			Err(ProviderError::BroadcastHashMismatch { expected, actual }) => {
				self.submission = previous;
				return Err(TransactionError::BroadcastHashMismatch {
					expected: *expected,
					actual: *actual,
				});
			},
			Err(ProviderError::JsonRpcError(err)) if err.code == -501 => {
				// This transaction may be older than our first observed block.
				submission.state = SubmissionState::AlreadyMined;
			},
			Ok(_) => submission.state = SubmissionState::Accepted,
			Err(error) if error.is_already_known_transaction() => {
				submission.state = SubmissionState::Accepted
			},
			Err(error)
				if error.is_transaction_rejection()
					|| matches!(error, ProviderError::UnsupportedRPC)
					|| matches!(error, ProviderError::JsonRpcError(err) if err.is_invalid_request()) =>
			{
				self.submission = previous;
				return result.map_err(TransactionError::ProviderError);
			},
			Err(_) => {},
		}
		self.submission = Some(submission);
		if accept_known && result.as_ref().is_err_and(|e| e.is_already_known_transaction()) {
			return Ok(RawTransaction::new(expected));
		}
		result.map_err(TransactionError::ProviderError)
	}

	/// Return the local ID of the last accepted or potentially submitted transaction.
	/// This remains available after a lost response or a change to the unsigned payload.
	/// It is not proof that a node accepted the transaction.
	#[must_use]
	pub fn submitted_hash(&self) -> Option<primitive_types::H256> {
		self.submission.map(|s| s.hash)
	}

	pub(crate) fn uncertain_submission(&self) -> Option<primitive_types::H256> {
		self.submission
			.filter(|s| s.state == SubmissionState::Uncertain)
			.map(|s| s.hash)
	}

	fn checked_submission(&self, missing: &str) -> Result<Submission, TransactionError> {
		let submission =
			self.submission.ok_or_else(|| TransactionError::IllegalState(missing.into()))?;
		let current = self.get_tx_id()?;
		if submission.hash != current {
			return Err(TransactionError::TransactionChanged {
				submitted: submission.hash,
				current,
			});
		}
		Ok(submission)
	}

	/// Wait for this transaction to appear in at most `max_blocks` new blocks.
	///
	/// Includes the last valid block, stops at expiry and checks each block once.
	/// The idle timeout is the largest of 60 seconds, two block intervals and
	/// two polling intervals. Only a successfully checked new block resets it.
	/// Use [`Self::track_tx_with_timeout`] for an overall deadline and the inclusion height.
	///
	/// A transaction the node already reported as mined is checked at its
	/// original height, which may predate this submission. Inclusion alone
	/// does not establish that the VM execution succeeded.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::{ScriptBuilder, ScriptBuilderExt, AccountSigner, TransactionBuilder, CallFlags};
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	/// use neo3::neo_protocol::{Account, AccountTrait};
	/// use neo3::neo_types::{ContractParameter, ContractParameterExt, ScriptHash};
	/// use std::str::FromStr;
	///
	/// async fn deploy(account: &Account) -> Result<(), Box<dyn std::error::Error>> {
	///     // Initialize provider and client
	///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	///     let client = RpcClient::new(provider);
	///
	///     // Load contract NEF and manifest
	///     let nef_bytes = std::fs::read("path/to/contract.nef")?;
	///     let manifest_bytes = std::fs::read("path/to/contract.manifest.json")?;
	///
	///     let mut script_builder = ScriptBuilder::new();
	///     let deploy_script = script_builder.contract_call(
	///         &ScriptHash::from_str("0xfffdc93764dbaddd97c48f252a53ea4643faa3fd")?, // ContractManagement
	///         "deploy",
	///         &[
	///             ContractParameter::byte_array(nef_bytes),
	///             ContractParameter::byte_array(manifest_bytes),
	///             ContractParameter::any() // Optional data parameter
	///         ],
	///         Some(CallFlags::ALL)
	///     )?;
	///
	///     // Build transaction with appropriate settings for contract deployment
	///     let account_signer = AccountSigner::called_by_entry(account)?;
	///     let tx_builder = TransactionBuilder::with_client(&client)
	///         .extend_script(deploy_script.to_bytes())
	///         .set_signers(vec![account_signer.into()])?; // The builder derives expiry from the network.
	///
	///     let mut transaction = tx_builder.sign().await?;
	///     let response = transaction.send_tx().await?;
	///     println!("✅ Contract deployment transaction sent!");
	///     println!("Transaction ID: {:#x}", response.hash);
	///
	///     // Track the transaction until confirmation
	///     println!("⏳ Waiting for transaction confirmation...");
	///     let height = transaction.track_tx_with_timeout(15, std::time::Duration::from_secs(90)).await?;
	///     println!("Included in block {height}. Check the application log for deployment success.");
	///
	///     Ok(())
	/// }
	/// ```
	pub async fn track_tx(&self, max_blocks: u32) -> Result<(), TransactionError> {
		self.track_inclusion(max_blocks, None).await.map(|_| ())
	}

	/// Return the block index that contains this transaction.
	///
	/// `timeout` bounds the complete search, including stalled RPC requests
	/// and any provider backoff. A timeout leaves the outcome unknown.
	/// Use [`RpcClient::wait_for_transaction_inclusion`] to resume by hash.
	pub async fn track_tx_with_timeout(
		&self,
		max_blocks: u32,
		timeout: Duration,
	) -> Result<u32, TransactionError> {
		self.track_inclusion(max_blocks, Some(timeout)).await
	}

	async fn track_inclusion(
		&self,
		max_blocks: u32,
		timeout: Option<Duration>,
	) -> Result<u32, TransactionError> {
		let max_blocks = std::num::NonZeroU32::new(max_blocks).ok_or_else(|| {
			TransactionError::IllegalState("max_blocks must be greater than 0".into())
		})?;
		let network = self.network.ok_or_else(|| {
			TransactionError::IllegalState("Transaction network is not set".into())
		})?;
		let submission =
			self.checked_submission("Cannot track transaction before it has been sent.")?;
		if submission.state == SubmissionState::AlreadyMined {
			let height = network
				.wait_for_transaction_inclusion(
					submission.hash,
					timeout.unwrap_or_else(|| network.tracking_idle_timeout()),
				)
				.await?;
			if height > self.valid_until_block {
				return Err(ProviderError::ParseError(format!(
					"Reported transaction height {height} exceeds expiry {}",
					self.valid_until_block
				))
				.into());
			}
			return Ok(height);
		}
		network
			.track_blocks(
				submission.hash,
				submission.first_block,
				max_blocks,
				self.valid_until_block,
				timeout,
			)
			.await
	}

	/// Retrieves the application log for this transaction.
	///
	/// Application logs contain detailed information about the execution of a transaction,
	/// including notifications, stack items, and any exceptions that occurred during execution.
	///
	/// # Arguments
	///
	/// * `provider` - A provider implementing the `APITrait` to make the RPC call.
	///
	/// # Returns
	///
	/// A `Result` containing the `ApplicationLog` if successful,
	/// or a `TransactionError` if an error occurs.
	///
	/// # Errors
	///
	/// Returns an error if:
	/// * The transaction has not been sent yet
	/// * The transaction ID cannot be calculated
	/// * The application log does not identify this transaction
	/// * The provider encounters an error when retrieving the application log
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::{ScriptBuilder, ScriptBuilderExt, AccountSigner, TransactionBuilder, CallFlags};
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	/// use neo3::neo_protocol::{Account, AccountTrait};
	/// use neo3::neo_types::{ContractParameter, ScriptHash, VmState};
	/// use std::str::FromStr;
	///
	/// async fn invoke(account: &Account, contract_hash: ScriptHash) -> Result<(), Box<dyn std::error::Error>> {
	///     // Setup client connection
	///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	///     let client = RpcClient::new(provider);
	///
	///     // Create a contract invocation transaction
	///     let mut script_builder = ScriptBuilder::new();
	///     let invoke_script = script_builder.contract_call(
	///         &contract_hash,
	///         "setValue", // Contract method name
	///         &[
	///             ContractParameter::string("myKey".to_string()),
	///             ContractParameter::string("myValue".to_string()),
	///             ContractParameter::integer(42.into())
	///         ],
	///         Some(CallFlags::ALL)
	///     )?;
	///
	///     // Build and configure the transaction
	///     let account_signer = AccountSigner::called_by_entry(account)?;
	///     let tx_builder = TransactionBuilder::with_client(&client)
	///         .extend_script(invoke_script.to_bytes())
	///         .set_signers(vec![account_signer.into()])?; // The builder derives expiry from the network.
	///
	///     let mut transaction = tx_builder.sign().await?;
	///     let response = transaction.send_tx().await?;
	///     println!("📤 Smart contract invocation sent!");
	///     println!("Transaction ID: {:#x}", response.hash);
	///
	///     // Wait for confirmation and get detailed execution results
	///     println!("⏳ Waiting for transaction confirmation...");
	///     transaction.track_tx(12).await?;
	///     println!("✅ Transaction confirmed!");
	///
	///     // Analyze the execution results
	///     let app_log = transaction.get_application_log(&client).await?;
	///     println!("🔍 Transaction execution analysis:");
	///     let execution = app_log.get_first_execution()?;
	///     println!("  Execution state: {:?}", execution.vm_state);
	///     println!("  GAS consumed: {}", execution.gas_consumed);
	///
	///     // Process contract notifications and events
	///     if !execution.notifications.is_empty() {
	///         println!("📋 Contract notifications:");
	///         for (i, notification) in execution.notifications.iter().enumerate() {
	///             println!("  {}. Event: {} from contract {}",
	///                 i + 1, notification.event_name, notification.contract);
	///             println!("     State: {:?}", notification.state);
	///         }
	///     }
	///
	///     // Check execution stack for return values
	///     if !execution.stack.is_empty() {
	///         println!("📊 Return values: {:?}", execution.stack);
	///     }
	///
	///     if execution.vm_state == VmState::Halt {
	///         println!("🎉 Smart contract executed successfully!");
	///     } else {
	///         println!("❌ Smart contract execution failed");
	///         if let Some(exception) = &execution.exception_message {
	///             println!("   Exception: {}", exception);
	///         }
	///     }
	///
	///     Ok(())
	/// }
	/// ```
	pub async fn get_application_log<P>(
		&self,
		provider: &P,
	) -> Result<ApplicationLog, TransactionError>
	where
		P: APITrait,
	{
		let hash = self
			.checked_submission("Cannot get the application log before transaction has been sent.")?
			.hash;
		let log = provider
			.get_application_log(hash)
			.await
			.map_err(|e| TransactionError::IllegalState(e.to_string()))?;
		log.validate_transaction(hash).map_err(TransactionError::IllegalState)?;
		Ok(log)
	}
}

impl<'a, P: JsonRpcProvider + 'static> Eq for Transaction<'a, P> {}

impl<'a, P: JsonRpcProvider + 'static> PartialEq for Transaction<'a, P> {
	fn eq(&self, other: &Self) -> bool {
		self.version == other.version
			&& self.nonce == other.nonce
			&& self.valid_until_block == other.valid_until_block
			&& self.signers == other.signers
			&& self.sys_fee == other.sys_fee
			&& self.net_fee == other.net_fee
			&& self.attributes == other.attributes
			&& self.script == other.script
			&& self.witnesses == other.witnesses
	}
}

pub(crate) fn transaction_id_from_unsigned(unsigned: &[u8]) -> primitive_types::H256 {
	use sha2::{Digest, Sha256};
	let mut digest: [u8; 32] = Sha256::digest(unsigned).into();
	digest.reverse();
	primitive_types::H256(digest)
}

pub(super) fn signing_payload(hash: neo3_primitives::UInt256, network_magic: u32) -> Bytes {
	let mut data = Vec::with_capacity(36);
	data.extend_from_slice(&network_magic.to_le_bytes());
	data.extend_from_slice(&hash.to_array());
	data
}

pub(super) fn decode_exact_unsigned(
	bytes: &[u8],
) -> Result<CanonicalTransaction, TransactionError> {
	if bytes.len() > NeoConstants::MAX_TRANSACTION_SIZE as usize {
		return Err(TransactionError::TxTooLarge);
	}
	let invalid = |err| {
		TransactionError::TransactionConfiguration(format!("Invalid unsigned transaction: {err}"))
	};
	let tx = CanonicalTransaction::deserialize_unsigned(&mut MemoryReader::new(bytes))
		.map_err(invalid)?;
	super::policy::check_window(tx.attributes(), tx.valid_until_block(), u32::MAX)?;
	let mut writer = BinaryWriter::new();
	tx.serialize_unsigned(&mut writer).map_err(invalid)?;
	if writer.as_bytes() != bytes {
		return Err(TransactionError::TransactionConfiguration(
			"Expected exactly one canonical unsigned transaction without witness count".into(),
		));
	}
	Ok(tx)
}

fn decode_transaction(bytes: &[u8]) -> Result<(CanonicalTransaction, usize), TransactionError> {
	let mut reader = MemoryReader::new(bytes);
	let canonical =
		<CanonicalTransaction as Serializable>::deserialize(&mut reader).map_err(|err| {
			TransactionError::TransactionConfiguration(format!("Invalid transaction: {err}"))
		})?;
	Ok((canonical, bytes.len() - reader.remaining()))
}

// The node reader accepts non-minimal length prefixes. Check that the original
// bytes match the canonical encoding before hashing their unsigned prefix.
pub(crate) fn decode_exact_transaction(
	bytes: &[u8],
) -> Result<(CanonicalTransaction, usize), TransactionError> {
	use neo3_codec::serializable::helper::serialize_array;
	if bytes.len() > NeoConstants::MAX_TRANSACTION_SIZE as usize {
		return Err(TransactionError::TxTooLarge);
	}
	let (canonical, consumed) = decode_transaction(bytes)?;
	if consumed != bytes.len() {
		return Err(TransactionError::TransactionConfiguration(
			"Unexpected bytes after the transaction".into(),
		));
	}
	let mut writer = BinaryWriter::new();
	let invalid =
		|err| TransactionError::TransactionConfiguration(format!("Invalid transaction: {err}"));
	canonical.serialize_unsigned(&mut writer).map_err(invalid)?;
	let unsigned_len = writer.len();
	serialize_array(canonical.witnesses(), &mut writer).map_err(invalid)?;
	if bytes != writer.as_bytes() {
		return Err(TransactionError::TransactionConfiguration(
			"Non-canonical transaction encoding".into(),
		));
	}
	Ok((canonical, unsigned_len))
}

impl<'a, P: JsonRpcProvider + 'static> NeoSerializable for Transaction<'a, P> {
	type Error = TransactionError;

	fn size(&self) -> usize {
		self.wire_size()
	}

	fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
		self.try_encode(writer)
	}

	fn encode(&self, writer: &mut Encoder) {
		if let Err(err) = self.try_encode(writer) {
			tracing::warn!(error = %err, "Failed to encode transaction");
		}
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		let (canonical, consumed) = decode_transaction(reader.remaining_slice())?;
		reader.advance(consumed).map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to consume transaction: {}",
				err
			))
		})?;
		Ok(Self::from_canonical(canonical))
	}

	fn to_array(&self) -> Vec<u8> {
		self.try_to_array().unwrap_or_else(|err| {
			panic!(
				"failed to serialize transaction; use try_to_array for fallible handling: {}",
				err
			)
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		builder::{AccountSigner, SignerTrait, Witness, WitnessScope},
		config::NeoConstants,
		neo_builder::{OracleResponse, OracleResponseCode},
		neo_clients::{MockClient, MockProvider},
		neo_protocol::{Account, RawTransaction},
	};
	use primitive_types::{H160, H256};
	use std::sync::Arc;
	use tokio::sync::Mutex;

	fn transaction_with_attribute(
		attribute: TransactionAttribute,
	) -> Transaction<'static, MockProvider> {
		let mut tx = Transaction::<MockProvider>::new();
		tx.attributes = vec![attribute];
		tx
	}

	#[tokio::test]
	async fn transaction_script_limit_is_checked_before_rpc_and_encoding() {
		use crate::builder::TransactionBuilder;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut tx = broadcast_fixture(&client);
		tx.script = vec![0x40; u16::MAX as usize];
		let raw = tx.try_to_unsigned_array().unwrap();
		assert_eq!(
			Transaction::<MockProvider>::from_unsigned_bytes(&raw).unwrap().script,
			tx.script
		);
		assert!(tx.prepare_broadcast().is_ok());
		let builder = TransactionBuilder::with_client(&client)
			.set_signers(tx.signers.clone())
			.unwrap();
		assert!(builder.clone().extend_script(tx.script.clone()).is_ready());
		tx.script.push(0x40);
		let builder = builder.extend_script(tx.script.clone());
		assert!(matches!(builder.validate(), Err(TransactionError::TxTooLarge)));
		assert!(matches!(builder.get_unsigned_tx().await, Err(TransactionError::TxTooLarge)));
		assert!(matches!(tx.try_to_array(), Err(TransactionError::TxTooLarge)));
		assert!(matches!(tx.try_to_unsigned_array(), Err(TransactionError::TxTooLarge)));
		assert!(matches!(tx.send_tx().await, Err(TransactionError::TxTooLarge)));
		assert!(provider.take_requests().is_empty());
	}

	#[test]
	fn unsigned_bytes_require_exact_canonical_payload() {
		let mut raw = vec![0; 21];
		raw.extend_from_slice(&50u32.to_le_bytes());
		raw.extend_from_slice(&[1, 1]);
		raw.extend_from_slice(&[0; 19]);
		raw.extend_from_slice(&[0, 0, 1, 0x40]);
		let decode = Transaction::<MockProvider>::from_unsigned_bytes;
		let tx = decode(&raw).unwrap();
		assert!(tx.witnesses.is_empty());
		assert_eq!(tx.try_to_unsigned_array().unwrap(), raw);
		assert_eq!(
			format!("{:#x}", transaction_id_from_unsigned(&raw)),
			"0x133e0de691b1709179364c0b7c3b13943f7fc372e1ecb20ada4036bdf11710a0"
		);
		for end in 0..raw.len() {
			assert!(decode(&raw[..end]).is_err());
		}
		assert!(decode(&tx.try_to_array().unwrap()).is_err());
		raw.splice(25..26, [0xfd, 1, 0]);
		assert!(decode(&raw).is_err());
	}

	fn transaction_with_signer(signer: Signer) -> Transaction<'static, MockProvider> {
		let mut tx = Transaction::<MockProvider>::new();
		tx.signers = vec![signer];
		tx
	}

	fn transaction_with_witness(witness: Witness) -> Transaction<'static, MockProvider> {
		let mut tx = Transaction::<MockProvider>::new();
		tx.witnesses = vec![witness];
		tx
	}

	#[test]
	fn test_transaction_equality_distinguishes_hidden_signer_state() {
		let signer = AccountSigner::none(&Account::from(H160::zero())).unwrap();
		let tx1 = transaction_with_signer(signer.clone().into());
		let mut tx2 = transaction_with_signer(signer.into());

		if let Signer::AccountSigner(account_signer) = &mut tx2.signers[0] {
			account_signer.get_allowed_contracts_mut().push(H160::zero());
		}

		assert_ne!(tx1, tx2);

		use std::collections::hash_map::DefaultHasher;

		let mut tx1_hasher = DefaultHasher::new();
		tx1.hash(&mut tx1_hasher);
		let mut tx2_hasher = DefaultHasher::new();
		tx2.hash(&mut tx2_hasher);

		assert_ne!(tx1_hasher.finish(), tx2_hasher.finish());
	}

	#[test]
	fn failed_witness_encoding_keeps_the_original_output_intact() {
		let mut tx = transaction_with_witness(Witness::default());
		tx.add_witness(Witness::from_scripts(
			vec![],
			vec![0; NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize + 1],
		));
		let mut writer = Encoder::new();
		writer.write_bytes(&[17, 42]);
		assert!(tx.try_encode(&mut writer).is_err());
		assert_eq!(writer.as_bytes(), [17, 42]);
	}

	#[test]
	fn test_try_to_array_rejects_oversized_witness_invocation_script() {
		let tx = transaction_with_witness(Witness::from_scripts(
			vec![0_u8; NeoConstants::MAX_TRANSACTION_SIZE as usize + 1],
			vec![],
		));

		assert!(matches!(
			tx.try_to_array(),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("invocation script")
		));
	}

	#[test]
	fn test_try_to_array_rejects_oversized_oracle_response_attribute() {
		// The canonical result field is raw bytes; the canonical size
		// validation rejects results above `u16::MAX` at encode time.
		let tx = transaction_with_attribute(TransactionAttribute::OracleResponse(
			OracleResponse::new(1, OracleResponseCode::Success, vec![0_u8; u16::MAX as usize + 1]),
		));

		assert!(matches!(
			tx.try_to_array(),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("exceeds maximum length")
		));
	}

	#[test]
	#[should_panic(
		expected = "failed to serialize transaction; use try_to_array for fallible handling"
	)]
	fn test_to_array_panics_on_oversized_oracle_response_attribute() {
		let tx = transaction_with_attribute(TransactionAttribute::OracleResponse(
			OracleResponse::new(1, OracleResponseCode::Success, vec![0_u8; u16::MAX as usize + 1]),
		));

		let _ = tx.to_array();
	}

	#[test]
	fn test_try_to_array_rejects_signer_with_too_many_allowed_contracts() {
		let mut signer = AccountSigner::none(&Account::from(H160::zero())).unwrap();
		signer.set_scope(WitnessScope::CUSTOM_CONTRACTS);
		signer
			.get_allowed_contracts_mut()
			.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| H160::zero()));

		let tx = transaction_with_signer(signer.into());

		assert!(matches!(
			tx.try_to_array(),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("Allowed contracts")
		));
	}

	#[test]
	fn invalid_signers_cannot_be_hashed_or_submitted_for_pricing() {
		let mut signer = AccountSigner::none_hash160(H160::zero()).unwrap();
		signer.set_scope(WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY);
		let tx = transaction_with_signer(signer.into());
		assert!(tx.tx_id().is_err());
		assert!(tx.try_to_array().is_err());
		let builder = crate::builder::TransactionBuilder::<MockProvider>::default()
			.set_script(Some(vec![1]))
			.set_signers(tx.signers);
		assert!(builder.and_then(|builder| builder.validate()).is_err());
	}

	#[test]
	fn transaction_json_round_trip_preserves_wire_bytes_and_id() {
		use crate::builder::ContractSigner;
		let mut account = Account::from(H160::from_low_u64_be(1));
		account.label = Some("local label".into());
		let mut signer = AccountSigner::called_by_entry(&account).unwrap();
		signer.set_allowed_contracts(vec![H160::from_low_u64_be(2)]).unwrap();
		let mut tx = transaction_with_signer(signer.into());
		tx.signers
			.push(ContractSigner::called_by_entry(H160::from_low_u64_be(3), &[]).into());
		tx.sys_fee = 9_007_199_254_740_993;
		tx.net_fee = 42;
		tx.nonce = u32::MAX;
		tx.valid_until_block = 50;
		tx.script = vec![0, 255, 1];
		tx.attributes.push(TransactionAttribute::HighPriority);
		tx.witnesses.push(Witness::from_scripts(vec![1, 2], vec![3, 4]));
		tx.witnesses.push(Witness::from_scripts(vec![], vec![]));
		let json = serde_json::to_value(&tx).unwrap();
		assert_eq!(json["script"], "AP8B");
		assert_eq!(json["sysfee"], "9007199254740993");
		assert_eq!(json["netfee"], "42");
		assert_eq!(json["signers"][0]["account"], serde_json::json!(H160::from_low_u64_be(1)));
		assert_eq!(json["signers"][1]["account"], serde_json::json!(H160::from_low_u64_be(3)));
		assert!(!json.to_string().contains("local label"));
		assert!(!json.to_string().contains("verify_params"));
		let restored: Transaction<'static, MockProvider> = serde_json::from_value(json).unwrap();
		assert_eq!(restored.tx_id().unwrap(), tx.tx_id().unwrap());
		assert_eq!(restored.try_to_array().unwrap(), tx.try_to_array().unwrap());
		assert!(restored.signers.iter().all(|s| matches!(s, Signer::TransactionSigner(_))));
		assert!(restored.network.is_none());
	}

	#[test]
	fn transaction_json_reads_rpc_and_older_sdk_representations() {
		use crate::builder::TransactionSigner;
		let hash = H160::from_low_u64_be(17);
		let raw = TransactionSigner::new(hash, WitnessScope::CALLED_BY_ENTRY).unwrap();
		let account = AccountSigner::called_by_entry(&Account::from(hash)).unwrap();
		let mut value = serde_json::json!({
			"version":0,"nonce":1,"validuntilblock":2,"sysfee":5,"netfee":"4","size":100,
			"script":"AP8B","attributes":[],"witnesses":[]
		});
		for signer in [
			serde_json::json!(raw),
			serde_json::json!({"TransactionSigner":raw}),
			serde_json::json!(account),
		] {
			value["signers"] = serde_json::json!([signer]);
			for script in [serde_json::json!("AP8B"), serde_json::json!([0, 255, 1])] {
				value["script"] = script;
				let tx: Transaction<'static, MockProvider> =
					serde_json::from_value(value.clone()).unwrap();
				assert_eq!(*tx.signers[0].get_signer_hash(), hash);
				assert_eq!(tx.script, [0, 255, 1]);
				assert_eq!((tx.sys_fee, tx.net_fee), (5, 4));
			}
		}
	}

	#[test]
	fn test_deserialize_rejects_missing_script_field() {
		let value = serde_json::json!({
			"version": 0,
			"nonce": 1,
			"validuntilblock": 1,
			"signers": [],
			"size": 0,
			"sysfee": "0",
			"netfee": "0",
			"attributes": [],
			"witnesses": []
		});

		let result = serde_json::from_value::<Transaction<'static, MockProvider>>(value);
		assert!(result.is_err());
	}

	#[test]
	fn test_deserialize_rejects_non_string_script_field() {
		let value = serde_json::json!({
			"version": 0,
			"nonce": 1,
			"validuntilblock": 1,
			"signers": [],
			"size": 0,
			"sysfee": "0",
			"netfee": "0",
			"attributes": [],
			"script": 123,
			"witnesses": []
		});

		let result = serde_json::from_value::<Transaction<'static, MockProvider>>(value);
		assert!(result.is_err());
	}

	#[tokio::test]
	async fn tracking_scans_only_requested_indices_and_stops_at_inclusion() {
		use serde_json::json;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let tx = submit_fixture(&client, 42).await;
		let hash = tx.tx_id().unwrap();
		provider.push_result("getblockcount", json!(50));
		provider.push_result_with_params(
			"getblock",
			json!([42, 1]),
			json!({"index":42, "merkleroot":"00".repeat(32),"tx":[]}),
		);
		provider.push_result_with_params(
			"getblock",
			json!([43, 1]),
			json!({"index":43, "merkleroot":hash,"tx":[{"hash":hash}]}),
		);
		tx.track_tx(3).await.unwrap();
		provider.assert_request("getblockcount", json!([])).unwrap();
		provider.assert_request("getblock", [42, 1]).unwrap();
		provider.assert_request("getblock", [43, 1]).unwrap();
		assert!(provider.take_requests().is_empty());
		assert!(
			matches!(tx.track_tx(1).await, Err(TransactionError::NotIncluded {hash: h, first_block:42, last_block:42}) if h==hash)
		);
		provider.push_result_with_params(
			"getblock",
			json!([42, 1]),
			json!({"index":44, "merkleroot":hash,"tx":[{"hash":hash}]}),
		);
		assert!(tx.track_tx(1).await.unwrap_err().to_string().contains("received block 44"));
	}

	fn broadcast_fixture(client: &RpcClient<MockProvider>) -> Transaction<'_, MockProvider> {
		Transaction {
			network: Some(client),
			script: vec![0x40],
			valid_until_block: 100,
			signers: vec![AccountSigner::none_hash160(H160::from_low_u64_be(8)).unwrap().into()],
			witnesses: vec![Witness::default()],
			..Default::default()
		}
	}

	#[tokio::test]
	async fn offline_multisig_uses_frozen_transaction_and_matches_builder_signature_order() {
		use crate::{
			builder::TransactionBuilder,
			crypto::{KeyPair, KeyPairExt},
			neo_clients::node_version_json,
			neo_protocol::AccountTrait,
		};
		use serde_json::json;
		let provider = MockProvider::new();
		provider.push_result("getversion", node_version_json());
		provider.push_result(
			"invokescript",
			json!({
				"script":"EQ==","state":"HALT","gasconsumed":"30","exception":null,"stack":[]
			}),
		);
		provider.push_result("calculatenetworkfee", json!({"networkfee":500}));
		let client = RpcClient::new(provider.clone());
		let magic = client.network().await.unwrap();
		let a = KeyPair::generate().unwrap();
		let b = KeyPair::generate().unwrap();
		let mut keys = [a.public_key_ref(), b.public_key_ref()];
		let account = Account::multi_sig_from_public_keys(&mut keys, 2).unwrap();
		let script = account.verification_script().as_ref().unwrap();
		let builder = TransactionBuilder::with_client(&client)
			.extend_script(vec![0x11])
			.valid_until_block(100)
			.unwrap()
			.set_signers(vec![AccountSigner::called_by_entry(&account).unwrap().into()])
			.unwrap();
		let unsigned = builder.clone().get_unsigned_tx().await.unwrap();
		let hash = unsigned.tx_id().unwrap();
		let data = unsigned.get_hash_data().await.unwrap();
		let mut offline: Transaction<'_, MockProvider> =
			serde_json::from_slice(&serde_json::to_vec(&unsigned).unwrap()).unwrap();
		assert!(offline.network.is_none());
		assert_eq!(offline.get_hash_data_for_network(magic).unwrap(), data);
		assert_eq!(&data[..4], &magic.to_le_bytes());
		assert!(data[4..].iter().rev().eq(hash.as_bytes()));
		let signatures = vec![
			(b.public_key_ref(), KeyPairExt::sign(&b, &data).unwrap()),
			(a.public_key_ref(), KeyPairExt::sign(&a, &data).unwrap()),
		];
		provider.take_requests();
		assert!(offline.add_multi_sig_witness(magic ^ 1, script, &signatures).is_err());
		assert!(offline.add_multi_sig_witness(magic, script, &signatures[..1]).is_err());
		let wrong = VerificationScript::try_from_multi_sig(&mut keys, 1).unwrap();
		assert!(offline.add_multi_sig_witness(magic, &wrong, &signatures).is_err());
		offline.net_fee += 1;
		assert!(offline.add_multi_sig_witness(magic, script, &signatures).is_err());
		offline.net_fee -= 1;
		assert!(offline.witnesses.is_empty());
		offline.add_multi_sig_witness(magic, script, &signatures).unwrap();
		assert!(offline.add_multi_sig_witness(magic, script, &signatures).is_err());
		assert_eq!(offline.witnesses.len(), 1);
		assert_eq!(offline.tx_id().unwrap(), hash);
		assert!(provider.take_requests().is_empty());
		let builder = builder.set_multi_sig_signatures(&account.get_script_hash(), signatures);
		let signed = builder.clone().sign().await.unwrap();
		assert_eq!(signed.try_to_array().unwrap(), offline.try_to_array().unwrap());
		provider.push_result("calculatenetworkfee", json!({"networkfee":501}));
		assert!(matches!(builder.sign().await, Err(BuilderError::SignerConfiguration(_))));
	}

	#[test]
	fn oracle_result_must_be_empty_unless_the_request_succeeded() {
		let client = RpcClient::new(MockProvider::new());
		let mut tx = broadcast_fixture(&client);
		let invalid = TransactionAttribute::OracleResponse(OracleResponse::new(
			7,
			OracleResponseCode::NotFound,
			vec![1],
		));
		assert!(invalid.try_size().is_err());
		assert!(invalid.try_to_bytes().is_err());
		tx.attributes.push(invalid);
		assert!(tx.try_to_array().is_err());
		assert!(tx.tx_id().is_err());
		assert!(tx.prepare_broadcast().is_err());
		tx.attributes[0] = TransactionAttribute::OracleResponse(OracleResponse::new(
			7,
			OracleResponseCode::NotFound,
			vec![],
		));
		let bytes = tx.try_to_array().unwrap();
		let restored = Transaction::<MockProvider>::from_bytes(&bytes).unwrap();
		assert_eq!(restored.attributes, tx.attributes);
	}

	#[test]
	fn exact_transaction_import_checks_boundaries_and_preserves_stream_decoding() {
		let client = RpcClient::new(MockProvider::new());
		let tx = broadcast_fixture(&client);
		let bytes = tx.try_to_array().unwrap();
		let parsed = Transaction::<MockProvider>::from_bytes(&bytes).unwrap();
		assert!(parsed.network.is_none());
		assert_eq!(parsed.size as usize, bytes.len());
		assert_eq!(parsed.tx_id().unwrap(), tx.tx_id().unwrap());
		assert_eq!(parsed.try_to_array().unwrap(), bytes);
		for end in 0..bytes.len() {
			assert!(Transaction::<MockProvider>::from_bytes(&bytes[..end]).is_err());
		}

		let pair = bytes.repeat(2);
		assert!(Transaction::<MockProvider>::from_bytes(&pair).is_err());
		let mut reader = Decoder::new(&pair);
		for _ in 0..2 {
			let decoded = Transaction::<MockProvider>::decode(&mut reader).unwrap();
			assert_eq!(decoded.tx_id().unwrap(), tx.tx_id().unwrap());
		}
		assert!(reader.remaining_slice().is_empty());

		let mut padded = bytes;
		// The signer count immediately follows the 25-byte fixed header.
		padded.splice(25..26, [0xfd, 1, 0]);
		assert!(Transaction::<MockProvider>::from_bytes(&padded).is_err());
		let oversized = vec![0; NeoConstants::MAX_TRANSACTION_SIZE as usize + 1];
		assert!(matches!(
			Transaction::<MockProvider>::from_bytes(&oversized),
			Err(TransactionError::TxTooLarge)
		));
	}

	#[tokio::test]
	async fn typed_submission_rejects_malformed_transactions_before_any_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		for case in 0..10 {
			let mut tx = broadcast_fixture(&client);
			match case {
				0 => {
					tx.signers.clear();
					tx.witnesses.clear();
				},
				1 => tx.witnesses.clear(),
				2 => tx.script.clear(),
				3 => tx.version = 1,
				4 => tx.sys_fee = -1,
				5 => tx.net_fee = -1,
				6 => {
					tx.sys_fee = i64::MAX;
					tx.net_fee = 1;
				},
				7 => tx.valid_until_block = 0,
				8 => tx.attributes = vec![TransactionAttribute::HighPriority; 2],
				_ => {
					tx.attributes = vec![
						TransactionAttribute::HighPriority;
						NeoConstants::MAX_TRANSACTION_ATTRIBUTES as usize
					]
				},
			}
			assert!(tx.send_tx().await.is_err(), "{case}");
			assert!(client.send_transaction(tx).await.is_err(), "{case}");
			assert!(provider.take_requests().is_empty(), "case {case} contacted the node");
		}
	}

	async fn submit_fixture<'a>(
		client: &'a RpcClient<MockProvider>,
		start: u32,
	) -> Transaction<'a, MockProvider> {
		let mut tx = broadcast_fixture(client);
		let provider = client.as_ref();
		provider.push_result("getblockcount", start.into());
		provider.push_result("sendrawtransaction", serde_json::json!({"hash":tx.tx_id().unwrap()}));
		tx.send_tx().await.unwrap();
		provider.take_requests();
		tx
	}

	#[tokio::test]
	async fn tracking_never_accepts_a_block_after_expiry() {
		use serde_json::json;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let tx = submit_fixture(&client, 99).await;
		provider.push_result("getblockcount", json!(102));
		for index in 99..=100 {
			provider.push_result_with_params(
				"getblock",
				json!([index, 1]),
				json!({"index":index,"merkleroot":"00".repeat(32),"tx":[]}),
			);
		}
		provider.push_result_with_params(
			"getblock",
			json!([101, 1]),
			json!({"index":101,"merkleroot":tx.tx_id().unwrap(),"tx":[{"hash":tx.tx_id().unwrap()}]}),
		);
		let error = tx.track_tx(3).await.unwrap_err();
		assert!(
			matches!(error, TransactionError::TransactionExpired {hash, valid_until_block: 100} if hash == tx.tx_id().unwrap())
		);
		assert_eq!(provider.take_requests().len(), 3);
	}

	#[tokio::test]
	async fn tracking_accepts_inclusion_in_the_last_valid_block() {
		use serde_json::json;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let tx = submit_fixture(&client, 100).await;
		let hash = tx.submitted_hash().unwrap();
		provider.push_result("getblockcount", json!(103));
		provider
			.push_result("getblock", json!({"index":100,"merkleroot":hash,"tx":[{"hash":hash}]}));
		assert_eq!(tx.track_tx_with_timeout(u32::MAX, Duration::from_secs(3)).await.unwrap(), 100);
		assert_eq!(provider.take_requests().len(), 2);
	}

	#[tokio::test]
	async fn tracking_timeouts_preserve_the_id_and_bound_idle_polling() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone()).interval(Duration::from_secs(45));
		let tx = submit_fixture(&client, 40).await;
		let id = tx.tx_id().unwrap();
		assert_eq!(client.tracking_idle_timeout(), Duration::from_secs(90));
		for limit in [Duration::ZERO, Duration::from_millis(40)] {
			let error =
				tokio::time::timeout(Duration::from_secs(3), tx.track_tx_with_timeout(5, limit))
					.await
					.unwrap()
					.unwrap_err();
			assert!(
				matches!(error, TransactionError::TrackingTimeout{hash,timeout} if hash==id && timeout==limit)
			);
			assert!(
				matches!(crate::neo_error::unified::NeoError::from(error), crate::neo_error::unified::NeoError::Transaction{tx_hash:Some(hash),..} if hash==format!("{id:#x}"))
			);
			assert_eq!(provider.take_requests().len(), usize::from(!limit.is_zero()));
		}
	}

	#[tokio::test]
	async fn tracking_retry_after_a_lost_reply_keeps_the_original_range() {
		use serde_json::json;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut tx = broadcast_fixture(&client);
		let hash = tx.tx_id().unwrap();
		provider.push_result("getblockcount", json!(40));
		provider.push_result("sendrawtransaction", json!({"invalid":"response"}));
		assert!(tx.send_tx().await.is_err());
		assert_eq!(tx.uncertain_submission(), Some(hash));
		provider.push_result("getblockcount", json!(80));
		provider.push_result("sendrawtransaction", json!({"hash":hash}));
		tx.send_tx().await.unwrap();
		assert_eq!(tx.uncertain_submission(), None);
		provider
			.push_result("getblock", json!({"index":40,"merkleroot":hash,"tx":[{"hash":hash}]}));
		assert_eq!(tx.track_tx_with_timeout(1, Duration::from_secs(3)).await.unwrap(), 40);
		assert_eq!(tx.submitted_hash(), Some(hash));
		let restored: Transaction<'_, MockProvider> =
			serde_json::from_value(serde_json::to_value(&tx).unwrap()).unwrap();
		assert!(restored.submitted_hash().is_none());
	}

	#[tokio::test]
	async fn broadcast_only_accepts_duplicate_codes_from_the_submission_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut tx = broadcast_fixture(&client);
		let error = |code| crate::neo_clients::JsonRpcError {
			code,
			message: "invalid request".into(),
			data: None,
		};
		provider.push_error("getblockcount", error(-501));
		assert!(tx.broadcast(true).await.is_err());
		assert!(tx.submitted_hash().is_none());
		provider.push_result("getblockcount", 40.into());
		for code in [-32601, -32602] {
			provider.push_error("sendrawtransaction", error(code));
			assert!(tx.broadcast(true).await.is_err());
			assert!(tx.submitted_hash().is_none());
		}
	}

	#[tokio::test]
	async fn tracking_an_already_mined_transaction_checks_its_original_block() {
		use serde_json::json;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut tx = broadcast_fixture(&client);
		provider.push_result("getblockcount", json!(75));
		provider.push_error(
			"sendrawtransaction",
			crate::neo_clients::JsonRpcError {
				code: -501,
				message: "already on chain".into(),
				data: None,
			},
		);
		assert!(tx.send_tx().await.is_err());
		provider.take_requests();
		let hash = tx.tx_id().unwrap();
		provider.push_result_with_params(
			"gettransactionheight",
			json!([hex::encode(hash)]),
			json!(60),
		);
		provider.push_result_with_params(
			"getblock",
			json!([60, 1]),
			json!({"index":60,"merkleroot":hash,"tx":[{"hash":hash}]}),
		);
		provider.push_result("getblockcount", json!(76));
		tx.track_tx(1).await.unwrap();
		assert_eq!(provider.take_requests().len(), 2);
		provider.push_result_with_params(
			"getblock",
			json!([60, 1]),
			json!({"index":60,"merkleroot":"00".repeat(32),"tx":[]}),
		);
		assert!(tx.track_tx(1).await.is_err());
	}

	#[tokio::test]
	async fn tracking_checks_for_mutation_and_resets_after_a_new_broadcast() {
		use serde_json::json;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut tx = submit_fixture(&client, 40).await;
		tx.nonce += 1;
		let new_hash = tx.tx_id().unwrap();
		provider.push_result("getblockcount", json!(41));
		provider.push_result(
			"getblock",
			json!({"index":40,"merkleroot":new_hash,"tx":[{"hash":new_hash}]}),
		);
		provider.push_result("getapplicationlog", json!({"txid":new_hash,"executions":[]}));
		assert!(
			matches!(tx.track_tx(1).await,Err(TransactionError::TransactionChanged{submitted,current}) if Some(submitted)==tx.submitted_hash() && current==new_hash)
		);
		assert!(matches!(
			tx.get_application_log(&client).await,
			Err(TransactionError::TransactionChanged { .. })
		));
		assert!(provider.take_requests().is_empty());
		provider.push_result("getblockcount", json!(50));
		provider.push_result("sendrawtransaction", json!({"hash":new_hash}));
		tx.send_tx().await.unwrap();
		provider.push_result("getblockcount", json!(51));
		provider.push_result(
			"getblock",
			json!({"index":50,"merkleroot":new_hash,"tx":[{"hash":new_hash}]}),
		);
		tx.track_tx(1).await.unwrap();
	}

	#[tokio::test]
	async fn wrong_broadcast_hash_does_not_enable_tracking() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut tx = broadcast_fixture(&client);
		provider.push_result("getblockcount", 40.into());
		provider.push_result("sendrawtransaction", serde_json::json!({"hash": H256::zero()}));
		assert!(matches!(
			tx.send_tx().await,
			Err(TransactionError::BroadcastHashMismatch { expected, actual })
				if expected == tx.tx_id().unwrap() && actual == H256::zero()
		));
		assert!(tx.submitted_hash().is_none());
	}

	#[tokio::test]
	async fn transaction_rejects_unrelated_application_logs() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let tx = submit_fixture(&client, 40).await;
		for key in ["txid", "blockhash"] {
			provider.push_result(
				"getapplicationlog",
				serde_json::json!({(key): H256::zero(), "executions":[]}),
			);
			assert!(matches!(
				tx.get_application_log(&client).await,
				Err(TransactionError::IllegalState(message)) if message.contains("does not match transaction")
			));
		}
	}

	#[tokio::test]
	async fn rejected_broadcast_does_not_enable_tracking() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut tx = broadcast_fixture(&client);
		provider.push_result("getblockcount", 40.into());
		provider.push_error(
			"sendrawtransaction",
			crate::neo_clients::JsonRpcError {
				code: -504,
				message: "insufficient fee".into(),
				data: None,
			},
		);
		assert!(matches!(tx.send_tx().await, Err(TransactionError::ProviderError(_))));
		assert!(tx.submitted_hash().is_none());
		assert!(
			tx.track_tx(1)
				.await
				.unwrap_err()
				.to_string()
				.contains("before it has been sent")
		);
		provider.push_result("sendrawtransaction", serde_json::json!({"hash":tx.tx_id().unwrap()}));
		tx.send_tx().await.unwrap();
		provider.push_result("getblockcount", 50.into());
		tx.send_tx().await.unwrap();
		assert_eq!(tx.submission.unwrap().first_block, 40);
	}

	#[tokio::test]
	async fn test_send_tx_rejects_signer_with_too_many_allowed_contracts() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client: &'static _ = {
			let mut mock_provider = mock_provider.lock().await;
			mock_provider
				.mock_get_block_count(1000)
				.await
				.mock_send_raw_transaction(RawTransaction { hash: H256::zero() })
				.await
				.mount_mocks()
				.await;
			Box::leak(Box::new(mock_provider.into_client()))
		};

		let mut signer = AccountSigner::none(&Account::from(H160::zero())).unwrap();
		signer.set_scope(WitnessScope::CUSTOM_CONTRACTS);
		signer
			.get_allowed_contracts_mut()
			.extend((0..=NeoConstants::MAX_SIGNER_SUBITEMS).map(|_| H160::zero()));

		let mut tx = transaction_with_signer(signer.into());
		tx.network = Some(client);
		tx.witnesses = vec![Witness::default()];

		assert!(matches!(
			tx.send_tx().await,
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("Allowed contracts")
		));
	}

	#[test]
	fn test_tx_id_rejects_oversized_oracle_response_attribute() {
		let tx = transaction_with_attribute(TransactionAttribute::OracleResponse(
			OracleResponse::new(1, OracleResponseCode::Success, vec![0_u8; u16::MAX as usize + 1]),
		));

		assert!(matches!(
			tx.tx_id(),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("exceeds maximum length")
		));
	}

	#[test]
	fn test_try_to_array_matches_legacy_for_valid_oracle_response_attribute() {
		let tx = transaction_with_attribute(TransactionAttribute::OracleResponse(
			OracleResponse::new(7, OracleResponseCode::Success, vec![1_u8, 2, 3]),
		));

		assert_eq!(tx.try_to_array().unwrap(), tx.to_array());
	}

	#[test]
	fn test_tx_id_matches_canonical_single_sha256_hash() {
		let tx = transaction_with_attribute(TransactionAttribute::HighPriority);
		use crate::crypto::HashableForVec;
		let encoded = tx.encode_unsigned().unwrap();
		let mut digest = encoded.to_bytes().sha256();
		digest.reverse();
		let id = H256::from_slice(&digest);
		assert_eq!(tx.tx_id().unwrap(), id);

		let mut signed = tx;
		signed.add_witness(Witness::from_scripts(vec![1, 2, 3], vec![4, 5]));
		assert_eq!(signed.tx_id().unwrap(), id);
		assert_eq!(signed.to_canonical().witnesses().len(), 1);
	}
}
