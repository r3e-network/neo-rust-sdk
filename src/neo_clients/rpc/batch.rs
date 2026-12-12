use super::{BatchResults, BlockId, JsonRpcProvider, RpcClient, check_batch, check_batch_size};
use crate::{
	neo_clients::ProviderError,
	neo_protocol::{NeoBlock, RpcHash},
};
use primitive_types::H256;
use serde::{Serialize, de::DeserializeOwned};
use std::fmt::Debug;

impl<P: JsonRpcProvider> RpcClient<P> {
	/// Send up to [`MAX_RPC_BATCH_SIZE`](super::MAX_RPC_BATCH_SIZE) independent calls
	/// in one HTTP POST. An empty input makes no request. Use `serde_json::Value`
	/// for calls with different parameter or result types.
	///
	/// Results follow input order. Each entry can contain a node or decoding error.
	/// Transport failures and missing, duplicate or unexpected IDs fail the whole
	/// batch. The response size limit applies to the entire array. Execution order
	/// and atomicity are not guaranteed. The SDK never retries or splits a batch.
	///
	/// ```no_run
	/// use neo3::neo_clients::{HttpProvider, ProviderError, RpcClient};
	/// # async fn heights(client: &RpcClient<HttpProvider>) -> Result<(), ProviderError> {
	/// let calls = [("getblockcount", ()), ("getblockheadercount", ())];
	/// for ((method, _), result) in calls.iter().zip(client.request_batch::<_, u32>(&calls).await?) {
	///     println!("{method} returned {}", result?);
	/// }
	/// # Ok(()) }
	/// ```
	pub async fn request_batch<T, R>(
		&self,
		calls: &[(&str, T)],
	) -> Result<BatchResults<R>, ProviderError>
	where
		T: Debug + Serialize + Send + Sync,
		R: DeserializeOwned + Send,
	{
		check_batch(calls)?;
		if calls.is_empty() {
			return Ok(Vec::new());
		}
		let results = self.as_ref().fetch_batch(calls).await?;
		if results.len() != calls.len() {
			return Err(ProviderError::ParseError(format!(
				"Expected {} RPC batch results, received {}",
				calls.len(),
				results.len()
			)));
		}
		Ok(results)
	}

	/// Read blocks (`full = true`) or headers (`false`) by index or hash in one
	/// [batch](Self::request_batch). Each result is checked against its lookup.
	/// Full blocks also require a transaction list with a valid Merkle root.
	pub async fn get_blocks_batch(
		&self,
		ids: &[BlockId],
		full: bool,
	) -> Result<BatchResults<NeoBlock>, ProviderError> {
		check_batch_size(ids.len())?;
		let method = if full { "getblock" } else { "getblockheader" };
		let calls: Vec<_> = ids.iter().map(|&id| (method, (id, 1u32))).collect();
		let rows = self.request_batch(&calls).await?;
		Ok(rows
			.into_iter()
			.zip(ids)
			.map(|(row, &id)| row.and_then(|block| Self::checked_block(id, full, block)))
			.collect())
	}

	/// Read block hashes in input order, preserving repeated indices.
	pub async fn get_block_hashes_batch(
		&self,
		indices: &[u32],
	) -> Result<BatchResults<H256>, ProviderError> {
		check_batch_size(indices.len())?;
		let calls: Vec<_> = indices.iter().map(|&index| ("getblockhash", [index])).collect();
		let rows = self.request_batch::<_, RpcHash>(&calls).await?;
		Ok(rows.into_iter().map(|row| row.map(|hash| hash.0)).collect())
	}
}
