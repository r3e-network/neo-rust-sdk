//! The RPC-facing method token.
//!
//! `ContractMethodToken` is now a compatibility alias of the canonical node
//! `MethodToken` (`neo3_smart_contract`); the SDK's RPC NEF DTO
//! (`ContractNef`) embeds it with the C# RPC wire serde implemented in
//! `contract_nef.rs`, which delegates to the canonical `to_json`/`from_json`
//! pair.

pub use neo3_smart_contract::MethodToken as ContractMethodToken;
