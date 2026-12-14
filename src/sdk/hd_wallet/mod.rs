//! HD Wallet support with BIP-39/44 implementation
//!
//! This module provides a complete hierarchical deterministic (HD) wallet
//! implementation for Neo blockchain, following BIP-39 (mnemonic generation)
//! and BIP-44 (derivation paths) standards. HD wallets allow users to manage
//! multiple accounts from a single seed phrase.
//!
//! ## Features
//!
//! - **BIP-39 Mnemonics**: 12-24 word seed phrases for wallet generation
//! - **BIP-44 Paths**: Standard derivation paths (m/44'/888'/...)
//! - **Multiple Accounts**: Derive unlimited accounts from one seed
//! - **Fast Derivation**: <10ms per account derivation
//! - **Passphrase Support**: Optional BIP-39 passphrase for extra security
//! - **Multi-language**: Support for multiple mnemonic languages
//!
//! ## Security
//!
//! - Never share your mnemonic phrase
//! - Store mnemonics securely offline
//! - Use passphrases for additional security
//! - Consider hardware wallet integration for production
//!
//! ## Example
//!
//! ```rust,no_run
//! use neo3::sdk::hd_wallet::{HDWallet, HDWalletBuilder};
//! use bip39::Language;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // Generate new wallet with 24 words
//! let wallet = HDWallet::generate(24, None)?;
//! let _mnemonic = wallet.mnemonic_phrase();
//! // SECURITY: Store the mnemonic securely offline. Avoid logging it.
//!
//! // Derive accounts
//! let mut wallet = wallet;
//! let account1 = wallet.derive_account("m/44'/888'/0'/0/0")?;
//! let account2 = wallet.derive_account("m/44'/888'/0'/0/1")?;
//!
//! // Import existing mnemonic
//! let restored = HDWallet::from_phrase(
//!     "your twelve word mnemonic phrase goes here for wallet restoration",
//!     None,
//!     Language::English
//! )?;
//! # Ok(())
//! # }
//! ```

use crate::neo_error::unified::{ErrorRecovery, NeoError};
use crate::neo_protocol::{Account, AccountTrait};
use bip39::{Language, Mnemonic};
use p256::elliptic_curve::zeroize::Zeroize;
use std::{collections::HashMap, fmt};

mod derivation;
mod storage;
#[cfg(test)]
mod tests;

pub use derivation::DerivationPath;
use derivation::{DerivationBranch, ExtendedPrivateKey, HARDENED};

/// HD Wallet implementation with BIP-39/44 support
///
/// The main HD wallet structure that manages mnemonic phrases, seed generation,
/// and account derivation. This implementation follows industry standards for
/// hierarchical deterministic wallets, ensuring compatibility with other
/// Neo wallets that support BIP-39/44.
///
/// ## Internal Structure
///
/// - Mnemonic phrase for wallet recovery
/// - Master seed and keys derived from mnemonic
/// - Cache of derived accounts for performance
/// - Support for multiple languages
pub struct HDWallet {
	/// Mnemonic phrase as string
	pub(super) mnemonic_phrase: String,
	/// Optional BIP-39 passphrase used to derive the seed.
	pub(super) passphrase: Option<String>,
	/// Master private key
	master_key: ExtendedPrivateKey,
	/// Cached derived accounts
	pub(super) accounts: HashMap<DerivationPath, Account>,
	/// Language for mnemonic
	pub(super) language: Language,
}

impl fmt::Debug for HDWallet {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("HDWallet")
			.field("mnemonic_words", &self.mnemonic_phrase.split_whitespace().count())
			.field("language", &self.language)
			.field("accounts_cached", &self.accounts.len())
			.field("has_passphrase", &self.passphrase.is_some())
			.field("master_key", &"<redacted>")
			.finish()
	}
}

impl Drop for HDWallet {
	fn drop(&mut self) {
		self.mnemonic_phrase.zeroize();
		if let Some(passphrase) = &mut self.passphrase {
			passphrase.zeroize();
		}
		self.master_key.key.zeroize();
		self.master_key.chain_code.zeroize();
	}
}

impl HDWallet {
	/// Generate a new HD wallet with random mnemonic in the default English wordlist.
	///
	/// Creates a new wallet with a randomly generated mnemonic phrase.
	/// The entropy and security increase with word count:
	/// - 12 words: 128 bits of entropy (minimum recommended)
	/// - 24 words: 256 bits of entropy (maximum security)
	///
	/// # Arguments
	///
	/// * `word_count` - Number of words (12, 15, 18, 21, or 24)
	/// * `passphrase` - Optional BIP-39 passphrase for extra security
	///
	/// # Security Note
	///
	/// The passphrase acts as a "25th word" and creates a completely
	/// different wallet. Loss of the passphrase means loss of funds.
	pub fn generate(word_count: usize, passphrase: Option<&str>) -> Result<Self, NeoError> {
		Self::generate_with_language(word_count, passphrase, Language::English)
	}

	/// Generate a new HD wallet with a random mnemonic in the requested BIP-39 language.
	pub fn generate_with_language(
		word_count: usize,
		passphrase: Option<&str>,
		language: Language,
	) -> Result<Self, NeoError> {
		match word_count {
			12 | 15 | 18 | 21 | 24 => {},
			_ => {
				return Err(NeoError::Wallet {
					message: format!(
						"Invalid word count: {}. Use 12, 15, 18, 21, or 24",
						word_count
					),
					source: None,
					recovery: ErrorRecovery::new()
						.suggest("Use 12 words for standard security")
						.suggest("Use 24 words for maximum security"),
				});
			},
		};

		let mnemonic =
			Mnemonic::generate_in(language, word_count).map_err(|e| NeoError::Wallet {
				message: format!("Failed to generate mnemonic: {e}"),
				source: Some(Box::new(e)),
				recovery: ErrorRecovery::new()
					.suggest("Ensure a secure OS random number generator is available")
					.suggest(
						"If running in a constrained environment, provide an existing mnemonic",
					),
			})?;

		Self::from_mnemonic(mnemonic, passphrase, language)
	}

	/// Create HD wallet from existing mnemonic phrase
	///
	/// # Arguments
	/// * `mnemonic` - BIP-39 mnemonic phrase
	/// * `passphrase` - Optional BIP-39 passphrase
	/// * `language` - Mnemonic language
	pub fn from_mnemonic(
		mnemonic: Mnemonic,
		passphrase: Option<&str>,
		language: Language,
	) -> Result<Self, NeoError> {
		let mut seed = mnemonic.to_seed(passphrase.unwrap_or(""));
		let master_key = ExtendedPrivateKey::from_seed(&seed);
		seed.zeroize();
		let master_key = master_key?;
		let mnemonic_phrase = mnemonic.to_string();

		Ok(Self {
			mnemonic_phrase,
			passphrase: passphrase.map(str::to_owned),
			master_key,
			accounts: HashMap::new(),
			language,
		})
	}

	/// Create HD wallet from mnemonic string
	pub fn from_phrase(
		phrase: &str,
		passphrase: Option<&str>,
		language: Language,
	) -> Result<Self, NeoError> {
		let mnemonic = Mnemonic::parse_in(language, phrase).map_err(|e| NeoError::Wallet {
			message: format!("Invalid mnemonic phrase: {}", e),
			source: Some(Box::new(e)),
			recovery: ErrorRecovery::new()
				.suggest("Check for typos in the mnemonic phrase")
				.suggest("Ensure all words are from the BIP-39 word list")
				.suggest("Verify the correct number of words (12, 15, 18, 21, or 24)"),
		})?;

		Self::from_mnemonic(mnemonic, passphrase, language)
	}

	/// Get the mnemonic phrase
	pub fn mnemonic_phrase(&self) -> &str {
		&self.mnemonic_phrase
	}

	/// Derive an account at the given path
	///
	/// Derives a Neo account at the specified BIP-44 path. Accounts are
	/// cached for performance, so repeated derivations of the same path
	/// are nearly instant.
	///
	/// # Arguments
	///
	/// * `path` - Derivation path (e.g., "m/44'/888'/0'/0/0")
	///
	/// # Returns
	///
	/// A Neo `Account` that can be used for transactions
	///
	/// Equivalent spellings such as paths with or without `m/` share a cache entry.
	pub fn derive_account(&mut self, path: &str) -> Result<Account, NeoError> {
		self.derive_path(path.parse()?)
	}

	/// Derive an account from a parsed path without formatting it as text.
	pub fn derive_path(&mut self, path: DerivationPath) -> Result<Account, NeoError> {
		self.derive_at_path(path, &mut DerivationBranch::default())
	}

	fn derive_at_path(
		&mut self,
		path: DerivationPath,
		branch: &mut DerivationBranch,
	) -> Result<Account, NeoError> {
		use std::collections::hash_map::Entry;
		let slot = match self.accounts.entry(path) {
			Entry::Occupied(entry) => return Ok(entry.get().clone()),
			Entry::Vacant(entry) => entry,
		};
		let child = branch.derive(&self.master_key, path)?;
		// Construct the same account directly without encoding and decoding WIF.
		let pair = crate::neo_crypto::KeyPair::from_private_key(&child.key).map_err(|e| {
			NeoError::Wallet {
				message: format!("Invalid derived key: {e}"),
				source: None,
				recovery: ErrorRecovery::new(),
			}
		})?;
		let account = Account::from_key_pair(pair, None, None).map_err(|e| NeoError::Wallet {
			message: format!("Failed to create account from derived key: {e}"),
			source: None,
			recovery: ErrorRecovery::new(),
		})?;
		Ok(slot.insert(account).clone())
	}

	/// Derive `count` consecutive hardened accounts, each at change 0 and
	/// address index 0. The entire index range is checked before derivation.
	pub fn derive_accounts(
		&mut self,
		account_index: u32,
		count: u32,
	) -> Result<Vec<Account>, NeoError> {
		self.derive_range(account_index, count, |index| DerivationPath::new_neo(index, 0))
	}

	/// Derive consecutive external addresses in a single account, starting
	/// at `m/44'/888'/account'/0/first_index`. The range must stay below 2^31.
	/// A zero count returns an empty list.
	pub fn derive_addresses(
		&mut self,
		account: u32,
		first_index: u32,
		count: u32,
	) -> Result<Vec<Account>, NeoError> {
		self.derive_range(first_index, count, |index| DerivationPath::new_neo(account, index))
	}

	fn derive_range(
		&mut self,
		first: u32,
		count: u32,
		path: impl Fn(u32) -> Result<DerivationPath, NeoError>,
	) -> Result<Vec<Account>, NeoError> {
		if count == 0 {
			return Ok(Vec::new());
		}
		let end = first
			.checked_add(count)
			.filter(|&end| end <= HARDENED)
			.ok_or_else(DerivationPath::index_error)?;
		let mut branch = DerivationBranch::default();
		let mut accounts = Vec::new();
		for index in first..end {
			accounts.push(self.derive_at_path(path(index)?, &mut branch)?);
		}
		Ok(accounts)
	}

	/// Get the default account (m/44'/888'/0'/0/0)
	pub fn get_default_account(&mut self) -> Result<Account, NeoError> {
		self.derive_path(DerivationPath::new_neo(0, 0)?)
	}
}

/// Builder for HD wallet configuration
///
/// Provides a fluent interface for creating HD wallets with custom
/// configuration. Supports both generating new wallets and importing
/// existing mnemonics.
#[derive(Clone)]
pub struct HDWalletBuilder {
	word_count: usize,
	passphrase: Option<String>,
	language: Language,
	mnemonic: Option<String>,
}

impl fmt::Debug for HDWalletBuilder {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("HDWalletBuilder")
			.field("word_count", &self.word_count)
			.field("language", &self.language)
			.field("has_passphrase", &self.passphrase.is_some())
			.field("has_mnemonic", &self.mnemonic.is_some())
			.finish()
	}
}

impl Drop for HDWalletBuilder {
	fn drop(&mut self) {
		if let Some(passphrase) = &mut self.passphrase {
			passphrase.zeroize();
		}
		if let Some(mnemonic) = &mut self.mnemonic {
			mnemonic.zeroize();
		}
	}
}

impl Default for HDWalletBuilder {
	fn default() -> Self {
		Self { word_count: 12, passphrase: None, language: Language::English, mnemonic: None }
	}
}

impl HDWalletBuilder {
	/// Create a new builder
	pub fn new() -> Self {
		Self::default()
	}

	/// Set word count for mnemonic generation
	#[must_use]
	pub fn word_count(mut self, count: usize) -> Self {
		self.word_count = count;
		self
	}

	/// Set BIP-39 passphrase
	#[must_use]
	pub fn passphrase(mut self, passphrase: impl Into<String>) -> Self {
		self.passphrase = Some(passphrase.into());
		self
	}

	/// Set mnemonic language
	#[must_use]
	pub fn language(mut self, language: Language) -> Self {
		self.language = language;
		self
	}

	/// Set existing mnemonic phrase
	#[must_use]
	pub fn mnemonic(mut self, mnemonic: impl Into<String>) -> Self {
		self.mnemonic = Some(mnemonic.into());
		self
	}

	/// Build the HD wallet
	pub fn build(self) -> Result<HDWallet, NeoError> {
		let language = self.language;
		let passphrase = self.passphrase.as_deref();

		if let Some(mnemonic_phrase) = self.mnemonic.as_deref() {
			HDWallet::from_phrase(mnemonic_phrase, passphrase, language)
		} else {
			HDWallet::generate_with_language(self.word_count, passphrase, language)
		}
	}
}
