use primitive_types::H160;
use serde::{Deserialize, Serialize};

use crate::ContractNef;
use neo3::prelude::{
	ContractManifest, InvocationResult, StackItem, StackValueExt, deserialize_h160,
	deserialize_script_hash, serialize_h160, serialize_script_hash,
};

#[derive(Clone, Debug, Hash, Serialize, Deserialize, PartialEq)]
pub struct ContractState {
	#[serde(default)]
	pub id: i32,
	pub nef: ContractNef,
	#[serde(rename = "updatecounter", default)]
	pub update_counter: i32,
	#[serde(serialize_with = "serialize_h160", deserialize_with = "deserialize_h160", default)]
	pub hash: H160,
	pub manifest: ContractManifest,
}

impl ContractState {
	pub fn new(
		id: i32,
		update_counter: i32,
		hash: H160,
		nef: ContractNef,
		manifest: ContractManifest,
	) -> Self {
		Self { id, nef, update_counter, hash, manifest }
	}

	pub fn contract_identifiers(
		stack_item: &StackItem,
	) -> Result<ContractIdentifiers, &'static str> {
		let [id, hash] = stack_item
			.as_array_ref()
			.ok_or("Expected an array or struct of contract identifiers")?
		else {
			return Err("Expected exactly two contract identifier fields");
		};
		// Management stores the contract ID as a four-byte big-endian key.
		// Older SDK reports and custom contracts may carry a VM integer.
		let id = match id {
			StackItem::ByteString(bytes) | StackItem::Buffer(bytes) => i32::from_be_bytes(
				bytes
					.as_slice()
					.try_into()
					.map_err(|_| "Contract ID must be exactly four bytes")?,
			),
			StackItem::Integer(_) | StackItem::BigInteger(_) => id
				.as_int()
				.and_then(|n| i32::try_from(n).ok())
				.ok_or("Contract ID does not fit in i32")?,
			_ => return Err("Expected a four-byte contract ID or VM integer"),
		};
		let hash = hash.as_hash160().ok_or("Contract hash must be 20 bytes")?;
		Ok(ContractIdentifiers { id, hash })
	}
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct ContractIdentifiers {
	pub id: i32,
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	pub hash: H160,
}

impl ContractIdentifiers {
	/// Safely converts from InvocationResult
	pub fn from_invocation_result(result: InvocationResult) -> Result<Self, String> {
		if result.has_state_fault() {
			return Err(format!(
				"Contract identifier invocation failed: {}",
				result.exception.as_deref().unwrap_or("unknown VM error")
			));
		}
		let [stack_item] = result.stack.as_slice() else {
			return Err(format!(
				"Expected one contract identifier result, received {}",
				result.stack.len()
			));
		};
		ContractState::contract_identifiers(stack_item).map_err(|e| {
			format!("Failed to convert InvocationResult to ContractIdentifiers: {}", e)
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn identifiers_use_checked_ids_and_vm_byte_order() {
		let le: Vec<u8> = (0..20).collect();
		let pair = |id| StackItem::Struct(vec![id, StackItem::ByteString(le.clone())]);
		let decoded = ContractState::contract_identifiers(&pair(StackItem::Integer(-7))).unwrap();
		assert_eq!(decoded.id, -7);
		assert!(decoded.hash.as_bytes().iter().eq(le.iter().rev()));
		for bad in [
			StackItem::Integer(i32::MAX as i64 + 1),
			StackItem::Integer(i32::MIN as i64 - 1),
			StackItem::Boolean(true),
			StackItem::Pointer(3),
			StackItem::ByteString(vec![1, 2, 3]),
			StackItem::Buffer(vec![1, 2, 3, 4, 5]),
		] {
			assert!(ContractState::contract_identifiers(&pair(bad)).is_err());
		}
		let result:InvocationResult=serde_json::from_value(json!({"script":"EQ==","state":"FAULT","gasconsumed":"1","exception":"failed","stack":[pair(StackItem::Integer(42))]})).unwrap();
		assert!(
			ContractIdentifiers::from_invocation_result(result)
				.unwrap_err()
				.contains("failed")
		);
	}
}
