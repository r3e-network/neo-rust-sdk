//! Whitelisted contract type for fee exemptions.
//!
//! This module defines the WhitelistedContract type which is used by the Policy contract
//! to manage contracts that are exempt from execution fees.
//!
//! Introduced in Neo 3.9 (HF_Faun).

use primitive_types::H160;
use serde::{Deserialize, Serialize};

use crate::neo_types::{StackItem, StackValueExt};

/// Represents a contract method that is whitelisted for fee exemption.
///
/// When a contract method is whitelisted, invocations of that method will use
/// the specified fixed fee instead of the calculated execution fee.
///
/// This feature was introduced in Neo 3.9 (HF_Faun) to allow the committee
/// to designate certain contract methods as having reduced or zero fees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhitelistedContract {
	/// The script hash of the whitelisted contract.
	pub contract_hash: H160,

	/// The name of the whitelisted method.
	pub method: String,

	/// The number of arguments the method takes, or -1 for any arity.
	/// This is used to uniquely identify overloaded methods.
	pub arg_count: i32,

	/// The fixed execution fee in GAS base units (10^-8 GAS).
	/// This replaces the calculated execution fee when the method is invoked.
	pub fixed_fee: i64,
}

impl WhitelistedContract {
	/// Creates a new WhitelistedContract.
	pub fn new(contract_hash: H160, method: String, arg_count: i32, fixed_fee: i64) -> Self {
		Self { contract_hash, method, arg_count, fixed_fee }
	}

	/// Check a method selector and fee before creating a policy proposal.
	pub(crate) fn validate_fields(
		method: &str,
		arg_count: i32,
		fixed_fee: i64,
	) -> Result<(), String> {
		if method.is_empty() {
			return Err("Missing whitelist method name".into());
		}
		if arg_count < -1 {
			return Err("Whitelist argument count must be -1 or nonnegative".into());
		}
		if fixed_fee < 0 {
			return Err("Fixed fee cannot be negative".into());
		}
		Ok(())
	}

	/// Decode a four-field native fee record without coercing booleans or truncating integers.
	pub fn from_stack_item(item: &StackItem) -> Result<Self, String> {
		let Some([hash, name, count, fee]) = item.as_array_ref() else {
			return Err("Expected a four-field whitelist record".into());
		};
		let contract_hash = hash.as_hash160().ok_or("Invalid contract hash")?;
		let (StackItem::Buffer(bytes) | StackItem::ByteString(bytes)) = name else {
			return Err("Expected a whitelist method name".into());
		};
		let method = std::str::from_utf8(bytes).map_err(|_| "Invalid UTF-8 method name")?;
		let integer = |item: &StackItem| match item {
			StackItem::Integer(_) | StackItem::BigInteger(_) => item.as_int(),
			_ => None,
		};
		let arg_count = integer(count)
			.and_then(|n| i32::try_from(n).ok())
			.ok_or("Invalid argument count")?;
		let fixed_fee = integer(fee).ok_or("Invalid fixed fee")?;
		Self::validate_fields(method, arg_count, fixed_fee)?;
		Ok(Self::new(contract_hash, method.to_owned(), arg_count, fixed_fee))
	}
}

impl std::fmt::Display for WhitelistedContract {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(
			f,
			"WhitelistedContract {{ contract: 0x{:x}, method: {}, args: {}, fee: {} }}",
			self.contract_hash, self.method, self.arg_count, self.fixed_fee
		)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn fixed_fee_records_require_exact_types_and_checked_arity() {
		let fields = vec![
			StackItem::ByteString((1..=20).collect()),
			StackItem::Buffer(b"balanceOf".to_vec()),
			StackItem::Integer(-1),
			StackItem::Integer(0),
		];
		let record =
			WhitelistedContract::from_stack_item(&StackItem::Struct(fields.clone())).unwrap();
		assert_eq!(record.contract_hash.as_bytes(), (1..=20).rev().collect::<Vec<_>>().as_slice());
		assert_eq!(record.method, "balanceOf");
		assert_eq!((record.arg_count, record.fixed_fee), (-1, 0));
		for (idx, invalid) in [
			(2, StackItem::Integer(4_294_967_297)),
			(2, StackItem::Integer(-2)),
			(2, StackItem::Boolean(true)),
			(3, StackItem::Pointer(0)),
			(3, StackItem::Integer(-1)),
			(3, StackItem::Boolean(false)),
			(1, StackItem::ByteString(vec![255])),
			(1, StackItem::ByteString(vec![])),
			(0, StackItem::Buffer(vec![1; 19])),
		] {
			let mut row = fields.clone();
			row[idx] = invalid;
			assert!(
				WhitelistedContract::from_stack_item(&StackItem::Array(row)).is_err(),
				"field {idx}"
			);
		}
		let mut extra = fields;
		extra.push(StackItem::Null);
		assert!(WhitelistedContract::from_stack_item(&StackItem::Struct(extra)).is_err());
	}

	#[test]
	fn test_whitelisted_contract_new() {
		let hash = H160::from_low_u64_be(1);
		let contract = WhitelistedContract::new(hash, "transfer".to_string(), 4, 100000);

		assert_eq!(contract.contract_hash, hash);
		assert_eq!(contract.method, "transfer");
		assert_eq!(contract.arg_count, 4);
		assert_eq!(contract.fixed_fee, 100000);
	}

	#[test]
	fn test_whitelisted_contract_display() {
		let hash = H160::zero();
		let contract = WhitelistedContract::new(hash, "test".to_string(), 2, 50000);

		let display = format!("{}", contract);
		assert!(display.contains("test"));
		assert!(display.contains("2"));
		assert!(display.contains("50000"));
	}
}
