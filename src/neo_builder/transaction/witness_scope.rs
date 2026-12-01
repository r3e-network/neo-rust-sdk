//! Witness-scope facade: re-exports the canonical node `WitnessScope`.
//!
//! The node's `WitnessScope` (in `neo3-primitives`) is the C#-exact flags
//! type: a single value that can represent combined scopes such as
//! `CALLED_BY_ENTRY | CUSTOM_CONTRACTS` (0x11), which the SDK's former
//! unit enum could not. Flag constants use the canonical SCREAMING_SNAKE
//! names (`NONE`, `CALLED_BY_ENTRY`, `CUSTOM_CONTRACTS`, `CUSTOM_GROUPS`,
//! `WITNESS_RULES`, `GLOBAL`).

pub use neo3_primitives::WitnessScope;
