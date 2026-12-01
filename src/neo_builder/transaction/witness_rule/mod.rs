//! Witness-rule types, re-exported from the canonical node crate.
//!
//! `WitnessRuleAction`, `WitnessCondition` and `WitnessRule` are owned by
//! `neo3-primitives` (the node's foundation crate) and are re-exported here
//! unchanged. This module only adds the SDK binary codec ([`mod@codec`])
//! plus a conversion helper for the SDK's big-endian `H160`.
//!
//! # Usage
//!
//! Create a witness rule:
//! ```rust
//! use neo3::neo_builder::{WitnessCondition, WitnessRule, WitnessRuleAction};
//!
//! let condition = WitnessCondition::CalledByEntry;
//! let rule = WitnessRule::new(WitnessRuleAction::Allow, condition);
//! assert_eq!(rule.action, WitnessRuleAction::Allow);
//! ```
//!
//! Binary round-trip through the SDK codec:
//! ```rust
//! use neo3::neo_builder::{WitnessCondition, WitnessRule, WitnessRuleAction};
//! use neo3::neo_codec::{Decoder, NeoSerializable};
//!
//! let rule = WitnessRule::new(
//!     WitnessRuleAction::Allow,
//!     WitnessCondition::CalledByEntry,
//! );
//! let serialized = rule.to_array();
//! let mut decoder = Decoder::new(&serialized);
//! let deserialized = WitnessRule::decode(&mut decoder).unwrap();
//! assert_eq!(deserialized, rule);
//! ```

mod codec;

pub use codec::{
	h256_from_uint256, hash_rules, script_hash_from_uint160, uint160_from_script_hash,
	uint256_from_h256,
};

pub use neo3_primitives::WitnessRuleAction;
/// Compatibility alias for the SDK's pre-convergence action type name.
pub use neo3_primitives::WitnessRuleAction as WitnessAction;
pub use neo3_primitives::{WitnessCondition, WitnessRule};
