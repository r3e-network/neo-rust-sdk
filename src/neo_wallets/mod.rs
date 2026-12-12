#![deny(unsafe_code)]

//! # Neo Wallets
//!
//! Wallet management for the Neo N3 blockchain.
//!
//! ## Overview
//!
//! The neo_wallets module provides comprehensive wallet management functionality for the Neo N3 blockchain.
//! It includes:
//!
//! - Wallet creation and loading
//! - NEP-6 wallet standard support
//! - BIP-39 mnemonic phrase support
//! - Transaction signing
//! - Key management and derivation
//! - Hardware wallet integration (Ledger)
//! - Secure key storage
//! - Wallet backup and recovery
//!
//! This module enables secure management of private keys and accounts, allowing users to interact
//! with the Neo N3 blockchain in a secure manner.
//!
//! ## Examples
//!
//! ### Creating and using a wallet
//!
//! ```rust,no_run
//! use neo3::neo_wallets::Wallet;
//! use std::path::Path;
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let mut wallet = Wallet::try_new()?;
//!     let password = std::env::var("NEO_WALLET_PASSWORD")?;
//!     wallet.encrypt_accounts(&password)?;
//!     let path = Path::new("my_wallet.json");
//!     wallet.save_to_file(path.to_path_buf())?;
//!
//!     // Read public metadata without unlocking accounts.
//!     let saved = Wallet::load_from_file(path)?;
//!     println!("Accounts: {}", saved.get_accounts().len());
//!
//!     Ok(())
//! }
//! ```
//!
//! ### Working with BIP-39 accounts
//!
//! ```no_run
//! use neo3::neo_wallets::Bip39Account;
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     // Create a new BIP-39 account
//!     let account = Bip39Account::create("password123")?;
//!     let _mnemonic = account.mnemonic().to_string();
//!     // SECURITY: Store the mnemonic securely offline. Avoid logging it.
//!     
//!     // Recover an account from a mnemonic
//!     let mnemonic = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
//!     let recovered = Bip39Account::from_bip39_mnemonic("password123", mnemonic)?;
//!     
//!     Ok(())
//! }
//! ```

#[cfg(feature = "ledger")]
pub use ledger::{HDPath, LedgerWallet};
#[cfg(all(feature = "yubihsm", not(target_arch = "wasm32")))]
pub use yubihsm;

use crate::neo_protocol::Account;
pub use bip39_account::*;
pub use error::*;
pub use session_key::{
	CallFlagsWrapper, SessionKeyConfig, SessionSigner, derive_session_key, verify_session_proof,
};
pub use wallet::*;
pub use wallet_signer::WalletSigner;
pub use wallet_trait::WalletTrait;

#[cfg(feature = "ledger")]
mod ledger;
pub mod session_key;
pub mod wallet;
mod wallet_trait;

/// A wallet instantiated with a locally stored private key
pub type LocalWallet = WalletSigner<Account>;
// pub type LocalWallet = Wallet<ethers_core::k256::ecdsa::SigningKey>;

/// A wallet instantiated with a YubiHSM
#[cfg(feature = "yubi")]
pub type YubiWallet = WalletSigner<yubi::YubiHsmSigner>;

/// In-memory P-256 wallet for tests. No USB device or HTTP connector is used.
#[cfg(feature = "mock-hsm")]
pub type MockYubiWallet = WalletSigner<yubi::YubiHsmSigner<yubi::MockDevice>>;

mod yubi;

mod bip39_account;
mod error;
mod wallet_signer;
