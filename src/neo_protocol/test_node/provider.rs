use primitive_types::{H160, H256};
use serde_json::Value;

use super::{TestBlock, TestNode, TestNodeError, TestTransaction};

/// Mock RPC provider trait for compatibility with existing code
#[async_trait::async_trait]
pub trait MockRPCProvider: Send + Sync {
	async fn get_block_count(&self) -> Result<u32, TestNodeError>;
	async fn get_best_block_hash(&self) -> Result<H256, TestNodeError>;
	async fn get_block_by_index(&self, index: u32) -> Result<Option<TestBlock>, TestNodeError>;
	async fn get_block_by_hash(&self, hash: H256) -> Result<Option<TestBlock>, TestNodeError>;
	async fn get_transaction(&self, hash: H256) -> Result<Option<TestTransaction>, TestNodeError>;
	async fn invoke_contract(
		&self,
		contract_hash: &H160,
		method: &str,
		params: &[Value],
	) -> Result<Value, TestNodeError>;
	async fn send_raw_transaction(&self, tx: &[u8]) -> Result<H256, TestNodeError>;
}

#[async_trait::async_trait]
impl MockRPCProvider for TestNode {
	async fn get_block_count(&self) -> Result<u32, TestNodeError> {
		Self::get_block_count(self).await
	}

	async fn get_best_block_hash(&self) -> Result<H256, TestNodeError> {
		Self::get_best_block_hash(self).await
	}

	async fn get_block_by_index(&self, index: u32) -> Result<Option<TestBlock>, TestNodeError> {
		Self::get_block_by_index(self, index).await
	}

	async fn get_block_by_hash(&self, hash: H256) -> Result<Option<TestBlock>, TestNodeError> {
		Self::get_block_by_hash(self, hash).await
	}

	async fn get_transaction(&self, hash: H256) -> Result<Option<TestTransaction>, TestNodeError> {
		Self::get_transaction(self, hash).await
	}

	async fn invoke_contract(
		&self,
		_contract_hash: &H160,
		_method: &str,
		_params: &[Value],
	) -> Result<Value, TestNodeError> {
		// Simulates contract execution with configurable behavior.
		// Currently returns a default HALT state with fixed gas consumption.
		Ok(serde_json::json!({
			"state": "HALT",
			"gas_consumed": 1000000,
			"stack": [],
			"events": []
		}))
	}

	async fn send_raw_transaction(&self, tx: &[u8]) -> Result<H256, TestNodeError> {
		use neo3_codec::{MemoryReader, Serializable};
		use neo3_protocol::payloads::Transaction;

		let mut reader = MemoryReader::new(tx);
		match <Transaction as Serializable>::deserialize(&mut reader) {
			Ok(payload) if reader.remaining() == 0 => {
				let hash =
					payload.try_hash().map_err(|e| TestNodeError::ParseError(e.to_string()))?;
				Ok(crate::neo_types::h256_from_uint256(&hash))
			},
			Err(err) if self.config.strict_validation => {
				Err(TestNodeError::ParseError(err.to_string()))
			},
			Ok(_) if self.config.strict_validation => {
				Err(TestNodeError::ParseError("Trailing transaction bytes".into()))
			},
			_ => {
				// Permissive mode accepts opaque test fixtures. Keep their identifiers
				// stable across retries without pretending they are signed transactions.
				let mut digest = neo3_cryptography::Crypto::sha256(tx);
				digest.reverse();
				Ok(H256(digest))
			},
		}
	}
}
