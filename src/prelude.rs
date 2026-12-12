//! # NeoRust prelude
//!
//! A curated re-export of the most commonly used types, traits, and helpers
//! from across the crate. Pull it in once and skip the import boilerplate:
//!
//! ```rust
//! use neo3::prelude::*;
//! ```
//!
//! ## What you get
//!
//! | Category | Highlights |
//! |----------|------------|
//! | **High-level SDK** | [`Neo`], [`NeoBuilder`], [`SdkConfig`], [`Token`], [`Balance`], [`Network`] |
//! | Primitives | [`Address`], [`ScriptHash`], [`Bytes`], `H160`, `H256`, `U256` |
//! | Contracts | [`ContractManifest`], [`ContractParameter`], [`InvocationResult`], [`NefFile`] |
//! | VM | [`OpCode`], [`StackItem`], [`StackValueExt`], [`VmState`] |
//! | NNS | [`NeoNameService`](crate::neo_contract::NeoNameService), [`NNSName`], [`RecordType`](crate::neo_types::RecordType) |
//! | Errors | [`NeoError`] — unified error with `kind()` / `is_retryable()` / recovery hints |
//! | Module aliases | `builder`, `providers`, `codec`, `config`, `crypto`, `protocol`, `wallets`, `x` |
//! | Encoding helpers | [`Base64Encode`], [`StringExt`], `ToBase58`, `ToHexString`, … |
//!
//! ## Quick start via the prelude
//!
//! The high-level entry point is available straight from the prelude, so a
//! working client is a one-liner:
//!
//! ```no_run
//! use neo3::prelude::*;
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), NeoError> {
//! let neo = Neo::testnet().await?;
//! let height = neo.get_block_height().await?;
//! println!("tip = {height}");
//! # Ok(())
//! # }
//! ```
//!
//! ## When to import the prelude vs explicit paths
//!
//! - **Use the prelude** when writing application code that touches many parts
//!   of the SDK (transactions, contracts, wallets, RPC).
//! - **Use explicit imports** in library code, or when you only need one or
//!   two types — it keeps namespaces clean and helps incremental compilation.
//!
//! [`NeoError`]: crate::neo_error::unified::NeoError
//! [`Neo`]: crate::sdk::Neo
//! [`NeoBuilder`]: crate::sdk::NeoBuilder
//! [`SdkConfig`]: crate::sdk::SdkConfig
//! [`Token`]: crate::sdk::Token
//! [`Balance`]: crate::sdk::Balance
//! [`Network`]: crate::sdk::Network
// Unified error type (modern). Carries kind()/is_retryable()/recovery hints,
// and has From impls for every domain error (ProviderError, BuilderError,
// ContractError, WalletError, CryptoError, Neo3Error, io, serde, ...), so a
// single `fn() -> Result<T, NeoError>` boundary composes with `?` across the
// whole SDK. This is the same type returned by the high-level `sdk::Neo`.
pub use crate::neo_error::unified::{NeoError, NeoErrorKind, ProvideErrorMetadata};

// Domain error types — re-exported so users can match on specific failure
// modes without reaching into internal module paths.
pub use crate::neo_builder::BuilderError;
pub use crate::neo_clients::ProviderError;
pub use crate::neo_error::{
	ContractError, CryptoError, NetworkError, SerializationError, TransactionError, WalletError,
};

// SDK version
pub use crate::VERSION;

// === Core Types ===
// Basic blockchain types
pub use crate::neo_types::{
	Address, AddressExtension, AddressOrScriptHash, Base64Encode, Bytes, NameOrAddress, ScriptHash,
	ScriptHashExtension, StringExt, ToBase58, TryBase64Encode, TryStringExt, TxHash,
};

// Contract-related types
pub use crate::neo_types::{
	ContractManifest, ContractManifestExt, ContractParameter, ContractParameterExt,
	ContractParameterType, ContractState, InvocationResult, NefFile, NefFileExt,
	parse_contract_arguments, parse_contract_data, parse_rpc_stack_item,
};

// VM and runtime types
pub use crate::neo_types::VmStateExt;
pub use crate::neo_types::{OpCode, StackItem, StackItemType, StackValue, StackValueExt, VmState};

// NNS-related types
pub use crate::neo_contract::NeoNameService;
pub use crate::neo_types::{NNSName, NNSRoot, NameState, RecordState, RecordType};

// Common external types
pub use primitive_types::{H160, H256, U256};
pub use serde_json::Value as ParameterValue;
pub use url::Url;

// === Serialization Helpers ===
pub use crate::neo_types::{
	// H160/H256 serialization
	deserialize_h160,
	deserialize_h256,
	// Other serialization helpers
	deserialize_script_hash,
	deserialize_u64,
	// U256 serialization
	deserialize_u256,
	deserialize_vec_h256,
	deserialize_vec_u256,
	deserialize_wildcard,
	serialize_h160,
	serialize_h256,
	serialize_script_hash,
	serialize_u64,

	serialize_u256,
	serialize_vec_h256,

	serialize_vec_u256,
	serialize_wildcard,
};

pub use crate::neo_protocol::Nep11Properties;

// === Application logs and block notifications ===
pub use crate::neo_protocol::{
	ApplicationTrace, BlockNotifications, ContainedNotification, ContractInvocation,
	ExecutionContainer, ExecutionRecord, ExecutionTrace, NodeApplicationSettings, NodeInfo,
	NotificationFilter, TriggerType,
};

// === Core Functionality Modules ===
// Aliased module names are defined once in `lib.rs` and re-exported here for
// `use neo3::prelude::*` convenience.
pub use crate::{builder, codec, config, crypto, protocol, providers, wallets, x};

// === Extension Traits ===
pub use crate::neo_builder::{
	ScriptBuilderExt, TransactionAttributeExt, TransactionBuilderGasExt, WitnessExt,
};
pub use crate::neo_crypto::hash::{HashableForString, HashableForVec};
pub use crate::neo_crypto::{
	CryptoLibHashable, KeyPair, KeyPairExt, PrivateKeyExtension, PublicKeyExtension,
	Secp256r1PublicKeyExt,
};

// === Extension modules ===
// These are full modules that provide specialized functionality
pub use crate::neo_fs; // NeoFS distributed storage

// Re-export ValueExtension
pub use crate::neo_types::ValueExtension;

// === Utility Traits ===
// Hex and base64 encoding/decoding utilities
pub use crate::neo_crypto::utils::{FromBase64String, FromHexString, ToHexString};

// === High-level SDK API ===
// The opinionated, batteries-included entry point. `Neo::testnet()`,
// `Neo::from_env()`, `Neo::connect(url)` — see the crate-level docs for
// guidance on when to use this layer versus the lower-level `providers::RpcClient`.
pub use crate::sdk::fee::{FeePolicy, FeePriority};
pub use crate::sdk::{
	Balance, BalanceReport, DecimalAmount, Neo, NeoBuilder, Network, SdkConfig, Token,
	TokenBalance, TokenBalanceIssue, Transfer,
};

// === Smart Contracts & NFT Support ===
// Common contract interfaces including NEP-11 NFT standard support.
pub use crate::neo_contract::{NeoURI, NftContract, NonFungibleTokenTrait};

// NEP-27 contract event query builder
pub use crate::neo_contract::{ContractEventQuery, ContractEventResult, EventCursor, EventRecord};

// NEP-91 account event query builder
pub use crate::neo_contract::{AccountEventQuery, AccountEventResult};

// Session Key Management
// Temporary, limited-permission keys for enterprise/multi-sig delegation
pub use crate::neo_wallets::{CallFlagsWrapper, SessionKeyConfig, SessionSigner};

// Test Node Emulator
// In-process mock RPC server for deterministic testing and simulation
pub use crate::neo_protocol::{
	TestBlock, TestNode, TestNodeConfig, TestNodeError, TestTransaction,
};
