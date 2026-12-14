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
	sync::Arc,
};

use crate::builder::SignerTrait;
use crate::neo_builder::transaction::{
	Signer, Transaction, TransactionAttribute, TransactionAttributeExt, TransactionError,
	WitnessScope,
};
use crate::neo_protocol::Account;
use crate::neo_types::{Bytes, InvocationResult, ScriptHash};
use crate::{
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_config::NeoConstants,
	neo_crypto::{Secp256r1PublicKey, Secp256r1Signature},
};
use fees::{ESTIMATED_PUBLIC_KEY, checked_fee};
use getset::{CopyGetters, Getters};
use hex_literal::hex;
use once_cell::sync::Lazy;
use primitive_types::H160;

#[derive(Getters, CopyGetters)]
pub struct TransactionBuilder<'a, P: JsonRpcProvider + 'static> {
	pub(crate) client: Option<&'a RpcClient<P>>,
	version: u8,
	nonce: u32,
	valid_until_block: Option<u32>,
	#[getset(get = "pub")]
	pub(crate) signers: Vec<Signer>,
	#[getset(get = "pub")]
	pub(super) additional_network_fee: u64,
	#[getset(get = "pub")]
	pub(super) additional_system_fee: u64,
	pub(super) system_margin_percent: u8,
	#[getset(get = "pub")]
	attributes: Vec<TransactionAttribute>,
	#[getset(get = "pub")]
	pub(super) script: Option<Bytes>,
	fee_consumer: Option<Arc<dyn Fn(i64, i64) + Send + Sync>>,
	fee_error: Option<TransactionError>,
	pub(super) allows_transmission_on_fault: Option<bool>,
	pub(super) multi_sig_signatures: HashMap<H160, Vec<(Secp256r1PublicKey, Secp256r1Signature)>>,
}

// Freeze the locally validated payload while the SDK resolves the expiry.
// Only the validity height may change before pricing and signing.
pub(crate) struct SigningPlan<'a, P: JsonRpcProvider + 'static> {
	pub(super) builder: TransactionBuilder<'a, P>,
	pub(super) client: &'a RpcClient<P>,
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

	pub(super) fn validated_client(&self) -> Result<&'a RpcClient<P>, TransactionError> {
		self.validate()?;
		if !self.signers.iter().any(Self::is_account_signer) {
			return Err(TransactionError::TransactionConfiguration(
				"A transaction requires at least one signing account (i.e. an AccountSigner). None was provided.".into()
			));
		}
		self.client
			.ok_or_else(|| TransactionError::IllegalState("Missing RPC client".into()))
	}

	pub(super) async fn build_validated_tx(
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

mod fees;
mod signing;

pub use fees::checked_valid_until_block;
pub(crate) use fees::{PricedWitness, fee_estimate_witness};

#[cfg(test)]
#[path = "tests.rs"]
mod multisig_tests;
