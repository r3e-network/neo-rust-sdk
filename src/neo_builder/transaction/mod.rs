#![allow(clippy::module_inception)]

pub use contract_parameters_context::*;
pub use gas_estimator::*;
pub use invocation_script::*;
pub use neo3_primitives::CallFlags;
pub use neo3_primitives::OracleResponseCode;
pub use signers::*;
pub use signing_context::TransactionSigningContext;
pub use transaction::*;
pub use transaction_attribute::*;
pub(crate) use transaction_builder::fee_estimate_witness;
pub use transaction_builder::*;
pub use transaction_error::*;
pub use transaction_send_token::*;
pub use verification_script::*;
pub use witness::*;
pub use witness_rule::*;
pub use witness_scope::*;
pub use witness_verification::WitnessVerification;

mod contract_parameters_context;
mod gas_estimator;
mod invocation_script;
mod policy;
#[cfg(test)]
mod policy_tests;
mod signers;
mod signing_context;
mod transaction;
mod transaction_attribute;
mod transaction_builder;
#[cfg(test)]
mod transaction_builder_tests;
mod transaction_error;
mod transaction_send_token;
mod verification_script;
mod witness;
mod witness_rule;
mod witness_scope;
mod witness_verification;
#[cfg(test)]
mod witness_verification_tests;

#[cfg(test)]
pub use test_utils::init_logger;

#[cfg(test)]
mod test_utils {
	use std::sync::Once;

	static INIT: Once = Once::new();

	/// Initializes the tracing subscriber for test output.
	/// Safe to call multiple times — only the first invocation takes effect.
	pub fn init_logger() {
		INIT.call_once(|| {
			tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).init();
		});
	}
}

#[cfg(test)]
mod call_flags_tests {
	use super::*;

	#[test]
	fn test_canonical_call_flags_bits() {
		// Bit values are fixed by the node's canonical `bitflags` type.
		assert_eq!(CallFlags::NONE.bits(), 0u8);
		assert_eq!(CallFlags::READ_STATES.bits(), 0b0000_0001);
		assert_eq!(CallFlags::WRITE_STATES.bits(), 0b0000_0010);
		assert_eq!(CallFlags::ALLOW_CALL.bits(), 0b0000_0100);
		assert_eq!(CallFlags::ALLOW_NOTIFY.bits(), 0b0000_1000);
		assert_eq!(CallFlags::STATES.bits(), 0b0000_0011);
		assert_eq!(CallFlags::READ_ONLY.bits(), 0b0000_0101);
		assert_eq!(CallFlags::ALL.bits(), 0b0000_1111);
	}

	#[test]
	fn test_call_flags_roundtrip() {
		let combined = CallFlags::READ_STATES | CallFlags::ALLOW_CALL;
		assert_eq!(combined, CallFlags::READ_ONLY);
		assert!(combined.contains(CallFlags::READ_STATES));
		assert!(!combined.contains(CallFlags::WRITE_STATES));
		assert_eq!(CallFlags::from_bits(combined.bits()), Some(combined));
	}
}
