use std::fmt;

use p256::ecdsa::Signature;
use primitive_types::H256;
use serde::{Deserialize, Serialize};
use signature::hazmat::PrehashSigner;

use crate::{
	neo_builder::{Transaction, TransactionError},
	neo_clients::JsonRpcProvider,
	neo_crypto::HashableForVec,
	neo_types::Address,
	neo_wallets::WalletError,
};

/// Sign messages and transactions with a local or external P-256 signer.
///
/// `LocalWallet` uses an `Account`. The detached signature can be converted
/// to the SDK's raw signature type for witness assembly.
///
/// ```
/// use neo3::{
///     neo_protocol::{Account, AccountTrait},
///     neo_wallets::LocalWallet,
///     neo_crypto::Secp256r1Signature,
/// };
/// use primitive_types::H256;
///
/// let account = Account::create()?;
/// let address = account.get_address();
/// let wallet = LocalWallet::new_with_signer(account, address).with_network(42u32);
/// let signature: Secp256r1Signature = wallet.sign_hash(H256::repeat_byte(7))?.into();
/// assert_eq!(signature.to_bytes().len(), 64);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Serialize, Deserialize)]
pub struct WalletSigner<D: PrehashSigner<Signature>> {
	/// The WalletSigner's private Key
	pub(crate) signer: D,
	/// The wallet's address
	pub(crate) address: Address,
	pub(crate) network: Option<u64>,
}

impl<D: PrehashSigner<Signature>> WalletSigner<D> {
	/// Creates a new `WalletSigner` instance using an external `Signer` and associated Neo address.
	///
	/// # Arguments
	///
	/// * `signer` - An implementation of the `PrehashSigner` trait capable of signing messages.
	/// * `address` - The Neo address associated with the signer's public key.
	///
	/// # Returns
	///
	/// A new `WalletSigner` instance.
	pub fn new_with_signer(signer: D, address: Address) -> Self {
		WalletSigner { signer, address, network: None }
	}
}

impl<D: Sync + Send + PrehashSigner<Signature>> WalletSigner<D> {
	/// Check the transaction, existing standard witnesses and configured
	/// network before asking the signer for a detached P-256 signature.
	/// Multisig participants can sign the same unsigned transaction.
	pub async fn sign_transaction<'a, P: JsonRpcProvider + 'static>(
		&self,
		tx: &Transaction<'a, P>,
	) -> Result<Signature, WalletError> {
		let expected = self.network.map(u32::try_from).transpose().map_err(|_| {
			TransactionError::TransactionConfiguration("N3 network magic must fit in u32".into())
		})?;
		let hash_data = tx.checked_signing_data(expected).await?;
		let digest = hash_data.sha256();
		self.signer.sign_prehash(&digest).map_err(|_| WalletError::SignHashError)
	}

	/// Signs a given hash directly, without performing any additional hashing.
	///
	/// # Arguments
	///
	/// * `hash` - A `H256` hash to be signed.
	///
	/// # Returns
	///
	/// A `Result` containing the `p256::NistP256` of the hash, or a `WalletError` on failure.
	pub fn sign_hash(&self, hash: H256) -> Result<Signature, WalletError> {
		self.signer.sign_prehash(hash.as_ref()).map_err(|_| WalletError::SignHashError)
	}

	/// Signs a given message, using the wallet's private key.
	/// The message will be hashed using the `Sha256` algorithm before being signed.
	///
	/// # Arguments
	///
	/// * `message` - The message to be signed.
	///
	/// # Returns
	///
	/// A `Result` containing the `p256::NistP256` of the message, or a `WalletError` on failure.
	pub async fn sign_message(&self, message: &[u8]) -> Result<Signature, WalletError> {
		let hash = message.sha256();
		self.sign_hash(H256::from_slice(hash.as_slice()))
	}

	/// Returns a reference to the wallet's signer.
	///
	/// # Returns
	///
	/// A reference to the `D`, the signer.
	pub fn signer(&self) -> &D {
		&self.signer
	}

	/// Returns the wallet's associated address.
	pub fn address(&self) -> Address {
		self.address.clone()
	}

	/// Gets the wallet's network ID.
	pub fn network(&self) -> Option<u64> {
		self.network
	}

	/// Require a matching N3 network magic for transaction signing.
	/// Values above u32::MAX are rejected at signing time.
	#[must_use]
	pub fn with_network<T: Into<u64>>(mut self, network: T) -> Self {
		self.network = Some(network.into());
		self
	}
}

// do not log the signer
impl<D: PrehashSigner<Signature>> fmt::Debug for WalletSigner<D> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("WalletSigner")
			.field("address", &self.address)
			.field("network", &self.network)
			.finish()
	}
}
