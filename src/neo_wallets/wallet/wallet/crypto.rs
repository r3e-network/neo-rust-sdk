use rayon::prelude::*;

use crate::{
	neo_protocol::{Account, AccountTrait},
	neo_wallets::WalletError,
};

use super::Wallet;

fn finish_encryption(errors: Vec<String>) -> Result<(), WalletError> {
	if errors.is_empty() {
		Ok(())
	} else {
		Err(WalletError::AccountState(format!(
			"Failed to encrypt {} account(s): {}",
			errors.len(),
			errors.join("; ")
		)))
	}
}

impl Wallet {
	/// Encrypts all account private keys in the wallet with the given password.
	///
	/// # Arguments
	///
	/// * `password` - The password to encrypt the account private keys with
	///
	/// # Returns
	///
	/// A `Result` indicating success or containing a `WalletError`.
	///
	/// # Errors
	///
	/// Returns a [`WalletError`] if any account fails to encrypt.
	pub fn encrypt_accounts(&mut self, password: &str) -> Result<(), WalletError> {
		let params = self.effective_scrypt_params();
		let mut errors = Vec::new();

		for account in self.accounts.values_mut() {
			// Only encrypt accounts that have a key pair
			if account.key_pair().is_some()
				&& let Err(e) = account.encrypt_private_key_with_params(password, &params)
			{
				tracing::warn!(
					address = %account.get_address(),
					error = %e,
					"Failed to encrypt private key for account"
				);
				errors.push(format!("{}: {e}", account.get_address()));
			}
		}

		finish_encryption(errors)
	}

	/// Encrypts all accounts in the wallet using parallel processing.
	///
	/// This method provides significant performance improvements when dealing with
	/// wallets containing many accounts by leveraging Rayon's parallel iteration.
	/// The encryption of each account is independent and CPU-intensive (due to
	/// scrypt key derivation), making it ideal for parallelization.
	///
	/// # Arguments
	///
	/// * `password` - The password to use for encrypting all accounts
	///
	/// # Performance Notes
	///
	/// - Uses Rayon's work-stealing thread pool for optimal CPU utilization
	/// - Each account encryption is processed in parallel
	/// - Thread pool size automatically adjusts to available CPU cores
	/// - Performance gains scale with the number of accounts and CPU cores
	///
	/// # Example
	///
	/// ```no_run
	/// # use neo3::prelude::*;
	/// # let mut wallet = wallets::Wallet::new();
	/// // For wallets with many accounts, use parallel encryption
	/// wallet.encrypt_accounts_parallel("strong_password").unwrap();
	/// ```
	pub fn encrypt_accounts_parallel(&mut self, password: &str) -> Result<(), WalletError> {
		let params = self.effective_scrypt_params();

		let errors: Vec<String> = self
			.accounts
			.par_iter_mut()
			.filter_map(|(_, account)| {
				if account.key_pair().is_some()
					&& let Err(e) = account.encrypt_private_key_with_params(password, &params)
				{
					tracing::warn!(
						address = %account.get_address(),
						error = %e,
						"Failed to encrypt private key"
					);
					return Some(format!("{}: {e}", account.get_address()));
				}
				None
			})
			.collect();

		finish_encryption(errors)
	}

	/// Encrypts accounts in parallel with custom thread pool configuration.
	///
	/// This method allows fine-tuning of the parallel encryption process by
	/// configuring the number of threads used. This can be useful in scenarios
	/// where you want to limit CPU usage or optimize for specific hardware.
	///
	/// # Arguments
	///
	/// * `password` - The password to use for encrypting all accounts
	/// * `num_threads` - The number of threads to use for parallel processing
	///
	/// # Example
	///
	/// ```no_run
	/// # use neo3::prelude::*;
	/// # let mut wallet = wallets::Wallet::new();
	/// // Use 4 threads for encryption
	/// wallet.encrypt_accounts_parallel_with_threads("strong_password", 4).unwrap();
	/// ```
	pub fn encrypt_accounts_parallel_with_threads(
		&mut self,
		password: &str,
		num_threads: usize,
	) -> Result<(), WalletError> {
		let pool = match rayon::ThreadPoolBuilder::new().num_threads(num_threads).build() {
			Ok(pool) => pool,
			Err(err) => {
				tracing::warn!(
					threads = num_threads,
					error = %err,
					"Failed to build custom rayon thread pool; falling back to default pool"
				);
				return self.encrypt_accounts_parallel(password);
			},
		};

		pool.install(|| self.encrypt_accounts_parallel(password))
	}

	/// Encrypts accounts in parallel using batch processing.
	///
	/// This method processes accounts in batches, which can be more efficient
	/// for very large wallets by reducing overhead and improving cache locality.
	///
	/// # Arguments
	///
	/// * `password` - The password to use for encrypting all accounts
	/// * `batch_size` - The number of accounts to process in each batch
	///
	/// # Example
	///
	/// ```no_run
	/// # use neo3::prelude::*;
	/// # let mut wallet = wallets::Wallet::new();
	/// // Process accounts in batches of 50
	/// wallet.encrypt_accounts_batch_parallel("strong_password", 50).unwrap();
	/// ```
	pub fn encrypt_accounts_batch_parallel(
		&mut self,
		password: &str,
		batch_size: usize,
	) -> Result<(), WalletError> {
		let params = self.effective_scrypt_params();
		let mut accounts: Vec<&mut Account> = self
			.accounts
			.values_mut()
			.filter(|account| account.key_pair().is_some())
			.collect();
		if accounts.is_empty() {
			return Ok(());
		}

		let batch_size = batch_size.max(1);
		let errors: Vec<String> = accounts
			.par_chunks_mut(batch_size)
			.flat_map_iter(|batch| {
				batch.iter_mut().filter_map(|account| {
					match account.encrypt_private_key_with_params(password, &params) {
						Ok(_) => None,
						Err(e) => {
							let error_msg = format!("{}: {e}", account.get_address());
							tracing::warn!(
								"Failed to encrypt private key for account {}",
								error_msg
							);
							Some(error_msg)
						},
					}
				})
			})
			.collect();

		finish_encryption(errors)
	}

	/// Verifies if the provided password is correct by attempting to decrypt any encrypted account
	///
	/// This function checks if the provided password can successfully decrypt at least one
	/// of the encrypted private keys in the wallet. If at least one account can be decrypted,
	/// the password is considered valid.
	///
	/// Returns true if the password is correct, false otherwise.
	pub fn verify_password(&self, password: &str) -> bool {
		if self.accounts.is_empty() {
			return false;
		}

		let params = self.effective_scrypt_params();
		self.accounts.values().any(|account| {
			account.encrypted_private_key().as_ref().is_some_and(|encrypted_key| {
				crate::neo_protocol::NEP2::decrypt_with_params(password, encrypted_key, params)
					.is_ok()
			})
		})
	}

	/// Changes the wallet password
	pub fn change_password(
		&mut self,
		current_password: &str,
		new_password: &str,
	) -> Result<(), WalletError> {
		if new_password.is_empty() {
			return Err(WalletError::InvalidPassword);
		}

		if !self.verify_password(current_password) {
			return Err(WalletError::AccountState("Invalid password".to_string()));
		}

		let params = self.effective_scrypt_params();
		let mut updated_accounts = self.accounts.clone();

		// First decrypt all accounts with the current password
		for account in updated_accounts.values_mut() {
			if account.encrypted_private_key().is_some()
				&& account.key_pair().is_none()
				&& let Err(e) = account.decrypt_private_key_with_params(current_password, &params)
			{
				return Err(WalletError::DecryptionError(format!(
					"Failed to decrypt account {}: {}",
					account.get_address(),
					e
				)));
			}
		}

		// Re-encrypt all accounts with the new password
		let mut errors = Vec::new();
		for account in updated_accounts.values_mut() {
			if account.key_pair().is_some()
				&& let Err(e) = account.encrypt_private_key_with_params(new_password, &params)
			{
				errors.push(format!("{}: {e}", account.get_address()));
			}
		}

		finish_encryption(errors)?;
		self.accounts = updated_accounts;
		Ok(())
	}

	/// Changes the wallet password using parallel processing.
	///
	/// This method provides better performance for wallets with many accounts
	/// by parallelizing both the decryption and re-encryption processes.
	///
	/// # Arguments
	///
	/// * `current_password` - The current password of the wallet
	/// * `new_password` - The new password to set
	///
	/// # Returns
	///
	/// A `Result` indicating success or containing a `WalletError` on failure
	///
	/// # Example
	///
	/// ```no_run
	/// # use neo3::prelude::*;
	/// # let mut wallet = wallets::Wallet::new();
	/// wallet.change_password_parallel("old_password", "new_password").unwrap();
	/// ```
	pub fn change_password_parallel(
		&mut self,
		current_password: &str,
		new_password: &str,
	) -> Result<(), WalletError> {
		if new_password.is_empty() {
			return Err(WalletError::InvalidPassword);
		}

		if !self.verify_password(current_password) {
			return Err(WalletError::AccountState("Invalid password".to_string()));
		}

		let params = self.effective_scrypt_params();
		let mut updated_accounts = self.accounts.clone();

		// Decrypt accounts in place on the staging copy in parallel
		updated_accounts.par_iter_mut().try_for_each(|(_, account)| {
			if account.encrypted_private_key().is_some() && account.key_pair().is_none() {
				account.decrypt_private_key_with_params(current_password, &params).map_err(
					|e| {
						WalletError::DecryptionError(format!(
							"Failed to decrypt account {}: {}",
							account.get_address(),
							e
						))
					},
				)?;
			}
			Ok::<(), WalletError>(())
		})?;

		// Re-encrypt all accounts with the new password using parallel processing
		let errors: Vec<String> = updated_accounts
			.par_iter_mut()
			.filter_map(|(_, account)| {
				if account.key_pair().is_some()
					&& let Err(e) = account.encrypt_private_key_with_params(new_password, &params)
				{
					return Some(format!("{}: {e}", account.get_address()));
				}
				None
			})
			.collect();

		finish_encryption(errors)?;
		self.accounts = updated_accounts;
		Ok(())
	}
}
