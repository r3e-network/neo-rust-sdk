use serde::{Deserialize, Serialize};

use crate::neo_types::{
	H256, deserialize_h256, deserialize_h256_option, serialize_h256, serialize_h256_option,
};

/// Basic N3 block model used by the legacy WebSocket transport.
/// Note: This type is used by test code in ipc.rs and legacy_ws.rs which uses testcontainers.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct Block<TX, W> {
	/// The hash of the block.
	#[serde(serialize_with = "serialize_h256")]
	#[serde(deserialize_with = "deserialize_h256")]
	pub hash: H256,
	/// The size of the block.
	pub size: u32,
	/// The version of the block.
	pub version: u32,
	/// The hash of the previous block in the blockchain.
	#[serde(rename = "previousblockhash")]
	#[serde(serialize_with = "serialize_h256")]
	#[serde(deserialize_with = "deserialize_h256")]
	pub prev_block_hash: H256,
	/// The hash of the Merkle root of all transactions in the block.
	#[serde(rename = "merkleroot")]
	#[serde(serialize_with = "serialize_h256")]
	#[serde(deserialize_with = "deserialize_h256")]
	pub merkle_root_hash: H256,
	/// The block timestamp in milliseconds since the Unix epoch.
	pub time: u64,
	/// The index of the block.
	pub index: u32,
	/// The index of the primary node that produced the block.
	pub primary: Option<u32>,
	/// The address of the next consensus node.
	#[serde(rename = "nextconsensus")]
	pub next_consensus: String,
	/// The list of witnesses for the block.
	pub witnesses: Option<Vec<W>>,
	/// The list of transactions in the block.
	#[serde(rename = "tx")]
	pub transactions: Option<Vec<TX>>,
	/// The number of confirmations for the block.
	pub confirmations: u32,
	/// The hash of the next block in the blockchain.
	#[serde(default, rename = "nextblockhash")]
	#[serde(serialize_with = "serialize_h256_option")]
	#[serde(deserialize_with = "deserialize_h256_option")]
	pub next_block_hash: Option<H256>,
}

// A missing list describes a header. Treating it as a wildcard would
// make different transaction lists equal to the same intermediate header.
impl<TX: PartialEq, W> PartialEq for Block<TX, W> {
	fn eq(&self, other: &Self) -> bool {
		self.hash == other.hash && self.transactions == other.transactions
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	#[test]
	fn optional_successor_and_millisecond_time_at_chain_tip() {
		type Header = Block<H256, serde_json::Value>;
		let hash = H256::repeat_byte(0x8a);
		let mut wire = json!({"hash":hash,"size":100,"version":0,"previousblockhash":H256::zero(),
			"merkleroot":H256::zero(),"time":1_700_000_000_123_u64,"index":55,
			"nextconsensus":"validator","confirmations":1});
		let header: Header = serde_json::from_value(wire.clone()).unwrap();
		assert_eq!(header.next_block_hash, None);
		assert_eq!(header.time, 1_700_000_000_123);
		wire["nextblockhash"] = json!(null);
		assert_eq!(header, serde_json::from_value::<Header>(wire.clone()).unwrap());
		let mut full = header.clone();
		full.transactions = Some(vec![]);
		assert_ne!(full, header);
		let mut different = full.clone();
		different.transactions = Some(vec![hash]);
		assert_ne!(different, header);
		assert_ne!(different, full);
		wire["nextblockhash"] = json!("bad");
		assert!(serde_json::from_value::<Header>(wire).is_err());
	}
}
