/// A builder for constructing and configuring NEO blockchain transactions.
///
/// The `TransactionBuilder` provides a fluent interface for setting various transaction parameters
/// such as version, nonce, validity period, signers, fees, and script. Once configured, it can
/// generate an unsigned transaction.
///
/// # Fields
///
/// - `client`: An optional reference to an RPC client for network operations.
/// - `version`: The transaction version.
/// - `nonce`: A random number to prevent transaction duplication.
/// - `valid_until_block`: The block height until which the transaction is valid.
/// - `signers`: A list of transaction signers.
/// - `additional_network_fee`: Additional network fee for the transaction.
/// - `additional_system_fee`: Additional system fee for the transaction.
/// - `attributes`: Transaction attributes.
/// - `script`: The transaction script.
/// - `fee_consumer`: An optional closure for fee-related operations.
/// - `fee_error`: An optional error related to fee calculations.
///
/// # Example
///
/// ```rust,no_run
/// use neo3::neo_builder::TransactionBuilder;
/// use neo3::neo_clients::{HttpProvider, RpcClient};
///
/// #[tokio::main]
/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
///     let client = RpcClient::new(provider);
///     let tx_builder = TransactionBuilder::with_client(&client);
///     let tx_builder = tx_builder.version(0);
///     let tx_builder = tx_builder.nonce(1)?;
///     let tx_builder = tx_builder.valid_until_block(100)?;
///     let tx_builder = tx_builder.extend_script(vec![0x01, 0x02, 0x03]);
///
///     let unsigned_tx = tx_builder.get_unsigned_tx().await?;
///     Ok(())
/// }
/// ```
///
/// # Note
///
/// This builder implements `Debug`, `Clone`, `Eq`, `PartialEq`, and `Hash` traits.
/// It uses generics to allow for different types of JSON-RPC providers.
use std::{
	collections::HashMap,
	fmt::Debug,
	hash::{Hash, Hasher},
	iter::Iterator,
	sync::Arc,
};

use crate::builder::SignerTrait;
use crate::neo_builder::transaction::gas_estimator::parse_gas_consumed;
use getset::{CopyGetters, Getters};
use hex_literal::hex;
use once_cell::sync::Lazy;
use primitive_types::H160;
// Import from neo_types
use crate::neo_types::{
	Bytes, ContractParameter, ContractParameterExt, InvocationResult, ScriptHash,
};

// Import transaction types from neo_builder
use crate::neo_builder::{
	BuilderError,
	transaction::{
		Signer, SignerType, Transaction, TransactionAttribute, TransactionAttributeExt,
		TransactionError, VerificationScript, Witness, WitnessExt, WitnessScope,
	},
};

// Import other modules
use crate::{
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_config::{NEOCONFIG, NeoConstants},
	neo_crypto::{KeyPairExt, Secp256r1PublicKey, Secp256r1PublicKeyExt, Secp256r1Signature},
	neo_protocol::AccountTrait,
};

// Import Account from neo_protocol
use crate::neo_protocol::Account;

#[derive(Getters, CopyGetters)]
pub struct TransactionBuilder<'a, P: JsonRpcProvider + 'static> {
	pub(crate) client: Option<&'a RpcClient<P>>,
	version: u8,
	nonce: u32,
	valid_until_block: Option<u32>,
	#[getset(get = "pub")]
	pub(crate) signers: Vec<Signer>,
	#[getset(get = "pub")]
	additional_network_fee: u64,
	#[getset(get = "pub")]
	additional_system_fee: u64,
	system_margin_percent: u8,
	#[getset(get = "pub")]
	attributes: Vec<TransactionAttribute>,
	#[getset(get = "pub")]
	script: Option<Bytes>,
	fee_consumer: Option<Arc<dyn Fn(i64, i64) + Send + Sync>>,
	fee_error: Option<TransactionError>,
	allows_transmission_on_fault: Option<bool>,
	multi_sig_signatures: HashMap<H160, Vec<(Secp256r1PublicKey, Secp256r1Signature)>>,
}

// Freeze the locally validated payload while the SDK resolves the expiry.
// Only the validity height may change before pricing and signing.
pub(crate) struct SigningPlan<'a, P: JsonRpcProvider + 'static> {
	builder: TransactionBuilder<'a, P>,
	client: &'a RpcClient<P>,
}

impl<'a, P: JsonRpcProvider + 'static> SigningPlan<'a, P> {
	pub(crate) fn valid_until_block(mut self, block: u32) -> Result<Self, TransactionError> {
		self.builder = self.builder.valid_until_block(block)?;
		Ok(self)
	}

	// Resolve the signing network before pricing so the first transaction
	// uses the node's actual validity limit. The SDK resolves it with expiry.
	async fn sign(self, transfer: bool) -> Result<Transaction<'a, P>, BuilderError> {
		let magic = self.client.network().await.map_err(TransactionError::from)?;
		self.sign_with_checks(magic, transfer, |_, _| Ok(())).await
	}

	pub(crate) async fn sign_with_checks(
		mut self,
		magic: u32,
		require_transfer_success: bool,
		check_fees: impl FnOnce(i64, i64) -> Result<(), BuilderError>,
	) -> Result<Transaction<'a, P>, BuilderError> {
		let multi_sig_signatures_snapshot = std::mem::take(&mut self.builder.multi_sig_signatures);

		let client = self.client;
		let mut unsigned_tx =
			self.builder.build_validated_tx(client, require_transfer_success).await?;
		check_fees(unsigned_tx.sys_fee, unsigned_tx.net_fee)?;
		let tx_bytes = unsigned_tx.get_hash_data_for_network(magic)?;

		for signer in &unsigned_tx.signers {
			let witness = match signer {
				Signer::AccountSigner(signer) if signer.account().is_multi_sig() => {
					let collected = multi_sig_signatures_snapshot
						.get(signer.get_signer_hash())
						.map(Vec::as_slice)
						.unwrap_or_default();
					TransactionBuilder::<P>::create_multi_sig_witness_for_account(
						signer.account(),
						collected,
						&tx_bytes,
					)?
				},
				Signer::AccountSigner(signer) => {
					let key = TransactionBuilder::<P>::signing_key(signer.account())?;
					super::witness::single_sig_witness(&tx_bytes, key)?
				},
				Signer::ContractSigner(signer) => {
					super::witness::contract_witness(signer.verify_params())?
				},
				Signer::TransactionSigner(_) => {
					return Err(BuilderError::SignerConfiguration(
						"A transaction signer has no local account".into(),
					));
				},
			};
			unsigned_tx.witnesses.push(witness);
		}
		unsigned_tx.refresh_signed_size()?;
		Ok(unsigned_tx)
	}
}

impl<'a, P: JsonRpcProvider + 'static> Debug for TransactionBuilder<'a, P> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("TransactionBuilder")
			.field("version", &self.version)
			.field("nonce", &self.nonce)
			.field("valid_until_block", &self.valid_until_block)
			.field("signers", &self.signers)
			.field("additional_network_fee", &self.additional_network_fee)
			.field("additional_system_fee", &self.additional_system_fee)
			.field("attributes", &self.attributes)
			.field("script", &self.script)
			.field("system_margin_percent", &self.system_margin_percent)
			.field("has_fee_consumer", &self.fee_consumer.is_some())
			.field("fee_error", &self.fee_error)
			.field("allows_transmission_on_fault", &self.allows_transmission_on_fault)
			.finish()
	}
}

impl<'a, P: JsonRpcProvider + 'static> Clone for TransactionBuilder<'a, P> {
	fn clone(&self) -> Self {
		Self {
			client: self.client,
			version: self.version,
			nonce: self.nonce,
			valid_until_block: self.valid_until_block,
			signers: self.signers.clone(),
			additional_network_fee: self.additional_network_fee,
			additional_system_fee: self.additional_system_fee,
			system_margin_percent: self.system_margin_percent,
			attributes: self.attributes.clone(),
			script: self.script.clone(),
			fee_consumer: self.fee_consumer.clone(),
			fee_error: self.fee_error.clone(),
			allows_transmission_on_fault: self.allows_transmission_on_fault,
			multi_sig_signatures: self.multi_sig_signatures.clone(),
		}
	}
}

impl<'a, P: JsonRpcProvider + 'static> Eq for TransactionBuilder<'a, P> {}

impl<'a, P: JsonRpcProvider + 'static> PartialEq for TransactionBuilder<'a, P> {
	fn eq(&self, other: &Self) -> bool {
		self.version == other.version
			&& self.nonce == other.nonce
			&& self.valid_until_block == other.valid_until_block
			&& self.signers == other.signers
			&& self.additional_network_fee == other.additional_network_fee
			&& self.additional_system_fee == other.additional_system_fee
			&& self.system_margin_percent == other.system_margin_percent
			&& self.attributes == other.attributes
			&& self.script == other.script
			&& self.allows_transmission_on_fault == other.allows_transmission_on_fault
	}
}

impl<'a, P: JsonRpcProvider + 'static> Hash for TransactionBuilder<'a, P> {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.version.hash(state);
		self.nonce.hash(state);
		self.valid_until_block.hash(state);
		self.signers.hash(state);
		self.additional_network_fee.hash(state);
		self.additional_system_fee.hash(state);
		self.system_margin_percent.hash(state);
		// The canonical `TransactionAttribute` does not implement `Hash`;
		// hashing its canonical binary encoding is content-equivalent.
		for attribute in &self.attributes {
			attribute.try_to_bytes().unwrap_or_default().hash(state);
		}
		self.script.hash(state);
		self.allows_transmission_on_fault.hash(state);
	}
}

impl<'a, P: JsonRpcProvider + 'static> Default for TransactionBuilder<'a, P> {
	fn default() -> Self {
		Self::new()
	}
}

impl<'a, P: JsonRpcProvider + 'static> TransactionBuilder<'a, P> {
	/// Sets the script for the transaction.
	///
	/// # Arguments
	///
	/// * `script` - The script bytes.
	///
	/// # Returns
	///
	/// The `TransactionBuilder` for method chaining.
	#[must_use]
	pub fn set_script(mut self, script: Option<Bytes>) -> Self {
		self.script = script;
		self
	}

	/// Use the same execution quote for the base fee and the SDK's priority margin.
	#[must_use]
	pub(crate) fn with_fee_policy(mut self, policy: crate::sdk::FeePolicy) -> Self {
		use crate::sdk::FeePolicy;
		let (percent, system, network) = match policy {
			FeePolicy::Dynamic { priority } => (priority.margin_percent(), 0, 0),
			FeePolicy::Fixed { additional_system_fee, additional_network_fee } => {
				(0, additional_system_fee, additional_network_fee)
			},
		};
		self.system_margin_percent = percent;
		self.additional_system_fee = system;
		self.additional_network_fee = network;
		self
	}

	/// Sets the additional network fee.
	///
	/// # Arguments
	///
	/// * `fee` - The additional network fee in GAS base units.
	///
	/// # Returns
	///
	/// The `TransactionBuilder` for method chaining.
	#[must_use]
	pub fn set_additional_network_fee(mut self, fee: u64) -> Self {
		self.additional_network_fee = fee;
		self
	}

	/// Sets the additional system fee.
	///
	/// # Arguments
	///
	/// * `fee` - The additional system fee in GAS base units.
	///
	/// # Returns
	///
	/// The `TransactionBuilder` for method chaining.
	#[must_use]
	pub fn set_additional_system_fee(mut self, fee: u64) -> Self {
		self.additional_system_fee = fee;
		self
	}
}

pub static GAS_TOKEN_HASH: Lazy<ScriptHash> = Lazy::new(|| {
	// Compile-time validated hex string (avoids runtime parsing and panics).
	ScriptHash::from(hex!("d2a4cff31913016155e38e474a2c06d08be276cf"))
});

impl<'a, P: JsonRpcProvider + 'static> TransactionBuilder<'a, P> {
	// const GAS_TOKEN_HASH: ScriptHash = ScriptHash::from_str("d2a4cff31913016155e38e474a2c06d08be276cf").unwrap();
	pub const BALANCE_OF_FUNCTION: &'static str = "balanceOf";
	/// A key that only lends a verification script of the right encoded shape to a
	/// fee quote; it is not a trust root and signs nothing.
	pub const DUMMY_PUB_KEY: &'static str = ESTIMATED_PUBLIC_KEY;

	/// Creates a new `TransactionBuilder` instance with default values.
	///
	/// # Returns
	///
	/// A new `TransactionBuilder` instance with default values.
	///
	/// # Examples
	///
	/// ```rust
	/// use neo3::neo_builder::TransactionBuilder;
	/// use neo3::neo_clients::HttpProvider;
	///
	/// let tx_builder: TransactionBuilder<'_, HttpProvider> = TransactionBuilder::default();
	/// ```
	#[must_use]
	pub fn new() -> Self {
		Self {
			client: None,
			version: 0,
			nonce: rand::random::<u32>(),
			valid_until_block: None,
			signers: Vec::new(),
			additional_network_fee: 0,
			additional_system_fee: 0,
			system_margin_percent: 0,
			attributes: Vec::new(),
			script: None,
			fee_consumer: None,
			fee_error: None,
			allows_transmission_on_fault: None,
			multi_sig_signatures: HashMap::new(),
		}
	}

	/// Creates a new `TransactionBuilder` instance with a client reference.
	///
	/// # Arguments
	///
	/// * `client` - A reference to an RPC client for network operations.
	///
	/// # Returns
	///
	/// A new `TransactionBuilder` instance with the specified client.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::TransactionBuilder;
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	///
	/// # async fn wrapper() -> Result<(), Box<dyn std::error::Error>> {
	/// let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	/// let client = RpcClient::new(provider);
	/// let tx_builder = TransactionBuilder::with_client(&client);
	/// # Ok(())
	/// # }
	/// ```
	#[must_use]
	pub fn with_client(client: &'a RpcClient<P>) -> Self {
		Self {
			client: Some(client),
			version: 0,
			nonce: rand::random::<u32>(),
			valid_until_block: None,
			signers: Vec::new(),
			additional_network_fee: 0,
			additional_system_fee: 0,
			system_margin_percent: 0,
			attributes: Vec::new(),
			script: None,
			fee_consumer: None,
			fee_error: None,
			allows_transmission_on_fault: None,
			multi_sig_signatures: HashMap::new(),
		}
	}

	/// Allows building transactions even when script invocation ends in `FAULT`.
	///
	/// By default, the SDK refuses to build a transaction if `invokescript` returns a fault state.
	/// This method overrides that behavior for this builder instance.
	#[must_use]
	pub fn allow_transmission_on_fault(mut self) -> Self {
		self.allows_transmission_on_fault = Some(true);
		self
	}

	/// Forces the builder to reject `FAULT` results from script invocation.
	///
	/// This overrides any global `NEOCONFIG` setting for this builder instance.
	#[must_use]
	pub fn disallow_transmission_on_fault(mut self) -> Self {
		self.allows_transmission_on_fault = Some(false);
		self
	}

	/// Registers a collected signature from one participant of a multi-sig signer.
	///
	/// Call this method once for each signature collected from different participants
	/// before calling `sign()`. The `signer_hash` must match the hash of the multisig account.
	///
	/// # Arguments
	///
	/// * `signer_hash` - The script hash of the multisig account
	/// * `public_key` - The public key that produced the signature
	/// * `signature` - The signature over the transaction hash data
	///
	/// # Returns
	///
	/// The `TransactionBuilder` for method chaining.
	#[must_use]
	pub fn add_multi_sig_signature(
		mut self,
		signer_hash: &H160,
		public_key: Secp256r1PublicKey,
		signature: Secp256r1Signature,
	) -> Self {
		self.multi_sig_signatures
			.entry(*signer_hash)
			.or_default()
			.push((public_key, signature));
		self
	}

	/// Registers all collected signatures for a multi-sig signer at once, replacing any previously stored.
	///
	/// # Arguments
	///
	/// * `signer_hash` - The script hash of the multisig account
	/// * `signatures` - Vector of (public_key, signature) pairs collected from participants
	///
	/// # Returns
	///
	/// The `TransactionBuilder` for method chaining.
	#[must_use]
	pub fn set_multi_sig_signatures(
		mut self,
		signer_hash: &H160,
		signatures: Vec<(Secp256r1PublicKey, Secp256r1Signature)>,
	) -> Self {
		self.multi_sig_signatures.insert(*signer_hash, signatures);
		self
	}

	/// Sets the version of the transaction.
	///
	/// # Arguments
	///
	/// * `version` - The transaction version. N3 builders accept version 0.
	///
	/// # Returns
	///
	/// The `TransactionBuilder` for method chaining.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::TransactionBuilder;
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	///
	/// # async fn wrapper() -> Result<(), Box<dyn std::error::Error>> {
	/// let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	/// let client = RpcClient::new(provider);
	/// let tx_builder = TransactionBuilder::with_client(&client);
	/// let tx_builder = tx_builder.version(0);
	/// # Ok(())
	/// # }
	/// ```
	#[must_use]
	pub fn version(mut self, version: u8) -> Self {
		self.version = version;
		self
	}

	/// Sets the nonce of the transaction.
	///
	/// The nonce is a random number used to prevent transaction duplication.
	///
	/// # Arguments
	///
	/// * `nonce` - A random number to prevent transaction duplication.
	///
	/// # Returns
	///
	/// A `Result` containing the `TransactionBuilder` for method chaining,
	/// or a `TransactionError` if the nonce is invalid.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::TransactionBuilder;
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	///
	/// # async fn wrapper() -> Result<(), Box<dyn std::error::Error>> {
	/// let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	/// let client = RpcClient::new(provider);
	/// let tx_builder = TransactionBuilder::with_client(&client);
	/// let tx_builder = tx_builder.nonce(1234567890)?;
	/// # Ok(())
	/// # }
	/// ```
	pub fn nonce(mut self, nonce: u32) -> Result<Self, TransactionError> {
		// u32 can't exceed u32::MAX, so this check is redundant
		// Keeping the function signature for API compatibility
		self.nonce = nonce;
		Ok(self)
	}

	/// Sets the block height until which the transaction is valid.
	///
	/// In Neo N3, transactions have a limited validity period defined by block height.
	/// This helps prevent transaction replay attacks and cleans up the memory pool.
	///
	/// # Arguments
	///
	/// * `block` - The block height until which the transaction is valid.
	///
	/// # Returns
	///
	/// A `Result` containing the `TransactionBuilder` for method chaining,
	/// or a `TransactionError` if the block height is invalid.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::TransactionBuilder;
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	/// use neo3::neo_clients::APITrait;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	///     let client = RpcClient::new(provider);
	///     
	///     let current_height = client.get_block_count().await?.checked_sub(1).ok_or("empty chain")?;
	///     
	///     let tx_builder = TransactionBuilder::with_client(&client);
	///     let tx_builder = tx_builder.valid_until_block(current_height.saturating_add(10))?;
	///     
	///     Ok(())
	/// }
	/// ```
	pub fn valid_until_block(mut self, block: u32) -> Result<Self, TransactionError> {
		if block == 0 {
			return Err(TransactionError::InvalidBlock);
		}

		self.valid_until_block = Some(block);
		Ok(self)
	}

	// Set script
	// pub fn set_script(&mut self, script: Vec<u8>) -> &mut Self {
	// 	self.script = Some(script);
	// 	self
	// }

	pub fn first_signer(self, sender: &Account) -> Result<Self, TransactionError> {
		self.first_signer_by_hash(&sender.get_script_hash())
	}

	pub fn first_signer_by_hash(mut self, sender: &H160) -> Result<Self, TransactionError> {
		if self.signers.iter().any(|s| s.get_scope() == WitnessScope::NONE) {
			return Err(TransactionError::ScriptFormat("This transaction contains a signer with fee-only witness scope that will cover the fees. Hence, the order of the signers does not affect the payment of the fees.".to_string()));
		}
		if let Some(pos) = self.signers.iter().position(|s| s.get_signer_hash() == sender) {
			let s = self.signers.remove(pos);
			self.signers.insert(0, s);
			Ok(self)
		} else {
			Err(TransactionError::ScriptFormat(format!(
				"Could not find a signer with script hash {}. Make sure to add the signer before calling this method.",
				sender
			)))
		}
	}

	#[must_use]
	pub fn extend_script(mut self, script: Vec<u8>) -> Self {
		if let Some(ref mut existing_script) = self.script {
			existing_script.extend(script);
		} else {
			self.script = Some(script);
		}
		self
	}

	pub async fn call_invoke_script(&self) -> Result<InvocationResult, TransactionError> {
		let script = self.script.as_ref().ok_or(TransactionError::NoScript)?;
		if script.is_empty() {
			return Err(TransactionError::EmptyScript);
		}

		let client = self
			.client
			.ok_or_else(|| TransactionError::IllegalState("Client is not set".to_string()))?;

		let result = client
			.rpc_client()
			.invoke_script_bytes(script, &self.signers)
			.await
			.map_err(TransactionError::ProviderError)?;
		Ok(result)
	}

	/// Builds a transaction from the current builder configuration
	///
	/// # Returns
	///
	/// A `Result` containing the built transaction or a `TransactionError`
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::TransactionBuilder;
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	///     let client = RpcClient::new(provider);
	///     
	///     let tx_builder = TransactionBuilder::with_client(&client);
	///     let tx_builder = tx_builder.version(0)
	///               .nonce(1234567890)?
	///               .valid_until_block(100)?;
	///     
	///     let tx = tx_builder.build().await?;
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn build(self) -> Result<Transaction<'a, P>, TransactionError> {
		self.get_unsigned_tx().await
	}

	/// Validates the transaction builder configuration before building.
	///
	/// This method performs pre-flight validation to catch configuration errors
	/// early, before attempting to build or sign the transaction.
	///
	/// # Validation Checks
	///
	/// - Version is zero
	/// - NotValidBefore leaves a possible height before expiry
	/// - At least one signer is present
	/// - Script is set and non-empty
	/// - No duplicate signers
	/// - Signer count does not exceed maximum
	/// - Client is set (required for network operations)
	///
	/// # Returns
	///
	/// `Ok(())` if validation passes, or a `TransactionError` describing the issue.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::TransactionBuilder;
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	///
	/// # async fn wrapper() -> Result<(), Box<dyn std::error::Error>> {
	/// let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	/// let client = RpcClient::new(provider);
	/// let tx_builder = TransactionBuilder::with_client(&client);
	///
	/// // Validate before building
	/// match tx_builder.validate() {
	///     Ok(()) => println!("Configuration is valid"),
	///     Err(e) => println!("Validation failed: {}", e),
	/// }
	/// # Ok(())
	/// # }
	/// ```
	pub fn validate(&self) -> Result<(), TransactionError> {
		super::policy::check_version(self.version)?;
		// Check signers
		if self.signers.is_empty() {
			return Err(TransactionError::NoSigners);
		}

		Signer::validate_list(&self.signers)?;
		self.check_and_throw_if_max_attributes_exceeded(self.signers.len(), self.attributes.len())?;
		for attribute in &self.attributes {
			attribute.try_size()?;
		}

		// Even a future transaction must have at least one possible height.
		super::policy::check_window(
			&self.attributes,
			self.valid_until_block.unwrap_or(u32::MAX),
			u32::MAX,
		)?;

		// Check script
		match &self.script {
			None => return Err(TransactionError::NoScript),
			Some(script) if script.is_empty() => return Err(TransactionError::EmptyScript),
			Some(script) if script.len() > NeoConstants::MAX_TRANSACTION_SCRIPT_SIZE as usize => {
				return Err(TransactionError::TxTooLarge);
			},
			Some(_) => {},
		}

		if self
			.additional_system_fee
			.checked_add(self.additional_network_fee)
			.is_none_or(|total| total > i64::MAX as u64)
		{
			return Err(TransactionError::IllegalState("Additional fees exceed i64::MAX".into()));
		}

		// The unsigned wire format does not contain verification arguments.
		// Check them before block height and system fee requests.
		for contract in self.signers.iter().filter_map(Signer::as_contract_signer) {
			super::witness::contract_invocation(contract.verify_params()).map_err(|err| {
				TransactionError::TransactionConfiguration(format!(
					"Invalid contract witness: {err}"
				))
			})?;
		}

		// Check client is set
		if self.client.is_none() {
			return Err(TransactionError::IllegalState(
				"Client is not set. Use with_client() to set an RPC client.".to_string(),
			));
		}

		Ok(())
	}

	/// Checks if the transaction builder is ready to build a transaction.
	///
	/// This is a convenience method that returns `true` if `validate()` would succeed.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::TransactionBuilder;
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	///
	/// # async fn wrapper() -> Result<(), Box<dyn std::error::Error>> {
	/// let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	/// let client = RpcClient::new(provider);
	/// let tx_builder = TransactionBuilder::with_client(&client);
	///
	/// if tx_builder.is_ready() {
	///     println!("Ready to build transaction");
	/// }
	/// # Ok(())
	/// # }
	/// ```
	pub fn is_ready(&self) -> bool {
		self.validate().is_ok()
	}

	/// Build and price the unsigned transaction. Automatic expiry uses
	/// the endpoint's cached `getversion` limit and a fresh `getblockcount`.
	/// High-priority transactions also query the current committee.
	pub async fn get_unsigned_tx(self) -> Result<Transaction<'a, P>, TransactionError> {
		let client = self.validated_client()?;
		client.verify_expected_network().await?;
		self.build_validated_tx(client, false).await
	}

	fn validated_client(&self) -> Result<&'a RpcClient<P>, TransactionError> {
		self.validate()?;
		if !self.signers.iter().any(Self::is_account_signer) {
			return Err(TransactionError::TransactionConfiguration(
				"A transaction requires at least one signing account (i.e. an AccountSigner). None was provided.".into()
			));
		}
		self.client
			.ok_or_else(|| TransactionError::IllegalState("Missing RPC client".into()))
	}

	async fn build_validated_tx(
		mut self,
		client: &'a RpcClient<P>,
		require_transfer_success: bool,
	) -> Result<Transaction<'a, P>, TransactionError> {
		if self.valid_until_block.is_none() {
			let expiry = client.get_max_valid_until_block().await?;
			super::policy::check_window(&self.attributes, expiry, u32::MAX)?;
			self.valid_until_block = Some(expiry);
		}

		let committee =
			super::policy::committee_signer(client, &self.attributes, &self.signers).await?;

		let system_fee = checked_fee(
			self.get_system_fee(require_transfer_success).await?,
			self.additional_system_fee,
		)?;
		// Price the actual payload with temporary witnesses, then reuse the same
		// scripts, attributes and signers for signing.
		let mut tx = Transaction {
			network: Some(client),
			version: self.version,
			nonce: self.nonce,
			valid_until_block: self.valid_until_block.ok_or_else(|| {
				TransactionError::IllegalState("Missing transaction expiry".into())
			})?,
			size: 0,
			sys_fee: system_fee,
			net_fee: 0,
			signers: self.signers,
			attributes: self.attributes,
			script: self.script.ok_or(TransactionError::NoScript)?,
			witnesses: vec![],
			submission: None,
		};
		let network_fee = checked_fee(
			Self::get_network_fee(client, &mut tx, committee).await?,
			self.additional_network_fee,
		)?;
		tx.net_fee = network_fee;
		let total_fee = network_fee.checked_add(system_fee).ok_or_else(|| {
			TransactionError::IllegalState("Total fee calculation overflowed i64".into())
		})?;

		if self.fee_error.is_some() || self.fee_consumer.is_some() {
			let sender = tx.signers.first().ok_or(TransactionError::NoSigners)?;
			if !Self::is_account_signer(sender) {
				return Err(TransactionError::InvalidSender);
			}
			let balance = Self::fee_payer_balance(client, sender.get_signer_hash()).await?;
			// A valid balance above i64::MAX covers every representable fee.
			if let Ok(balance) = i64::try_from(balance)
				&& balance < total_fee
			{
				if let Some(error) = self.fee_error {
					return Err(error);
				}
				if let Some(consumer) = self.fee_consumer {
					consumer(total_fee, balance);
				}
			}
		}
		Ok(tx)
	}

	async fn get_system_fee(
		&self,
		require_transfer_success: bool,
	) -> Result<i64, TransactionError> {
		let script = self.script.as_ref().ok_or_else(|| TransactionError::NoScript)?;

		let client = self
			.client
			.ok_or_else(|| TransactionError::IllegalState("Client is not set".to_string()))?;

		let response = client
			.invoke_script_bytes(script, &self.signers)
			.await
			.map_err(TransactionError::ProviderError)?;

		// Inspect the same execution used for pricing. A single transfer
		// needs a positive response even if generic fault transmission is enabled.
		if require_transfer_success {
			response
				.require_transfer_success()
				.map_err(|e| TransactionError::TransactionConfiguration(e.to_string()))?;
		}

		// Check if the VM execution resulted in a fault
		if response.has_state_fault() {
			// Get the current configuration for allowing transmission on fault.
			//
			// Prefer a per-builder override when set; otherwise fall back to the global `NEOCONFIG`.
			let allows_fault = match self.allows_transmission_on_fault {
				Some(allows_fault) => allows_fault,
				None => {
					NEOCONFIG
						.lock()
						.map_err(|_| {
							TransactionError::IllegalState("Failed to lock NEOCONFIG".to_string())
						})?
						.allows_transmission_on_fault
				},
			};

			// If transmission on fault is not allowed, return an error
			if !allows_fault {
				return Err(TransactionError::TransactionConfiguration(format!(
					"The vm exited due to the following exception: {}",
					response.exception.clone().unwrap_or_else(|| "Unknown exception".to_string())
				)));
			}
			// Otherwise, we continue with the transaction despite the fault
		}

		let base = parse_gas_consumed(&response.gas_consumed)?;
		if response.has_state_fault() || self.system_margin_percent == 0 {
			return Ok(base);
		}
		checked_fee(base, crate::sdk::fee::fee_margin(base as u64, self.system_margin_percent))
	}

	async fn get_network_fee(
		client: &RpcClient<P>,
		tx: &mut Transaction<'a, P>,
		mut committee: Option<(usize, VerificationScript)>,
	) -> Result<i64, TransactionError> {
		tx.witnesses.reserve(tx.signers.len());
		for (index, signer) in tx.signers.iter().enumerate() {
			let witness = match committee.take_if(|(slot, _)| *slot == index) {
				Some((_, script)) => Witness::from_scripts(vec![], script.into_script()),
				None => fee_estimate_witness(signer)?.into_witness(),
			};
			tx.witnesses.push(witness);
		}

		let tx_bytes = tx.try_to_array().map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to serialize transaction for network fee calculation: {}",
				err
			))
		})?;
		tx.witnesses.clear();
		if tx_bytes.len() > NeoConstants::MAX_TRANSACTION_SIZE as usize {
			return Err(TransactionError::TxTooLarge);
		}
		let fee = client.calculate_network_fee_bytes(&tx_bytes).await?;
		Ok(fee.network_fee)
	}

	// Simulation and fee callbacks use exactly the same GAS result checks.
	pub(crate) async fn fee_payer_balance(
		client: &RpcClient<P>,
		account: &ScriptHash,
	) -> Result<num_bigint::BigInt, TransactionError> {
		let result = client
			.invoke_function(
				&GAS_TOKEN_HASH,
				Self::BALANCE_OF_FUNCTION.to_string(),
				vec![ContractParameter::h160(account)],
				None,
			)
			.await
			.map_err(TransactionError::ProviderError)?;
		if result.has_state_fault() {
			return Err(TransactionError::IllegalState(format!(
				"GAS balanceOf failed ({:?}): {}",
				result.state,
				result.exception.as_deref().unwrap_or("no VM exception supplied")
			)));
		}
		let [balance] = result.stack.as_slice() else {
			return Err(TransactionError::IllegalState(format!(
				"GAS balanceOf expected one integer, received {} results",
				result.stack.len()
			)));
		};
		crate::neo_contract::decode_token_integer(balance, "GAS balanceOf")
			.map_err(|err| TransactionError::IllegalState(err.to_string()))
	}
}

/// A public key of the standard 33-byte compressed form. It only lends a
/// verification script of the right encoded shape to a fee quote; it is never a
/// trust root and signs nothing.
const ESTIMATED_PUBLIC_KEY: &str =
	"02ec143f00b88524caf36a0121c2de09eef0519ddbe1c710a00f0e2663201ee4c0";
static SIZING_PUBLIC_KEY: Lazy<Secp256r1PublicKey> = Lazy::new(|| {
	Secp256r1PublicKey::from_encoded(ESTIMATED_PUBLIC_KEY)
		.expect("ESTIMATED_PUBLIC_KEY is a valid encoded public key")
});

fn checked_fee(base_fee: i64, additional: u64) -> Result<i64, TransactionError> {
	if base_fee < 0 {
		return Err(TransactionError::IllegalState("Node returned a negative fee".into()));
	}
	base_fee
		.checked_add_unsigned(additional)
		.ok_or_else(|| TransactionError::IllegalState("Fee calculation overflowed i64".into()))
}

/// Returns the transaction expiry index for a block count and validity window.
///
/// The current height is one less than the count. Limit the requested window
/// to the network maximum before calling this function. Empty chains, a zero
/// window and indices above u32::MAX are rejected.
pub fn checked_valid_until_block(
	block_count: u32,
	increment: u32,
) -> Result<u32, TransactionError> {
	let height = block_count.checked_sub(1).ok_or_else(|| {
		TransactionError::IllegalState(
			"Cannot calculate transaction expiry on an empty chain".into(),
		)
	})?;
	if increment == 0 {
		return Err(TransactionError::IllegalState(
			"Transaction validity increment must be at least 1".into(),
		));
	}
	height.checked_add(increment).ok_or_else(|| {
		TransactionError::IllegalState("valid_until_block calculation overflowed u32".into())
	})
}

/// The witness an unsigned transaction carries for one signer when the node
/// prices it with `calculatenetworkfee`.
#[derive(Debug, Clone)]
pub(crate) enum PricedWitness {
	/// The signer's own verification script. The quoted fee is the one the signed
	/// transaction pays.
	Actual(Witness),
	/// A standard single-signature script, or a multi-sig script of the account's
	/// own participant count and threshold, built for a signer whose real
	/// verification script is not held locally. The fee is exact for an account
	/// verified by such a script, and differs for a signer verified by any other
	/// script.
	StandardSize(Witness),
}

impl PricedWitness {
	/// Whether the witness is the signer's own verification script.
	pub(crate) fn is_actual(&self) -> bool {
		matches!(self, PricedWitness::Actual(_))
	}

	/// The witness to attach to the unsigned transaction.
	pub(crate) fn into_witness(self) -> Witness {
		match self {
			PricedWitness::Actual(witness) | PricedWitness::StandardSize(witness) => witness,
		}
	}
}

/// The standard single-signature witness for a signer with no local key
/// material: an empty invocation script and the verification script of
/// [`SIZING_PUBLIC_KEY`].
fn standard_signature_witness() -> Witness {
	Witness::from_scripts(
		vec![],
		VerificationScript::from_public_key(&SIZING_PUBLIC_KEY).script().to_vec(),
	)
}

/// The multi-sig verification script of `account`, built from
/// participant-count many keys of the standard encoded shape. The network fee
/// depends on the participant count and the threshold, which are the account's
/// own, not on which keys take part.
fn standard_size_multi_sig_verification_script(
	account: &Account,
) -> Result<VerificationScript, TransactionError> {
	let nr_of_participants = account.get_nr_of_participants().map_err(|err| {
		TransactionError::IllegalState(format!("Failed to get number of participants: {err}"))
	})?;

	// A multi-sig verification script spends 35 bytes per key and no witness
	// script may exceed MAX_WITNESS_SCRIPT_SIZE. A larger participant count
	// cannot describe an account the chain accepts, so it must not drive an
	// allocation.
	const BYTES_PER_KEY: usize = 35;
	// Two PUSHINT8 instructions at the maximum count and the syscall.
	const SCRIPT_OVERHEAD: usize = 9;
	let max_participants =
		(NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize - SCRIPT_OVERHEAD) / BYTES_PER_KEY;
	if nr_of_participants as usize > max_participants {
		return Err(TransactionError::IllegalState(format!(
			"Account has {} multi-sig participants; a verification script holds at most {}",
			nr_of_participants, max_participants
		)));
	}
	let threshold_value = account.get_signing_threshold().map_err(|err| {
		TransactionError::IllegalState(format!("Failed to get signing threshold: {err}"))
	})?;
	if threshold_value == 0 || threshold_value > nr_of_participants {
		return Err(TransactionError::IllegalState(format!(
			"Invalid signing threshold {threshold_value} for {nr_of_participants} participants"
		)));
	}
	let signing_threshold = u8::try_from(threshold_value).map_err(|_| {
		TransactionError::IllegalState("Signing threshold value out of range for u8".to_string())
	})?;

	let mut pub_keys: Vec<Secp256r1PublicKey> =
		std::iter::repeat_with(|| SIZING_PUBLIC_KEY.clone())
			.take(nr_of_participants as usize)
			.collect();
	Ok(VerificationScript::from_multi_sig(&mut pub_keys[..], signing_threshold))
}

/// The witness an unsigned transaction carries for `signer` when the node
/// prices it with `calculatenetworkfee`.
///
/// The network fee includes the verification cost of every witness, so the priced
/// transaction carries one witness per signer. A contract signer contributes the
/// invocation script derived from its parameters. An account contributes its
/// own verification script, or the script of its key. When neither is held, the
/// witness is a [`PricedWitness::StandardSize`]: the multi-sig script of the
/// account's participant count and threshold, or a standard single-signature
/// script for an account or transaction signer without that information.
pub(crate) fn fee_estimate_witness(signer: &Signer) -> Result<PricedWitness, TransactionError> {
	match signer {
		Signer::ContractSigner(contract_signer) => {
			let witness = super::witness::contract_witness(contract_signer.verify_params())
				.map_err(|err| {
					TransactionError::IllegalState(format!(
						"Failed to create contract witness: {err}"
					))
				})?;
			Ok(PricedWitness::Actual(witness))
		},
		Signer::AccountSigner(account_signer) => {
			let account = account_signer.account();
			if let Some(script) = account.verification_script() {
				return Ok(PricedWitness::Actual(Witness::from_scripts(
					vec![],
					script.script().to_vec(),
				)));
			}
			if let Some(key_pair) = account.key_pair() {
				return Ok(PricedWitness::Actual(Witness::from_scripts(
					vec![],
					VerificationScript::from_public_key(&key_pair.public_key_ref())
						.script()
						.to_vec(),
				)));
			}
			let script =
				if account.signing_threshold.is_some() || account.nr_of_participants.is_some() {
					standard_size_multi_sig_verification_script(account).map_err(|err| {
						TransactionError::IllegalState(format!(
							"Failed to create multi-sig verification script: {err}"
						))
					})?
				} else {
					return Ok(PricedWitness::StandardSize(standard_signature_witness()));
				};
			Ok(PricedWitness::StandardSize(Witness::from_scripts(vec![], script.script().to_vec())))
		},
		// A transaction signer carries no account to derive a verification
		// script from, so it is priced as a standard single-signature account.
		Signer::TransactionSigner(_) => {
			Ok(PricedWitness::StandardSize(standard_signature_witness()))
		},
	}
}

impl<'a, P: JsonRpcProvider + 'static> TransactionBuilder<'a, P> {
	fn signing_key(account: &Account) -> Result<&crate::neo_crypto::KeyPair, BuilderError> {
		account.key_pair().as_ref().ok_or_else(|| {
			BuilderError::InvalidConfiguration(format!(
				"Cannot create transaction signature because account {} does not hold a private key.",
				account.get_address()
			))
		})
	}

	fn is_account_signer(signer: &Signer) -> bool {
		signer.get_type() == SignerType::AccountSigner
	}

	// The account hash commits to the original script. Rebuilding it from
	// sorted keys can change the identity of an imported account.
	fn create_multi_sig_witness_for_account(
		account: &Account,
		collected: &[(Secp256r1PublicKey, Secp256r1Signature)],
		message: &[u8],
	) -> Result<Witness, BuilderError> {
		let script = account.verification_script().as_ref().ok_or_else(|| {
			BuilderError::SignerConfiguration("Multi-sig account has no verification script".into())
		})?;
		super::witness::checked_multi_sig_witness(
			script,
			account.get_script_hash(),
			Some(account),
			collected,
			message,
		)
	}

	/// Signs the transaction with the provided signers.
	///
	/// This method creates an unsigned transaction, signs it with the appropriate signers,
	/// and returns the signed transaction. For account signers, it uses the account's private key
	/// to create a signature. For contract signers, it creates a contract witness.
	///
	/// # Returns
	///
	/// A `Result` containing the signed `Transaction` if successful,
	/// or a `BuilderError` if an error occurs during signing.
	///
	/// # Errors
	///
	/// Returns an error if:
	/// - The transaction cannot be built (see `get_unsigned_tx`)
	/// - A multi-signature account lacks enough valid signatures for this transaction
	/// - A signing account is locked, lacks its private key or has a mismatched key
	/// - Witness creation fails
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_builder::{TransactionBuilder, ScriptBuilder, ScriptBuilderExt, AccountSigner};
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	/// use neo3::neo_protocol::{Account, AccountTrait};
	/// use neo3::neo_types::{ContractParameter, ContractParameterExt};
	/// use std::str::FromStr;
	/// use neo3::neo_clients::APITrait;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	///     let client = RpcClient::new(provider);
	///     
	///     // Create an account for signing
	///     let account = Account::from_wif("YOUR_WIF_HERE")?;
	///     
	///     // Create a proper contract invocation script
	///     let contract_hash = neo3::neo_types::ScriptHash::from_str("0xd2a4cff31913016155e38e474a2c06d08be276cf")?; // GAS
	///     let from_address = account.get_script_hash();
	///     let to_address = neo3::neo_types::ScriptHash::from_str("0x0000000000000000000000000000000000000000")?;
	///     let amount = 1_000_000i64;
	///     let mut script_builder = ScriptBuilder::new();
	///     script_builder.contract_call(
	///         &contract_hash,
	///         "transfer",
	///         &[
	///             ContractParameter::h160(&from_address),
	///             ContractParameter::h160(&to_address),
	///             ContractParameter::integer(amount.into()),
	///             ContractParameter::any()
	///         ],
	///         None
	///     )?;
	///     let script = script_builder.to_bytes();
	///     
	///     // Create and configure the transaction
	///     let tx_builder = TransactionBuilder::with_client(&client);
	///     let tx_builder = tx_builder.extend_script(script);
	///     let account_signer = AccountSigner::called_by_entry(&account)?;
	///     let tx_builder = tx_builder.set_signers(vec![account_signer.into()])?;
	///     // The builder computes the validity window from the node's block count and limit.
	///
	///     // Sign the transaction
	///     let mut signed_tx = tx_builder.sign().await?;
	///     
	///     // Send the transaction to the network
	///     let tx_response = signed_tx.send_tx().await?;
	///     println!("Transaction sent: {:?}", tx_response);
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn sign(self) -> Result<Transaction<'a, P>, BuilderError> {
		self.prepare_signing()?.sign(false).await
	}

	/// Sign a single NEP-11 or NEP-17 transfer only if the fee simulation
	/// halts cleanly with exactly one Boolean true. This reuses the fee
	/// quote's invocation and takes precedence over generic fault settings.
	/// Use [Self::sign] for scripts that consume the return value or batch calls.
	pub async fn sign_transfer(self) -> Result<Transaction<'a, P>, BuilderError> {
		self.prepare_signing()?.sign(true).await
	}

	/// Check whether local signing can proceed without making RPC requests.
	///
	/// Includes [Self::validate], local account availability, script identity
	/// and multi-signature participant counts. Collected signatures are verified
	/// against the final transaction only after fees and expiry are known.
	/// Use [Self::validate] for read-only estimation and unsigned transactions.
	pub fn validate_for_signing(&self) -> Result<(), BuilderError> {
		self.signing_client().map(|_| ())
	}

	fn signing_client(&self) -> Result<&'a RpcClient<P>, BuilderError> {
		let client = self.validated_client()?;
		for signer in &self.signers {
			let account = match signer {
				Signer::ContractSigner(_) => continue,
				Signer::TransactionSigner(_) => return Err(BuilderError::SignerConfiguration(
					"A transaction signer has no local account. Attach an account or collect witnesses offline.".into(),
				)),
				Signer::AccountSigner(signer) => signer.account(),
			};
			if account.is_locked {
				return Err(BuilderError::SignerConfiguration("Signing account is locked".into()));
			}
			let hash = account.get_script_hash();
			if account.is_multi_sig() {
				let script = account.verification_script().as_ref().ok_or_else(|| {
					BuilderError::SignerConfiguration(
						"Multi-sig account has no verification script".into(),
					)
				})?;
				let (threshold, keys) =
					super::witness::checked_multi_sig_parameters(script, hash, Some(account))?;
				let submitted =
					self.multi_sig_signatures.get(&hash).map(Vec::as_slice).unwrap_or_default();
				// Count distinct members of the script. Multiple submissions by
				// the same participant can only cover one slot.
				let present = keys
					.iter()
					.filter(|key| submitted.iter().any(|(k, _)| k == *key))
					.take(threshold)
					.count();
				if present < threshold {
					return Err(BuilderError::SignerConfiguration(format!(
						"Multi-sig witness requires {threshold} signatures but only {present} distinct participants submitted signatures."
					)));
				}
			} else {
				if KeyPairExt::get_script_hash(Self::signing_key(account)?) != hash {
					return Err(BuilderError::SignerConfiguration(
						"Signing key does not match the account".into(),
					));
				}
				if account
					.verification_script()
					.as_ref()
					.is_some_and(|script| script.hash() != hash)
				{
					return Err(BuilderError::SignerConfiguration(
						"Verification script does not match the signing account".into(),
					));
				}
			}
		}
		Ok(client)
	}

	pub(crate) fn prepare_signing(self) -> Result<SigningPlan<'a, P>, BuilderError> {
		let client = self.signing_client()?;
		Ok(SigningPlan { builder: self, client })
	}

	/// Sets the signers for the transaction.
	///
	/// Signers are entities that authorize the transaction. They can be accounts, contracts,
	/// or other entities that can provide a signature or verification method.
	///
	/// # Arguments
	///
	/// * `signers` - A vector of `Signer` objects representing the transaction signers.
	///
	/// # Returns
	///
	/// A `Result` containing the `TransactionBuilder` for method chaining,
	/// or a `TransactionError` if there are duplicate signers or if adding the signers would
	/// exceed the maximum allowed number of attributes.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::{TransactionBuilder, Signer, AccountSigner};
	/// use neo3::neo_protocol::{Account, AccountTrait};
	///
	/// # async fn wrapper() -> Result<(), Box<dyn std::error::Error>> {
	/// let account = Account::create()?;
	/// let account_signer = AccountSigner::called_by_entry(&account)?;
	/// let signer: Signer = account_signer.into();
	///
	/// # use neo3::neo_clients::HttpProvider;
	/// let tx_builder: TransactionBuilder<'_, HttpProvider> = TransactionBuilder::default();
	/// let tx_builder = tx_builder.set_signers(vec![signer])?;
	/// # Ok(())
	/// # }
	/// ```
	pub fn set_signers(mut self, signers: Vec<Signer>) -> Result<Self, TransactionError> {
		Signer::validate_list(&signers).map_err(|err| match err {
			TransactionError::DuplicateSigner => TransactionError::TransactionConfiguration(
				"Cannot add multiple signers concerning the same account.".into(),
			),
			other => other,
		})?;

		self.check_and_throw_if_max_attributes_exceeded(signers.len(), self.attributes.len())?;

		self.signers = signers;
		Ok(self)
	}

	/// Adds transaction attributes to the transaction.
	///
	/// Transaction attributes provide additional metadata or functionality to the transaction.
	/// This method checks for duplicate attribute types and ensures the total number of attributes
	/// does not exceed the maximum allowed.
	///
	/// # Arguments
	///
	/// * `attributes` - A vector of `TransactionAttribute` objects to add to the transaction.
	///
	/// # Returns
	///
	/// A `Result` containing the `TransactionBuilder` for method chaining,
	/// or a `TransactionError` if adding the attributes would exceed the maximum allowed number
	/// of attributes or if an attribute of the same type already exists.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::{TransactionBuilder, TransactionAttribute};
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	///
	/// # async fn wrapper() -> Result<(), Box<dyn std::error::Error>> {
	/// let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	/// let client = RpcClient::new(provider);
	/// let tx_builder = TransactionBuilder::with_client(&client);
	///
	/// // Add a high-priority attribute
	/// let high_priority_attr = TransactionAttribute::HighPriority;
	///
	/// // Add a not-valid-before attribute
	/// let not_valid_before_attr = TransactionAttribute::not_valid_before(1000);
	///
	/// let tx_builder = tx_builder.add_attributes(vec![high_priority_attr, not_valid_before_attr])?;
	/// # Ok(())
	/// # }
	/// ```
	pub fn add_attributes(
		mut self,
		attributes: Vec<TransactionAttribute>,
	) -> Result<Self, TransactionError> {
		self.check_and_throw_if_max_attributes_exceeded(
			self.signers.len(),
			self.attributes.len() + attributes.len(),
		)?;
		for attr in attributes {
			match attr {
				TransactionAttribute::HighPriority => {
					self.add_unique_attribute(
						attr,
						"A transaction can only have one HighPriority attribute.",
					)?;
				},
				TransactionAttribute::NotValidBefore(_) => {
					self.add_unique_attribute(
						attr,
						"A transaction can only have one NotValidBefore attribute.",
					)?;
				},
				TransactionAttribute::OracleResponse(_) => {
					self.add_unique_attribute(
						attr,
						"A transaction can only have one OracleResponse attribute.",
					)?;
				},
				TransactionAttribute::NotaryAssisted(_) => {
					self.add_unique_attribute(
						attr,
						"A transaction can only have one NotaryAssisted attribute.",
					)?;
				},
				TransactionAttribute::Conflicts(_) => {
					self.add_conflicts_attribute(attr)?;
				},
			}
		}
		Ok(self)
	}

	fn add_unique_attribute(
		&mut self,
		attr: TransactionAttribute,
		message: &str,
	) -> Result<(), TransactionError> {
		if self.has_attribute_of_type(&attr) {
			return Err(TransactionError::TransactionConfiguration(message.to_string()));
		}
		self.attributes.push(attr);
		Ok(())
	}

	fn add_conflicts_attribute(
		&mut self,
		attr: TransactionAttribute,
	) -> Result<(), TransactionError> {
		if self.has_attribute(&attr) {
			let hash = attr.get_hash().ok_or_else(|| {
				TransactionError::IllegalState(
					"Expected Conflicts attribute to have a hash".to_string(),
				)
			})?;

			return Err(TransactionError::TransactionConfiguration(format!(
				"There already exists a conflicts attribute for the hash {} in this transaction.",
				hash
			)));
		}
		// Add the attribute to the attributes vector
		self.attributes.push(attr);
		Ok(())
	}

	fn has_attribute_of_type(&self, attr_type: &TransactionAttribute) -> bool {
		self.attributes.iter().any(|attr| attr.type_id() == attr_type.type_id())
	}

	fn has_attribute(&self, attr: &TransactionAttribute) -> bool {
		self.attributes.iter().any(|a| a == attr)
	}

	fn check_and_throw_if_max_attributes_exceeded(
		&self,
		total_signers: usize,
		total_attributes: usize,
	) -> Result<(), TransactionError> {
		let max_attributes = NeoConstants::MAX_TRANSACTION_ATTRIBUTES.try_into().map_err(|e| {
			TransactionError::IllegalState(format!(
				"Failed to convert MAX_TRANSACTION_ATTRIBUTES to usize: {}",
				e
			))
		})?;

		if total_signers + total_attributes > max_attributes {
			return Err(TransactionError::TransactionConfiguration(format!(
				"A transaction cannot have more than {} attributes (including signers).",
				NeoConstants::MAX_TRANSACTION_ATTRIBUTES
			)));
		}
		Ok(())
	}

	/// Run a callback if the sender has insufficient GAS to pay the final fees.
	///
	/// [Self::get_unsigned_tx], [Self::sign] and [Self::sign_transfer] query
	/// the sender's balance when building the transaction. The callback receives
	/// the total fee and available balance in integer GAS base units. A failed
	/// or malformed balance query returns an error without calling the callback.
	/// Use [Self::throw_if_sender_cannot_cover_fees] to stop on insufficient funds.
	///
	/// # Examples
	///
	/// ```rust,no_run
	/// use neo3::neo_builder::TransactionBuilder;
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	///     let client = RpcClient::new(provider);
	///     
	///     let tx_builder = TransactionBuilder::with_client(&client);
	///     
	///     // Add a callback for insufficient funds
	///     let tx_builder = tx_builder.do_if_sender_cannot_cover_fees(|required_fee, balance| {
	///         println!("Need {required_fee} GAS base units, have {balance}");
	///     })?;
	///     
	///     Ok(())
	/// }
	/// ```
	pub fn do_if_sender_cannot_cover_fees<F>(
		mut self,
		consumer: F,
	) -> Result<Self, TransactionError>
	where
		F: FnMut(i64, i64) + Send + Sync + 'static,
	{
		if self.fee_error.is_some() {
			return Err(TransactionError::IllegalState(
                "Cannot handle a consumer for this case, since an exception will be thrown if the sender cannot cover the fees.".to_string(),
            ));
		}
		let consumer = std::sync::Mutex::new(consumer);
		self.fee_consumer = Some(Arc::new(move |fee, balance| {
			let mut consumer = consumer.lock().unwrap_or_else(|e| e.into_inner());
			consumer(fee, balance);
		}));
		Ok(self)
	}

	/// Stop building with the supplied error when the sender's GAS balance
	/// is lower than the total system and network fees. A failed or malformed
	/// balance query returns its own error. This setting cannot be combined
	/// with [Self::do_if_sender_cannot_cover_fees].
	pub fn throw_if_sender_cannot_cover_fees(
		mut self,
		error: TransactionError,
	) -> Result<Self, TransactionError> {
		if self.fee_consumer.is_some() {
			return Err(TransactionError::IllegalState(
                "Cannot handle a supplier for this case, since a consumer will be executed if the sender cannot cover the fees.".to_string(),
            ));
		}
		self.fee_error = Some(error);
		Ok(self)
	}
}

#[cfg(test)]
mod multisig_tests {
	use super::*;
	use crate::neo_crypto::{KeyPair, KeyPairExt};

	#[tokio::test]
	async fn signing_rejects_locked_or_mismatched_accounts_before_fee_queries() {
		use crate::{builder::AccountSigner, neo_clients::MockProvider};
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut account = Account::create().unwrap();
		for locked in [true, false] {
			account.is_locked = locked;
			if !locked {
				account.key_pair = Some(KeyPair::generate().unwrap());
			}
			let tx = TransactionBuilder::with_client(&client)
				.extend_script(vec![0x40])
				.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
				.unwrap();
			let err = tx.sign().await.unwrap_err();
			assert!(err.to_string().contains(if locked { "locked" } else { "key" }), "{err}");
			assert!(provider.take_requests().is_empty());
		}
	}

	#[test]
	fn builder_rejects_oracle_failure_with_a_result_before_fee_queries() {
		use crate::{
			builder::{AccountSigner, OracleResponse, OracleResponseCode},
			neo_clients::MockProvider,
		};
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let tx = TransactionBuilder::with_client(&client)
			.extend_script(vec![0x40])
			.set_signers(vec![AccountSigner::none_hash160(H160::zero()).unwrap().into()])
			.unwrap()
			.add_attributes(vec![TransactionAttribute::OracleResponse(OracleResponse::new(
				7,
				OracleResponseCode::Timeout,
				vec![1],
			))])
			.unwrap();
		assert!(tx.validate().is_err());
	}

	#[test]
	fn checked_fees_cannot_wrap_or_hide_negative_node_values() {
		assert_eq!(checked_fee(1, i64::MAX as u64 - 1).unwrap(), i64::MAX);
		assert!(checked_fee(2, u64::MAX).is_err());
		assert!(checked_fee(i64::MAX, 1).is_err());
		assert!(checked_fee(-1, 10).is_err());
	}

	#[test]
	fn excessive_additional_fees_are_rejected_before_any_rpc() {
		use crate::neo_builder::AccountSigner;
		use crate::neo_clients::MockProvider;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let account = Account::create().unwrap();
		let builder = TransactionBuilder::with_client(&client)
			.set_signers(vec![AccountSigner::called_by_entry(&account).unwrap().into()])
			.unwrap()
			.set_script(Some(vec![1]));
		assert!(builder.is_ready());
		assert!(!builder.clone().set_additional_system_fee(u64::MAX).is_ready());
		assert!(!builder.clone().set_additional_network_fee(u64::MAX).is_ready());
		assert!(
			!builder
				.set_additional_system_fee(i64::MAX as u64)
				.set_additional_network_fee(1)
				.is_ready()
		);
		assert!(provider.take_requests().is_empty());
	}

	#[test]
	fn multisig_witness_preserves_imported_key_order_and_rejects_inconsistent_metadata() {
		use crate::neo_clients::HttpProvider;
		type Builder = TransactionBuilder<'static, HttpProvider>;
		let first = KeyPair::generate().unwrap();
		let second = KeyPair::generate().unwrap();
		let message = [7; 36];
		let sig_a = KeyPairExt::sign(&first, &message).unwrap();
		let sig_b = KeyPairExt::sign(&second, &message).unwrap();
		let collected = [(first.public_key_ref(), sig_a), (second.public_key_ref(), sig_b)];
		let mut keys = [first.public_key_ref(), second.public_key_ref()];
		let mut raw = VerificationScript::from_multi_sig(&mut keys, 2).script().clone();
		// Import the same two participants in the opposite script order.
		let (left, right) = raw[1..71].split_at_mut(35);
		left.swap_with_slice(right);
		let script = VerificationScript::from(raw.clone());
		let mut account = Account::from_verification_script(&script).unwrap();
		let witness =
			Builder::create_multi_sig_witness_for_account(&account, &collected, &message).unwrap();
		assert_eq!(witness.verification_script(), raw);
		let signatures =
			crate::builder::InvocationScript::new_with_script(witness.invocation_script().to_vec())
				.get_signatures();
		assert_eq!(signatures.len(), 2);
		for (key, sig) in keys.iter().rev().zip(signatures) {
			key.verify(&message, &sig).unwrap();
		}

		let stale = Builder::create_multi_sig_witness_for_account(&account, &collected, &[8; 36]);
		assert!(matches!(stale, Err(BuilderError::SignerConfiguration(_))));
		let swapped = [
			(collected[0].0.clone(), collected[1].1.clone()),
			(collected[1].0.clone(), collected[0].1.clone()),
		];
		assert!(
			Builder::create_multi_sig_witness_for_account(&account, &swapped, &message).is_err()
		);
		account.signing_threshold = Some(1);
		assert!(
			Builder::create_multi_sig_witness_for_account(&account, &collected, &message).is_err()
		);
		account.signing_threshold = Some(2);
		account.nr_of_participants = Some(3);
		assert!(
			Builder::create_multi_sig_witness_for_account(&account, &collected, &message).is_err()
		);
		account.nr_of_participants = Some(2);
		account.verification_script = Some(VerificationScript::from_multi_sig(&mut keys, 2));
		assert!(
			Builder::create_multi_sig_witness_for_account(&account, &collected, &message).is_err()
		);
	}

	#[test]
	fn repeated_keys_do_not_satisfy_a_multisig_threshold() {
		let key = KeyPair::generate().unwrap();
		let sig = KeyPairExt::sign(&key, &[7; 36]).unwrap();
		let mut keys = vec![key.public_key_ref(), key.public_key_ref()];
		assert!(
			Witness::create_multi_sig_witness(2, vec![(key.public_key_ref(), sig)], keys.clone())
				.is_err()
		);
		assert!(Account::multi_sig_from_public_keys(&mut keys, 2).is_err());
	}

	#[test]
	fn test_create_multi_sig_witness_for_account_success() {
		// Create 3 key pairs
		let key_pair1 = KeyPair::generate().unwrap();
		let key_pair2 = KeyPair::generate().unwrap();
		let key_pair3 = KeyPair::generate().unwrap();

		let mut public_keys = vec![
			key_pair1.public_key_ref(),
			key_pair2.public_key_ref(),
			key_pair3.public_key_ref(),
		];

		// Create a 2-of-3 multisig account
		let threshold = 2u32;
		let account = Account::multi_sig_from_public_keys(&mut public_keys, threshold).unwrap();

		// Sign a test message with 2 key pairs (meeting threshold)
		let message = vec![0u8; 32];
		let sig1 = KeyPairExt::sign(&key_pair1, &message).unwrap();
		let sig2 = KeyPairExt::sign(&key_pair2, &message).unwrap();

		let collected =
			vec![(key_pair1.public_key_ref(), sig1), (key_pair2.public_key_ref(), sig2)];

		// This should succeed
		let result = TransactionBuilder::<crate::neo_clients::HttpProvider>::create_multi_sig_witness_for_account(
				&account,
				&collected,
				&message,
			);
		assert!(result.is_ok(), "Multi-sig witness creation should succeed with enough signatures");

		let witness = result.unwrap();
		// Verify the witness has a verification script
		assert!(!witness.verification_script().is_empty());
	}

	#[test]
	fn test_create_multi_sig_witness_for_account_below_threshold() {
		// Create 3 key pairs
		let key_pair1 = KeyPair::generate().unwrap();
		let key_pair2 = KeyPair::generate().unwrap();
		let key_pair3 = KeyPair::generate().unwrap();

		let mut public_keys = vec![
			key_pair1.public_key_ref(),
			key_pair2.public_key_ref(),
			key_pair3.public_key_ref(),
		];

		// Create a 2-of-3 multisig account
		let threshold = 2u32;
		let account = Account::multi_sig_from_public_keys(&mut public_keys, threshold).unwrap();

		// Sign with only 1 key pair (below threshold)
		let message = vec![0u8; 32];
		let sig1 = KeyPairExt::sign(&key_pair1, &message).unwrap();

		let collected = vec![(key_pair1.public_key_ref(), sig1)];

		// This should fail
		let result = TransactionBuilder::<crate::neo_clients::HttpProvider>::create_multi_sig_witness_for_account(
				&account,
				&collected,
				&message,
			);
		assert!(result.is_err(), "Multi-sig witness creation should fail below threshold");

		let err = result.unwrap_err();
		assert!(matches!(err, BuilderError::SignerConfiguration(_)));
	}

	#[test]
	fn test_create_multi_sig_witness_ignores_non_participant_signatures() {
		// Create 3 participant key pairs
		let key_pair1 = KeyPair::generate().unwrap();
		let key_pair2 = KeyPair::generate().unwrap();
		let key_pair3 = KeyPair::generate().unwrap();

		// Create an outsider key pair (not a participant)
		let outsider_key_pair = KeyPair::generate().unwrap();

		let mut public_keys = vec![
			key_pair1.public_key_ref(),
			key_pair2.public_key_ref(),
			key_pair3.public_key_ref(),
		];

		// Create a 2-of-3 multisig account
		let threshold = 2u32;
		let account = Account::multi_sig_from_public_keys(&mut public_keys, threshold).unwrap();

		// Sign with 1 participant and 1 outsider
		let message = vec![0u8; 32];
		let sig1 = KeyPairExt::sign(&key_pair1, &message).unwrap();
		let outsider_sig = KeyPairExt::sign(&outsider_key_pair, &message).unwrap();

		let collected = vec![
			(key_pair1.public_key_ref(), sig1),
			(outsider_key_pair.public_key_ref(), outsider_sig),
		];

		// This should fail because only 1 valid participant signature (outsider doesn't count)
		let result = TransactionBuilder::<crate::neo_clients::HttpProvider>::create_multi_sig_witness_for_account(
				&account,
				&collected,
				&message,
			);
		assert!(result.is_err(), "Should reject non-participant signatures");
	}

	#[test]
	fn test_add_multi_sig_signature_and_set_multi_sig_signatures() {
		let builder: TransactionBuilder<crate::neo_clients::HttpProvider> =
			TransactionBuilder::new();

		let key_pair = KeyPair::generate().unwrap();
		let message = vec![0u8; 32];
		let signature = KeyPairExt::sign(&key_pair, &message).unwrap();

		let signer_hash = H160::random();

		// Test add_multi_sig_signature
		let builder = builder.add_multi_sig_signature(
			&signer_hash,
			key_pair.public_key_ref(),
			signature.clone(),
		);
		assert_eq!(builder.multi_sig_signatures.get(&signer_hash).unwrap().len(), 1);

		// Add another signature
		let key_pair2 = KeyPair::generate().unwrap();
		let signature2 = KeyPairExt::sign(&key_pair2, &message).unwrap();
		let builder =
			builder.add_multi_sig_signature(&signer_hash, key_pair2.public_key_ref(), signature2);
		assert_eq!(builder.multi_sig_signatures.get(&signer_hash).unwrap().len(), 2);

		// Test set_multi_sig_signatures (should replace)
		let new_signatures = vec![(key_pair.public_key_ref(), signature)];
		let builder = builder.set_multi_sig_signatures(&signer_hash, new_signatures);
		assert_eq!(builder.multi_sig_signatures.get(&signer_hash).unwrap().len(), 1);
	}

	#[test]
	fn test_create_multi_sig_witness_deduplicates_same_participant_signature() {
		let key_pair1 = KeyPair::generate().unwrap();
		let key_pair2 = KeyPair::generate().unwrap();
		let mut public_keys = vec![key_pair1.public_key_ref(), key_pair2.public_key_ref()];
		let account = Account::multi_sig_from_public_keys(&mut public_keys, 2).unwrap();

		let message = vec![0u8; 32];
		let sig1 = KeyPairExt::sign(&key_pair1, &message).unwrap();
		let collected =
			vec![(key_pair1.public_key_ref(), sig1.clone()), (key_pair1.public_key_ref(), sig1)];

		let result = TransactionBuilder::<crate::neo_clients::HttpProvider>::create_multi_sig_witness_for_account(
				&account,
				&collected,
				&message,
			);
		assert!(
			result.is_err(),
			"Duplicate signatures from one participant must not meet threshold"
		);
	}
}
