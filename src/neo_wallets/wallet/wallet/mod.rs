use std::{
	collections::HashMap,
	io::Write,
	path::{Path, PathBuf},
};

use primitive_types::H160;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{
	neo_clients::ProviderError,
	neo_config::NeoConstants,
	neo_crypto::KeyPair,
	neo_protocol::{Account, AccountTrait},
	neo_types::{
		ScryptParamsDef,
		serde_with_utils::{
			deserialize_hash_map_h160_account, deserialize_script_hash,
			serialize_hash_map_h160_account, serialize_script_hash,
		},
	},
	neo_wallets::{NEP6Account, NEP6Contract, Nep6Wallet, WalletError, WalletTrait},
};
use scrypt::Params;

// NEP-6 has account metadata that is not represented by the runtime Account.
// Keep it by script hash, independently of iteration order and key material.
#[derive(Clone)]
struct AccountMetadata {
	extra: Option<HashMap<String, String>>,
	contract: Option<NEP6Contract>,
}

impl std::fmt::Debug for AccountMetadata {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("AccountMetadata")
			.field("extra_fields", &self.extra.as_ref().map(HashMap::len))
			.field("has_contract", &self.contract.is_some())
			.finish()
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wallet {
	/// The name of the wallet.
	pub name: String,
	/// The version of the wallet format.
	pub version: String,
	/// The scrypt parameters used for account encryption.
	pub scrypt_params: ScryptParamsDef,
	/// The accounts contained in this wallet, keyed by script hash.
	#[serde(deserialize_with = "deserialize_hash_map_h160_account")]
	#[serde(serialize_with = "serialize_hash_map_h160_account")]
	pub accounts: HashMap<H160, Account>,
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	pub(crate) default_account: H160,
	#[serde(skip)]
	account_metadata: HashMap<H160, AccountMetadata>,
	/// Additional wallet metadata stored as key-value pairs
	#[serde(skip_serializing_if = "Option::is_none")]
	pub extra: Option<HashMap<String, String>>,
}

impl Default for Wallet {
	fn default() -> Self {
		Self {
			name: Wallet::DEFAULT_WALLET_NAME.to_string(),
			version: Wallet::CURRENT_VERSION.to_string(),
			scrypt_params: ScryptParamsDef::default(),
			accounts: HashMap::new(),
			default_account: H160::default(),
			account_metadata: HashMap::new(),
			extra: None,
		}
	}
}

impl WalletTrait for Wallet {
	type Account = Account;

	fn name(&self) -> &String {
		&self.name
	}

	fn version(&self) -> &String {
		&self.version
	}

	fn scrypt_params(&self) -> &ScryptParamsDef {
		&self.scrypt_params
	}

	fn accounts(&self) -> Vec<Self::Account> {
		self.get_accounts().into_iter().cloned().collect()
	}

	fn default_account(&self) -> Option<&Account> {
		self.accounts.get(&self.default_account)
	}

	fn set_name(&mut self, name: String) {
		self.name = name;
	}

	fn set_version(&mut self, version: String) {
		self.version = version;
	}

	fn set_scrypt_params(&mut self, params: ScryptParamsDef) {
		self.scrypt_params = params;
	}

	fn set_default_account(&mut self, default_account: H160) {
		self.default_account = default_account;
		self.sync_default_account_flags();
	}

	fn add_account(&mut self, mut account: Self::Account) {
		let hash = account.get_script_hash();
		if self.accounts.is_empty() {
			self.default_account = hash;
		}
		// Insertion never changes the default of a nonempty wallet.
		account.is_default = hash == self.default_account;
		self.accounts.insert(hash, account);
	}

	fn remove_account(&mut self, hash: &H160) -> Option<Self::Account> {
		let removed = self.accounts.remove(hash);
		if removed.is_some() {
			self.account_metadata.remove(hash);
			if self.default_account == *hash {
				self.promote_default_account();
			} else {
				self.sync_default_account_flags();
			}
		}
		removed
	}
}

impl Wallet {
	/// The default wallet name.
	pub const DEFAULT_WALLET_NAME: &'static str = "NeoWallet";
	/// The current wallet version.
	pub const CURRENT_VERSION: &'static str = "1.0";

	fn sync_default_account_flags(&mut self) {
		for (hash, account) in self.accounts.iter_mut() {
			account.is_default = *hash == self.default_account;
		}
	}

	fn promote_default_account(&mut self) {
		self.default_account = self
			.accounts
			.keys()
			.copied()
			.min_by_key(|hash| hash.to_fixed_bytes())
			.unwrap_or_default();
		self.sync_default_account_flags();
	}

	pub(super) fn effective_scrypt_params(&self) -> Params {
		Params::new(self.scrypt_params.log_n, self.scrypt_params.r, self.scrypt_params.p)
			.unwrap_or_else(|e| {
				tracing::warn!(
					error = %e,
					log_n = self.scrypt_params.log_n,
					r = self.scrypt_params.r,
					p = self.scrypt_params.p,
					"Invalid scrypt params; falling back to Neo defaults"
				);
				Params::new(
					NeoConstants::SCRYPT_LOG_N,
					NeoConstants::SCRYPT_R,
					NeoConstants::SCRYPT_P,
				)
				.unwrap_or_else(|e| {
					tracing::error!(
						error = %e,
						"Neo default scrypt parameters are invalid; falling back to scrypt recommended params"
					);
					Params::RECOMMENDED
				})
			})
	}

	/// Creates a new wallet instance with a default account.
	///
	/// This convenience constructor panics if account generation fails.
	/// Use [`Wallet::try_new`] when you need the failure surfaced to the caller.
	pub fn new() -> Self {
		Self::try_new_with_account_factory(Account::create).unwrap_or_else(|e| {
			panic!(
				"failed to create default wallet; use Wallet::try_new for fallible handling: {e}"
			)
		})
	}

	/// Creates a new wallet instance with a generated default account.
	pub fn try_new() -> Result<Self, WalletError> {
		Self::try_new_with_account_factory(Account::create)
	}

	fn try_new_with_account_factory<F>(create_account: F) -> Result<Self, WalletError>
	where
		F: FnOnce() -> Result<Account, ProviderError>,
	{
		let mut account = create_account().map_err(WalletError::ProviderError)?;
		account.is_default = true;

		let default_account_hash = account.address_or_scripthash.script_hash();
		let mut accounts = HashMap::new();
		accounts.insert(default_account_hash, account);
		Ok(Self {
			name: Self::DEFAULT_WALLET_NAME.to_string(),
			version: Self::CURRENT_VERSION.to_string(),
			scrypt_params: ScryptParamsDef::default(),
			accounts,
			default_account: default_account_hash,
			account_metadata: HashMap::new(),
			extra: None,
		})
	}

	/// Converts the wallet to a NEP6Wallet format.
	pub fn to_nep6(&self) -> Result<Nep6Wallet, WalletError> {
		let accounts = self
			.get_accounts()
			.into_iter()
			.map(|account| {
				let mut entry = NEP6Account::from_account(account)?;
				let hash = account.get_script_hash();
				if let Some(metadata) = self.account_metadata.get(&hash) {
					entry.extra = metadata.extra.clone();
					// Retain custom parameters and deployment flags only while the
					// account is still using the original verification script.
					if let Some(contract) = &metadata.contract {
						use crate::neo_types::Base64Encode;
						let script =
							account.verification_script.as_ref().map(|s| s.script().to_base64());
						if contract.script == script {
							entry.contract = Some(contract.clone());
						}
					}
				}
				Ok(entry)
			})
			.collect::<Result<Vec<NEP6Account>, WalletError>>()?;

		Ok(Nep6Wallet {
			name: self.name.clone(),
			version: self.version.clone(),
			scrypt: self.scrypt_params.clone(),
			accounts,
			extra: self.extra.clone(),
		})
	}

	/// Creates a wallet from a NEP6Wallet format.
	pub fn from_nep6(nep6: Nep6Wallet) -> Result<Self, WalletError> {
		if nep6.accounts.is_empty() {
			return Err(WalletError::NoAccounts);
		}
		let mut default_index =
			nep6.accounts.iter().enumerate().filter(|(_, entry)| entry.is_default);
		let explicit = default_index.next().map(|(idx, _)| idx);
		if default_index.next().is_some() {
			return Err(WalletError::AccountState(
				"Multiple default accounts in NEP-6 wallet".into(),
			));
		}
		let mut by_hash = HashMap::with_capacity(nep6.accounts.len());
		let mut account_metadata = HashMap::new();
		let mut default_account = H160::zero();
		for (idx, mut entry) in nep6.accounts.into_iter().enumerate() {
			let account = entry.to_account()?;
			let hash = account.get_script_hash();
			if idx == explicit.unwrap_or(0) {
				default_account = hash;
			}
			if by_hash.insert(hash, account).is_some() {
				return Err(WalletError::AccountState(format!(
					"Duplicate account {hash:#x} in NEP-6 wallet"
				)));
			}
			if entry.extra.is_some() || entry.contract.is_some() {
				account_metadata.insert(
					hash,
					AccountMetadata { extra: entry.extra.take(), contract: entry.contract.take() },
				);
			}
		}
		let mut wallet = Self {
			name: nep6.name,
			version: nep6.version,
			scrypt_params: nep6.scrypt,
			accounts: by_hash,
			default_account,
			account_metadata,
			extra: nep6.extra,
		};
		wallet.sync_default_account_flags();
		Ok(wallet)
	}

	/// Creates a wallet from a single account.
	///
	/// # Arguments
	///
	/// * `account` - The account to include in the wallet
	///
	/// # Returns
	///
	/// A `Result` containing the new wallet or a `WalletError`.
	///
	/// # Errors
	///
	/// Returns a [`WalletError`] if the account cannot be added.
	pub fn from_account(account: &Account) -> Result<Wallet, WalletError> {
		let mut wallet: Wallet = Wallet::default();
		wallet.add_account(account.clone());
		Ok(wallet)
	}

	/// Build a wallet in one pass, using the first account as the default.
	///
	/// # Errors
	///
	/// Returns an error for empty input or duplicate script hashes.
	///
	/// # Example
	///
	/// ```
	///
	/// use neo3::prelude::*;
	/// use neo3::neo_protocol::AccountTrait;
	/// let account1 = protocol::Account::create().unwrap();
	/// let account2 = protocol::Account::create().unwrap();
	///
	/// let mut wallet = wallets::Wallet::from_accounts(vec![account1, account2]).unwrap();
	/// ```
	pub fn from_accounts(accounts: Vec<Account>) -> Result<Wallet, WalletError> {
		let default_account = accounts.first().ok_or(WalletError::NoAccounts)?.get_script_hash();
		let mut by_hash = HashMap::with_capacity(accounts.len());
		for mut account in accounts {
			let hash = account.get_script_hash();
			account.is_default = hash == default_account;
			if by_hash.insert(hash, account).is_some() {
				return Err(WalletError::AccountState(format!("Duplicate account {hash:#x}")));
			}
		}
		Ok(Self { default_account, accounts: by_hash, ..Self::default() })
	}

	/// Saves the wallet to a file at the given path in NEP-6 format.
	///
	/// # Arguments
	///
	/// * `path` - The file path where the wallet will be written
	///
	/// # Returns
	///
	/// A `Result` indicating success or containing a `WalletError`.
	///
	/// # Errors
	///
	/// Returns a [`WalletError`] if serialization or file writing fails.
	pub fn save_to_file(&self, path: PathBuf) -> Result<(), WalletError> {
		self.write_nep6(&path, false)
	}

	pub(in crate::neo_wallets::wallet) fn write_nep6(
		&self,
		path: &Path,
		pretty: bool,
	) -> Result<(), WalletError> {
		if self.accounts.is_empty() {
			return Err(WalletError::NoAccounts);
		}
		let nep6 = self.to_nep6()?;
		let save_error = |err: std::io::Error| {
			WalletError::FileError(format!("Failed to save wallet '{}': {err}", path.display()))
		};
		// Keep an existing symlink intact. Stage the new document in the same
		// directory, so a serialization or write failure leaves the old file usable.
		let target = if path.is_symlink() {
			std::fs::canonicalize(path).map_err(save_error)?
		} else {
			path.to_path_buf()
		};
		match std::fs::metadata(&target) {
			Ok(meta) if !meta.is_file() || meta.permissions().readonly() => {
				return Err(WalletError::FileError(format!(
					"Cannot replace wallet '{}'",
					path.display()
				)));
			},
			Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(save_error(err)),
			_ => {},
		}
		let dir = target
			.parent()
			.filter(|path| !path.as_os_str().is_empty())
			.unwrap_or(Path::new("."));
		// NamedTempFile creates an owner-only file on Unix.
		let mut temp = NamedTempFile::new_in(dir).map_err(save_error)?;
		{
			let mut writer = std::io::BufWriter::new(temp.as_file_mut());
			if pretty {
				serde_json::to_writer_pretty(&mut writer, &nep6)
			} else {
				serde_json::to_writer(&mut writer, &nep6)
			}
			.map_err(|err| {
				if err.is_io() {
					WalletError::FileError(format!("Failed to write wallet: {err}"))
				} else {
					WalletError::AccountState(format!("Failed to serialize wallet to JSON: {err}"))
				}
			})?;
			writer.flush().map_err(save_error)?;
		}
		temp.as_file().sync_all().map_err(save_error)?;
		temp.persist(&target).map_err(|err| save_error(err.error))?;
		Ok(())
	}

	/// Gets the account with the given script hash, if present.
	///
	/// # Arguments
	///
	/// * `script_hash` - The script hash of the account to look up
	///
	/// # Returns
	///
	/// An `Option` containing the account if found.
	pub fn get_account(&self, script_hash: &H160) -> Option<&Account> {
		self.accounts.get(script_hash)
	}

	/// Removes the account with the given script hash from the wallet.
	///
	/// # Arguments
	///
	/// * `script_hash` - The script hash of the account to remove
	///
	/// # Returns
	///
	/// `true` if the account was removed, `false` if it was not present.
	pub fn remove_account(&mut self, script_hash: &H160) -> bool {
		WalletTrait::remove_account(self, script_hash).is_some()
	}

	pub(super) fn insert_and_get_account(
		&mut self,
		account: Account,
	) -> Result<&Account, WalletError> {
		let hash = account.get_script_hash();
		self.add_account(account);
		self.get_account(&hash).ok_or_else(|| {
			WalletError::AccountState("Account was added but could not be retrieved".to_string())
		})
	}

	/// Creates a new wallet and saves it to the specified path
	///
	/// This method has been renamed to `create_wallet` for clarity.
	/// Please use `create_wallet` instead.
	///
	/// # Arguments
	///
	/// * `path` - The file path where the wallet will be saved
	/// * `password` - The password to encrypt the wallet
	///
	/// # Returns
	///
	/// A `Result` containing the new wallet or a `WalletError`
	#[deprecated(since = "0.1.0", note = "Please use `create_wallet` instead")]
	pub fn create(path: &Path, password: &str) -> Result<Self, WalletError> {
		Self::create_wallet(path, password)
	}

	/// Opens a wallet from the specified path
	///
	/// This method has been renamed to `open_wallet` for clarity.
	/// Please use `open_wallet` instead.
	///
	/// # Arguments
	///
	/// * `path` - The file path of the wallet to open
	/// * `password` - The password to decrypt the wallet
	///
	/// # Returns
	///
	/// A `Result` containing the opened wallet or a `WalletError`
	#[deprecated(since = "0.1.0", note = "Please use `open_wallet` instead")]
	pub fn open(path: &Path, password: &str) -> Result<Self, WalletError> {
		Self::open_wallet(path, password)
	}

	/// Returns the default account first, followed by the other accounts in script hash order.
	pub fn get_accounts(&self) -> Vec<&Account> {
		let mut accounts: Vec<_> = self.accounts.iter().collect();
		accounts.sort_unstable_by_key(|(hash, _)| (**hash != self.default_account, **hash));
		accounts.into_iter().map(|(_, account)| account).collect()
	}

	/// Creates a new account in the wallet
	pub fn create_account(&mut self) -> Result<&Account, WalletError> {
		let account = Account::create()?;
		self.insert_and_get_account(account)
	}

	/// Imports a private key in WIF format
	pub fn import_private_key(&mut self, wif: &str) -> Result<&Account, WalletError> {
		let key_pair = KeyPair::from_wif(wif)
			.map_err(|e| WalletError::AccountState(format!("Failed to import private key: {e}")))?;

		let account =
			Account::from_key_pair(key_pair, None, None).map_err(WalletError::ProviderError)?;
		self.insert_and_get_account(account)
	}
}

mod crypto;
mod signing;

#[cfg(test)]
mod tests;
