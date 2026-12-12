use crate::{
	builder::{TransactionAttribute, TransactionSigner, WitnessRule, WitnessScope, hash_rules},
	neo_protocol::NeoWitness,
	serialize_h256, serialize_h256_option,
};
use primitive_types::{H160, H256};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

// The canonical `TransactionAttribute` does not implement `Hash`, so this
// result DTO derives `Hash`-free equality only.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TransactionResult {
	#[serde(serialize_with = "serialize_h256")]
	#[serde(deserialize_with = "super::deserialize_rpc_hash")]
	pub hash: H256,
	pub size: i32,
	pub version: i32,
	pub nonce: u32,
	pub sender: String,
	#[serde(rename = "sysfee")]
	pub sys_fee: String,
	#[serde(rename = "netfee")]
	pub net_fee: String,
	#[serde(rename = "validuntilblock")]
	pub valid_until_block: i32,
	pub signers: Vec<TransactionSigner>,
	pub attributes: Vec<TransactionAttribute>,
	pub script: String,
	pub witnesses: Vec<NeoWitness>,
	#[serde(default, rename = "blockhash")]
	#[serde(serialize_with = "serialize_h256_option")]
	#[serde(deserialize_with = "super::optional_rpc_hash")]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub block_hash: Option<H256>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub confirmations: Option<i32>,
	#[serde(rename = "blocktime")]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub block_time: Option<u64>,
	#[serde(rename = "vmstate")]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub vm_state: Option<neo3_vm::VmState>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NeoTransactionSigner {
	account: H160,
	scope: WitnessScope,
	allowed_contracts: Option<Vec<String>>,
	allowed_groups: Option<Vec<String>>,
	rules: Option<Vec<WitnessRule>>,
}

impl Hash for NeoTransactionSigner {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.account.hash(state);
		self.scope.hash(state);
		self.allowed_contracts.hash(state);
		self.allowed_groups.hash(state);
		// Witness rules are hashed through their canonical binary encoding
		// (the node-owned `WitnessRule` type does not implement `Hash`).
		self.rules.is_some().hash(state);
		if let Some(rules) = &self.rules {
			hash_rules(rules, state);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	#[test]
	fn optional_block_hash_on_unconfirmed_transactions() {
		let hash = H256::repeat_byte(0x13);
		let mut wire = json!({
			"hash":hash,"size":100,"version":0,"nonce":1,"sender":"sender",
			"sysfee":"100","netfee":"123","validuntilblock":42,"signers":[],
			"attributes":[],"script":"EA==","witnesses":[]
		});
		let result: TransactionResult = serde_json::from_value(wire.clone()).unwrap();
		assert_eq!(result.block_hash, None);
		assert!(json!(result).get("blockhash").is_none());
		for expected in [None, Some(hash)] {
			wire["blockhash"] = json!(expected);
			let parsed: TransactionResult = serde_json::from_value(wire.clone()).unwrap();
			assert_eq!(parsed.block_hash, expected);
		}
		wire["blockhash"] = json!("bad");
		assert!(serde_json::from_value::<TransactionResult>(wire).is_err());
	}
}
