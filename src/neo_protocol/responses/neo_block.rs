use super::{deserialize_rpc_hash, optional_rpc_hash};
use crate::neo_protocol::{NeoWitness, RTransaction};
use primitive_types::H256;
use serde::{Deserialize, Serialize};
use std::num::ParseIntError;

// The payload decoder performs these checks for binary blocks. JSON carries
// hashes in display order, so convert each leaf to wire order before hashing.
pub(crate) fn transaction_merkle_root(
	mut hashes: impl ExactSizeIterator<Item = H256>,
) -> Option<H256> {
	use crate::neo_types::{h256_from_uint256, uint256_from_h256};
	match hashes.len() {
		0 => return Some(H256::zero()),
		1 => return hashes.next(),
		size if size > u16::MAX as usize => return None,
		_ => {},
	}
	let mut seen = std::collections::HashSet::with_capacity(hashes.len());
	let mut leaves = Vec::with_capacity(hashes.len());
	for hash in hashes {
		if !seen.insert(hash) {
			return None;
		}
		leaves.push(uint256_from_h256(&hash));
	}
	neo3_cryptography::MerkleTree::compute_root(&leaves)
		.as_ref()
		.map(h256_from_uint256)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct NeoBlock {
	// Transaction, TransactionResult
	#[serde(deserialize_with = "deserialize_rpc_hash")]
	pub hash: H256,
	pub size: i32,
	pub version: i32,
	#[serde(deserialize_with = "deserialize_rpc_hash")]
	#[serde(rename = "previousblockhash")]
	pub prev_block_hash: H256,
	#[serde(deserialize_with = "deserialize_rpc_hash")]
	#[serde(rename = "merkleroot")]
	pub merkle_root_hash: H256,
	pub time: u64,
	pub nonce: String,
	pub index: u32,
	pub primary: Option<i32>,
	#[serde(rename = "nextconsensus")]
	pub next_consensus: String,
	pub witnesses: Option<Vec<NeoWitness>>,
	/// Absent on headers. A full block without transactions has an empty list.
	#[serde(rename = "tx", default)]
	pub transactions: Option<Vec<RTransaction>>,
	pub confirmations: i32,
	#[serde(deserialize_with = "optional_rpc_hash")]
	#[serde(rename = "nextblockhash", default)]
	pub next_block_hash: Option<H256>,
}

impl NeoBlock {
	/// Check the ordered transaction IDs against this block's Merkle root.
	///
	/// A header without transactions, a repeated ID or a mismatched root returns
	/// `false`. This does not recompute transaction IDs from JSON or verify consensus.
	pub fn verify_merkle_root(&self) -> bool {
		self.transactions.as_ref().is_some_and(|txs| {
			transaction_merkle_root(txs.iter().map(|tx| tx.hash)) == Some(self.merkle_root_hash)
		})
	}

	// Method to convert nonce from hexadecimal string to u64
	pub fn get_nonce_as_u64(&self) -> Result<u64, ParseIntError> {
		let hex_str = self
			.nonce
			.strip_prefix("0x")
			.or_else(|| self.nonce.strip_prefix("0X"))
			.unwrap_or(&self.nonce);
		u64::from_str_radix(hex_str, 16)
	}
}

impl std::hash::Hash for NeoBlock {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		self.hash.hash(state);
		self.size.hash(state);
		self.version.hash(state);
		self.prev_block_hash.hash(state);
		self.merkle_root_hash.hash(state);
		self.time.hash(state);
		self.nonce.hash(state);
		self.index.hash(state);
		self.primary.hash(state);
		self.next_consensus.hash(state);
		self.witnesses.hash(state);
		// Skip transactions as RTransaction doesn't implement Hash
		self.confirmations.hash(state);
		self.next_block_hash.hash(state);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn neo_block_deserializes_chain_tip_without_next_block_hash() {
		let json = serde_json::json!({
			"hash": "0x0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20",
			"size": 120,
			"version": 0,
			"previousblockhash": "0x0000000000000000000000000000000000000000000000000000000000000000",
			"merkleroot": "0x0000000000000000000000000000000000000000000000000000000000000000",
			"time": 1_700_000_000_000_u64,
			"nonce": "0x0000000000000001",
			"index": 42,
			"primary": 0,
			"nextconsensus": "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
			"witnesses": [],
			"confirmations": 1
		});
		for key in ["hash", "previousblockhash", "merkleroot", "nextblockhash"] {
			for invalid in ["", "0x12", &format!("0x0x{}", "00".repeat(32))] {
				let mut bad = json.clone();
				bad[key] = serde_json::json!(invalid);
				assert!(serde_json::from_value::<NeoBlock>(bad).is_err(), "{key} {invalid}");
			}
		}
		let block: NeoBlock = serde_json::from_value(json).unwrap();
		assert!(!block.verify_merkle_root());
		assert_eq!(block.index, 42);
		assert_eq!(block.next_block_hash, None);
	}
}
