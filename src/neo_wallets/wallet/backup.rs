use crate::neo_wallets::{Wallet, WalletError};
use std::path::PathBuf;

/// Provides functionality for backing up and recovering Neo wallets.
pub struct WalletBackup;

impl WalletBackup {
	/// Backs up a wallet to the specified file path.
	///
	/// This method serializes the wallet to JSON format and saves it to the specified file.
	/// It's recommended to store backups in a secure location.
	///
	/// # Arguments
	///
	/// * `wallet` - The wallet to back up
	/// * `path` - The file path where the backup will be saved
	///
	/// # Returns
	///
	/// A `Result` indicating success or failure
	///
	/// # Example
	///
	/// ```no_run
	/// use std::path::PathBuf;
	/// use neo3::prelude::*;
	///
	/// let mut wallet = wallets::Wallet::try_new().unwrap();
	/// wallet.encrypt_accounts(&std::env::var("NEO_WALLET_PASSWORD").unwrap()).unwrap();
	/// let backup_path = PathBuf::from("wallet_backup.json");
	/// wallets::WalletBackup::backup(&wallet, backup_path).unwrap();
	/// ```
	pub fn backup(wallet: &Wallet, path: PathBuf) -> Result<(), WalletError> {
		wallet.write_nep6(&path, true)
	}

	/// Recovers a wallet from a backup file.
	///
	/// This method reads a wallet backup file in JSON format and deserializes it into a Wallet.
	///
	/// # Arguments
	///
	/// * `path` - The file path of the backup
	///
	/// # Returns
	///
	/// A `Result` containing the recovered wallet or an error
	///
	/// # Example
	///
	/// ```no_run
	/// use std::path::PathBuf;
	/// use neo3::prelude::*;
	///
	/// let backup_path = PathBuf::from("wallet_backup.json");
	/// let recovered_wallet = wallets::WalletBackup::recover(backup_path).unwrap();
	/// ```
	pub fn recover(path: PathBuf) -> Result<Wallet, WalletError> {
		Wallet::load_from_file(&path)
	}
}

#[cfg(test)]
mod tests {
	use crate::{
		neo_protocol::{Account, AccountTrait},
		neo_wallets::{Wallet, WalletBackup, WalletTrait},
	};

	#[test]
	fn test_backup_and_recover() {
		// Create a wallet with an account
		let mut wallet = Wallet::try_new().unwrap();
		wallet.set_scrypt_params(crate::ScryptParamsDef { log_n: 10, r: 8, p: 1 });
		let account = Account::create().expect("Should be able to create account in test");
		wallet.add_account(account);

		// Encrypt the accounts to avoid the "Account private key is available but not encrypted" error
		wallet.encrypt_accounts("test_password").unwrap();

		let dir = tempfile::tempdir().unwrap();
		let backup_path = dir.path().join("backup.json");

		// Backup the wallet
		WalletBackup::backup(&wallet, backup_path.clone())
			.expect("Should be able to backup wallet in test");

		// Verify the backup file exists
		assert!(backup_path.exists());

		// Recover the wallet
		let recovered_wallet =
			WalletBackup::recover(backup_path).expect("Should be able to recover wallet in test");

		// Verify the recovered wallet has the same properties
		assert_eq!(wallet.name(), recovered_wallet.name());
		assert_eq!(wallet.version(), recovered_wallet.version());
		assert_eq!(wallet.accounts().len(), recovered_wallet.accounts().len());
		assert!(recovered_wallet.verify_password("test_password"));
	}
}
