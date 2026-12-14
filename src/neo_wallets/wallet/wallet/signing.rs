use std::path::Path;

use super::Wallet;
use crate::{
	neo_builder::{AccountSigner, Signer, Transaction, TransactionBuilder, Witness, WitnessExt},
	neo_clients::{APITrait, JsonRpcProvider, ProviderError, RpcClient},
	neo_crypto::{CryptoError, KeyPair, Secp256r1Signature},
	neo_protocol::{Account, AccountTrait, UnclaimedGas, UnclaimedGasExt},
	neo_types::script_hash::ScriptHashExtension,
	neo_wallets::{WalletError, WalletTrait},
};
use primitive_types::H160;

impl Wallet {
	/// Gets the unclaimed GAS for all accounts in the wallet
	pub async fn get_unclaimed_gas<P>(&self, rpc_client: &P) -> Result<UnclaimedGas, WalletError>
	where
		P: JsonRpcProvider + APITrait + 'static,
		<P as APITrait>::Error: Into<ProviderError>,
	{
		let mut total_unclaimed = UnclaimedGas::default();

		for account in self.get_accounts() {
			let script_hash = account.get_script_hash();
			let unclaimed = rpc_client
				.get_unclaimed_gas(script_hash)
				.await
				.map_err(|e| WalletError::ProviderError(e.into()))?;

			total_unclaimed = total_unclaimed.summed(unclaimed);
		}

		Ok(total_unclaimed)
	}
}
impl Wallet {
	/// Signs a given message using the default account's private key.
	///
	/// This method computes the SHA-256 hash of the input message and then signs it
	/// using the ECDSA Secp256r1 algorithm. It's primarily used for generating signatures
	/// that can prove ownership of an address or for other cryptographic verifications.
	///
	/// # Parameters
	///
	/// - `message`: The message to be signed. This can be any data that implements `AsRef<[u8]>`,
	///   allowing for flexibility in the type of data that can be signed.
	///
	/// # Returns
	///
	/// A `Result` that, on success, contains the `Secp256r1Signature` of the message. On failure,
	/// it returns a `WalletError`, which could indicate issues like a missing key pair.
	///
	/// # Example
	///
	/// ```no_run
	/// # use neo3::prelude::*;
	///  async fn example() -> Result<(), Box<dyn std::error::Error>> {
	/// # let wallet = wallets::Wallet::new();
	/// let message = "Hello, world!";
	/// let signature = wallet.sign_message(message).await?;
	/// println!("Signed message: {:?}", signature);
	/// # Ok(())
	/// # }
	/// ```
	pub async fn sign_message<S: Send + Sync + AsRef<[u8]>>(
		&self,
		message: S,
	) -> Result<Secp256r1Signature, WalletError> {
		let signature = self
			.default_signing_key()?
			.sign(message.as_ref())
			.map_err(|err| WalletError::SigningError(err.to_string()))?;
		Secp256r1Signature::from_bytes(&signature)
			.map_err(|err| WalletError::SigningError(err.to_string()))
	}

	fn check_witness_signer(signer: Option<&Signer>, hash: &H160) -> Result<(), WalletError> {
		let signer = signer.filter(|s| s.get_signer_hash() == hash).ok_or_else(|| {
			WalletError::AccountState(
				"The selected account does not match the requested transaction signer".into(),
			)
		})?;
		match signer {
			Signer::ContractSigner(_) => {
				Err(WalletError::AccountState("A contract signer needs a contract witness".into()))
			},
			Signer::AccountSigner(account) => Self::check_signing_account(account.account()),
			Signer::TransactionSigner(_) => Ok(()),
		}
	}

	/// Create a separate witness for the wallet's default account. The
	/// account must appear among the transaction signers. Witnesses can be
	/// collected in parallel, then appended in signer order. To check the
	/// next position when appending, use [Self::add_transaction_witness].
	pub async fn get_witness<'a, P: JsonRpcProvider + 'static>(
		&self,
		tx: &Transaction<'a, P>,
	) -> Result<Witness, WalletError> {
		let key = self.default_signing_key()?;
		Self::check_witness_signer(
			tx.signers.iter().find(|s| s.get_signer_hash() == &self.default_account),
			&self.default_account,
		)?;
		let data = tx.checked_signing_data(self.expected_network_magic()?).await?;
		Witness::create(data, key).map_err(|err| WalletError::SigningError(err.to_string()))
	}

	/// Append one single-signature witness for the next signer of an
	/// existing transaction. The transaction must have an RPC client to
	/// supply the network magic. Fees, expiry and nonce stay unchanged.
	/// A failed check leaves the transaction and the wallet unchanged.
	pub async fn add_transaction_witness<P: JsonRpcProvider + 'static>(
		&self,
		tx: &mut Transaction<'_, P>,
		hash: &H160,
		password: &str,
	) -> Result<(), WalletError> {
		let next = tx.signers.get(tx.witnesses.len()).ok_or_else(|| {
			WalletError::AccountState("No remaining signer for this witness".into())
		})?;
		Self::check_witness_signer(Some(next), hash)?;
		let account = self.account_for_signing(hash, password)?;
		let key = account.key_pair().as_ref().ok_or(WalletError::NoKeyPair)?;
		let data = tx.checked_signing_data(self.expected_network_magic()?).await?;
		let witness = Witness::create(data, key)?;
		tx.append_signing_witness(witness)?;
		Ok(())
	}

	/// Price the transaction and sign for its first signer only.
	///
	/// The requested address must match the first signer. Further signers
	/// need their own witnesses in order before broadcast. Use
	/// [Self::add_transaction_witness] for subsequent single-signature
	/// accounts. The wallet's decrypted account is never stored in the result.
	pub async fn sign_transaction<'a, P>(
		&self,
		mut tx_builder: TransactionBuilder<'a, P>,
		account_address: &str,
		password: &str,
	) -> Result<Transaction<'a, P>, WalletError>
	where
		P: JsonRpcProvider + 'static,
	{
		let hash = H160::from_address(account_address)
			.map_err(|e| WalletError::AccountState(format!("Invalid address: {e}")))?;
		tx_builder.validate()?;
		Self::check_witness_signer(tx_builder.signers().first(), &hash)?;
		let account = self.account_for_signing(&hash, password)?;
		let key = account.key_pair().as_ref().ok_or(WalletError::NoKeyPair)?;

		// Price the actual verification script, even for a signer originally
		// specified by hash alone. Preserve its scopes and witness rules.
		let signer = tx_builder
			.signers
			.first_mut()
			.ok_or(crate::neo_builder::TransactionError::NoSigners)?;
		let public_account =
			Account::from_public_key(&crate::neo_crypto::KeyPairExt::public_key_ref(key))?;
		if let Signer::AccountSigner(first) = signer {
			first.account = public_account;
		} else {
			let mut first = AccountSigner::from_canonical(signer.to_canonical());
			first.account = public_account;
			*signer = Signer::AccountSigner(first);
		}

		// Learn the network's validity limit before pricing a new transaction.
		let client = tx_builder
			.client
			.ok_or_else(|| WalletError::AccountState("Missing RPC client".into()))?;
		let magic = self.signing_network(client).await?;
		let mut tx = tx_builder.get_unsigned_tx().await?;
		let witness = Witness::create(tx.get_hash_data_for_network(magic)?, key)?;
		tx.append_signing_witness(witness)?;
		Ok(tx)
	}

	/// Creates a new wallet with the specified path and password.
	///
	/// # Arguments
	///
	/// * `path` - The file path where the wallet will be saved
	/// * `password` - The password to encrypt the wallet
	///
	/// # Returns
	///
	/// A `Result` containing the new wallet or a `WalletError`
	pub fn create_wallet(path: &Path, password: &str) -> Result<Self, WalletError> {
		let mut wallet = Wallet::default();

		// Create a new account for the wallet
		let account = Account::create().map_err(WalletError::ProviderError)?;
		wallet.add_account(account);

		// Encrypt the wallet with the provided password
		wallet.encrypt_accounts(password)?;

		// Save the wallet to the specified path
		wallet.save_to_file(path.to_path_buf())?;

		Ok(wallet)
	}

	/// Read NEP-6 accounts and public metadata without verifying a password or
	/// decrypting any keys. Use [`Self::open_wallet`] for password verification.
	pub fn load_from_file(path: &Path) -> Result<Self, WalletError> {
		let data = std::fs::read(path)
			.map_err(|err| WalletError::FileError(format!("Failed to read wallet file: {err}")))?;
		let wallet = serde_json::from_slice(&data).map_err(|err| {
			WalletError::DeserializationError(format!("Failed to parse wallet JSON: {err}"))
		})?;
		Self::from_nep6(wallet)
	}

	/// Opens an existing wallet from the specified path with the given password.
	///
	/// # Arguments
	///
	/// * `path` - The file path of the wallet to open
	/// * `password` - The password to decrypt the wallet
	///
	/// # Returns
	///
	/// A `Result` containing the opened wallet or a `WalletError`
	pub fn open_wallet(path: &Path, password: &str) -> Result<Self, WalletError> {
		let wallet = Self::load_from_file(path)?;

		// Verify the password by checking if we can decrypt any account
		let can_decrypt = wallet.verify_password(password);

		if !can_decrypt {
			return Err(WalletError::CryptoError(CryptoError::InvalidPassphrase(
				"Invalid password".to_string(),
			)));
		}

		Ok(wallet)
	}

	fn check_signing_account(account: &Account) -> Result<(), WalletError> {
		if account.is_locked {
			return Err(WalletError::AccountState("Account is locked".into()));
		}
		if account.is_multi_sig() {
			return Err(WalletError::AccountState(
				"A multisignature account requires multiple signers".into(),
			));
		}
		Ok(())
	}

	fn signing_key<'a>(account: &'a Account, hash: &H160) -> Result<&'a KeyPair, WalletError> {
		let key = account.key_pair().as_ref().ok_or(WalletError::NoKeyPair)?;
		if crate::neo_crypto::KeyPairExt::get_script_hash(key) != *hash {
			return Err(WalletError::AccountState(
				"Signing account does not match the requested address".into(),
			));
		}
		Ok(key)
	}

	fn default_signing_key(&self) -> Result<&KeyPair, WalletError> {
		let account = self.default_account().ok_or(WalletError::NoDefaultAccount)?;
		Self::check_signing_account(account)?;
		Self::signing_key(account, &self.default_account)
	}

	/// Return a signing copy using this wallet's NEP-6 parameters.
	/// The stored account remains unchanged. The requested account must be
	/// unlocked for signing and its address must match the resulting key.
	pub fn account_for_signing(&self, hash: &H160, password: &str) -> Result<Account, WalletError> {
		let mut account = self
			.get_account(hash)
			.cloned()
			.ok_or_else(|| WalletError::AccountState(format!("Account not found: {hash:#x}")))?;
		Self::check_signing_account(&account)?;
		if account.key_pair().is_none() {
			if account.encrypted_private_key().is_none() {
				return Err(WalletError::NoKeyPair);
			}
			account
				.decrypt_private_key_with_params(password, &self.effective_scrypt_params())
				.map_err(|err| {
					WalletError::DecryptionError(format!("Failed to decrypt account: {err}"))
				})?;
		}
		Self::signing_key(&account, hash)?;
		Ok(account)
	}

	/// Returns all accounts in the wallet.
	///
	/// This is equivalent to [`get_accounts`](Self::get_accounts).
	/// Prefer `get_accounts` for consistency.
	#[deprecated(since = "1.0.8", note = "Use `get_accounts` instead")]
	pub fn get_all_accounts(&self) -> Vec<&Account> {
		self.accounts.values().collect()
	}

	/// Creates a new account in the wallet.
	///
	/// This is equivalent to [`create_account`](Self::create_account).
	/// Prefer `create_account` for consistency.
	#[deprecated(since = "1.0.8", note = "Use `create_account` instead")]
	pub fn create_new_account(&mut self) -> Result<&Account, WalletError> {
		let account = Account::create().map_err(WalletError::ProviderError)?;
		self.insert_and_get_account(account)
	}

	/// Imports a private key in WIF format.
	///
	/// This is equivalent to [`import_private_key`](Self::import_private_key).
	/// Prefer `import_private_key` for consistency.
	#[deprecated(since = "1.0.8", note = "Use `import_private_key` instead")]
	pub fn import_from_wif(&mut self, private_key: &str) -> Result<&Account, WalletError> {
		// Create a key pair from the private key
		let key_pair = KeyPair::from_wif(private_key)
			.map_err(|e| WalletError::CryptoError(CryptoError::InvalidFormat(e.to_string())))?;

		// Create an account from the key pair
		let account = Account::from_key_pair(key_pair, None, None)
			.map_err(|e| WalletError::AccountState(format!("Failed to create account: {e}")))?;
		self.insert_and_get_account(account)
	}

	/// Gets the unclaimed GAS for the wallet as a float value.
	///
	/// # Arguments
	///
	/// * `rpc_client` - The RPC client to use for the query
	///
	/// # Returns
	///
	/// A `Result` containing the unclaimed GAS amount as a float or a `WalletError`
	pub async fn get_unclaimed_gas_as_float<P>(
		&self,
		rpc_client: &RpcClient<P>,
	) -> Result<f64, WalletError>
	where
		P: JsonRpcProvider + 'static,
	{
		let mut total_unclaimed = 0.0;

		// Get unclaimed GAS for each account
		for account in self.accounts.values() {
			let script_hash = account.address_or_scripthash.script_hash();

			// Query the RPC client for unclaimed GAS
			let unclaimed = rpc_client
				.get_unclaimed_gas(script_hash)
				.await
				.map_err(WalletError::ProviderError)?;

			// Add to the total
			total_unclaimed += unclaimed.unclaimed.parse::<f64>().unwrap_or(0.0);
		}

		Ok(total_unclaimed)
	}

	/// Resolve the signing network and check it against this wallet's
	/// declared network before using an account outside the wallet.
	/// With a wallet constraint the node must also report the same magic.
	pub async fn signing_network<P: JsonRpcProvider>(
		&self,
		client: &RpcClient<P>,
	) -> Result<u32, WalletError> {
		Ok(client.signing_network(self.expected_network_magic()?).await?)
	}

	/// Read the optional decimal N3 magic stored in NEP-6 `extra.network`.
	/// Wallets without this field follow the connected client.
	pub fn expected_network_magic(&self) -> Result<Option<u32>, WalletError> {
		self.extra
			.as_ref()
			.and_then(|extra| extra.get("network"))
			.map(|value| {
				value.parse().map_err(|_| {
					WalletError::AccountState(
						"Invalid wallet network. Expected a decimal N3 magic in extra.network"
							.into(),
					)
				})
			})
			.transpose()
	}

	/// Require this N3 network magic when signing through the wallet.
	/// The setting is preserved in NEP-6 `extra.network`. A standalone
	/// account exported from the wallet does not carry the setting.
	///
	/// ```
	/// use neo3::neo_wallets::Wallet;
	/// let wallet = Wallet::try_new()?.with_network(42);
	/// assert_eq!(wallet.expected_network_magic()?, Some(42));
	/// # Ok::<(), Box<dyn std::error::Error>>(())
	/// ```
	#[must_use]
	pub fn with_network(mut self, network: u32) -> Self {
		let mut extra = self.extra.unwrap_or_default();
		extra.insert("network".to_string(), network.to_string());
		self.extra = Some(extra);
		self
	}
}
