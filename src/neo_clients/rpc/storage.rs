//! Resumable contract storage scans.
use super::{RpcClient, rpc_client::encode_hex_parameter_as_base64};
use crate::{
	neo_clients::{JsonRpcProvider, ProviderError},
	neo_protocol::FindStorageResult,
	neo_types::ScriptHashExtension,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use primitive_types::H160;
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Target {
	Hash(String),
	Id(i64),
}

/// A lazy `findstorage` scan. The node's continuation index is committed only
/// after a complete, valid page. Dropping a pending request or receiving an
/// error leaves the same page available for retry.
///
/// This scans live storage. A node can report different contents between
/// requests if a block changes the contract's state.
#[derive(Debug)]
pub struct StorageCursor<'a, P> {
	client: &'a RpcClient<P>,
	target: Target,
	prefix: String,
	next: Option<u64>,
}

impl<P: JsonRpcProvider> RpcClient<P> {
	/// Prepare a storage scan by contract hash. The hexadecimal prefix is
	/// encoded once. No request is sent until the first `next_page`.
	///
	/// ```no_run
	/// # use neo3::neo_clients::{HttpProvider, RpcClient, ProviderError};
	/// # use neo3::ScriptHash;
	/// # async fn scan(client: &RpcClient<HttpProvider>, contract: ScriptHash) -> Result<(), ProviderError> {
	/// let mut cursor = client.storage_cursor(contract, "0x01", 0)?;
	/// while let Some(page) = cursor.next_page().await? {
	///     for item in page.results {
	///         println!("{}", item.key);
	///     }
	/// }
	/// # Ok(())
	/// # }
	/// ```
	pub fn storage_cursor(
		&self,
		hash: H160,
		prefix_hex: &str,
		start: u64,
	) -> Result<StorageCursor<'_, P>, ProviderError> {
		StorageCursor::new(self, Target::Hash(hash.to_hex()), prefix_hex, start)
	}

	/// Prepare a storage scan by numeric contract ID, including negative native IDs.
	pub fn storage_cursor_by_id(
		&self,
		id: i64,
		prefix_hex: &str,
		start: u64,
	) -> Result<StorageCursor<'_, P>, ProviderError> {
		StorageCursor::new(self, Target::Id(id), prefix_hex, start)
	}
}

impl<'a, P: JsonRpcProvider> StorageCursor<'a, P> {
	fn new(
		client: &'a RpcClient<P>,
		target: Target,
		prefix_hex: &str,
		start: u64,
	) -> Result<Self, ProviderError> {
		Ok(Self {
			client,
			target,
			prefix: encode_hex_parameter_as_base64(prefix_hex, "storage prefix")?,
			next: Some(start),
		})
	}

	/// Index to use for resuming the scan, or `None` after the last page.
	pub fn next_index(&self) -> Option<u64> {
		self.next
	}

	/// Fetch a single page, including empty pages. After the final page this
	/// returns `Ok(None)` immediately without contacting the node.
	pub async fn next_page(&mut self) -> Result<Option<FindStorageResult>, ProviderError> {
		let Some(start) = self.next else { return Ok(None) };
		let page = self.fetch_page(start).await?;
		self.next = page.truncated.then_some(page.next);
		Ok(Some(page))
	}

	pub(super) async fn fetch_page(&self, start: u64) -> Result<FindStorageResult, ProviderError> {
		let page: FindStorageResult =
			self.client.request("findstorage", (&self.target, &self.prefix, start)).await?;
		if page.truncated && page.next <= start {
			return Err(ProviderError::ParseError(format!(
				"findstorage continuation index {} must advance past {start}",
				page.next
			)));
		}
		let mut scratch = Vec::new();
		for (offset, entry) in page.results.iter().enumerate() {
			validate_base64(&entry.key, "key", &mut scratch)
				.and_then(|()| validate_base64(&entry.value, "value", &mut scratch))
				.map_err(|err| {
					ProviderError::ParseError(format!(
						"Invalid findstorage result at start {start}, entry {offset}: {err}"
					))
				})?;
		}
		Ok(page)
	}
}

fn validate_base64(text: &str, field: &str, scratch: &mut Vec<u8>) -> Result<(), ProviderError> {
	scratch.clear();
	STANDARD
		.decode_vec(text, scratch)
		.map_err(|err| ProviderError::ParseError(format!("Invalid Base64 {field}: {err}")))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{APITrait, MockProvider};
	use serde_json::json;

	#[tokio::test]
	async fn storage_cursor_resumes_at_the_wire_index_and_stops_after_the_last_page() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H160::repeat_byte(0xab);
		let mut cursor = client.storage_cursor(hash, "0X00ff", 7).unwrap();
		assert_eq!(cursor.next_index(), Some(7));
		assert!(provider.take_requests().is_empty());
		let first = json!([hex::encode(hash), "AP8=", 7]);
		let last = json!([hex::encode(hash), "AP8=", 99]);
		provider.push_result_with_params(
			"findstorage",
			first.clone(),
			json!({
				"truncated":true,"next":99,"results":[{"key":"AP8=","value":""}]
			}),
		);
		provider.push_result_with_params(
			"findstorage",
			last.clone(),
			json!({"truncated":false,"results":[]}),
		);
		assert_eq!(cursor.next_page().await.unwrap().unwrap().results.len(), 1);
		assert_eq!(cursor.next_index(), Some(99));
		assert!(cursor.next_page().await.unwrap().unwrap().results.is_empty());
		assert_eq!(cursor.next_index(), None);
		assert!(cursor.next_page().await.unwrap().is_none());
		provider.assert_request("findstorage", first).unwrap();
		provider.assert_request("findstorage", last).unwrap();
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn storage_cursor_retries_invalid_or_failed_pages_without_skipping_entries() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut cursor = client.storage_cursor_by_id(-5, "", 40).unwrap();
		assert!(cursor.next_page().await.is_err());
		assert_eq!(cursor.next_index(), Some(40));
		provider.push_result("findstorage", json!({"truncated":true,"next":40,"results":[]}));
		assert!(cursor.next_page().await.is_err());
		assert_eq!(cursor.next_index(), Some(40));
		provider.push_result(
			"findstorage",
			json!({"truncated":false,"results":[{"key":"AA==","value":"AA=="}]}),
		);
		assert_eq!(
			cursor.next_page().await.unwrap().unwrap().results[0].value_bytes().unwrap(),
			[0]
		);
		for _ in 0..3 {
			provider.assert_request("findstorage", json!([-5, "", 40])).unwrap();
		}
	}

	#[tokio::test]
	async fn storage_rpc_checks_hex_inputs_and_binary_results() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		for invalid in ["0x0Xff", "0x0xff", "0xf", "gg"] {
			assert!(client.storage_cursor_by_id(-1, invalid, 0).is_err(), "{invalid}");
			assert!(client.get_storage(H160::zero(), invalid).await.is_err());
		}
		assert!(provider.take_requests().is_empty());
		provider.push_result("getstorage", json!("not base64"));
		assert!(client.get_storage(H160::zero(), "0X01").await.is_err());
		provider.assert_request("getstorage", json!(["00".repeat(20), "AQ=="])).unwrap();
		provider.push_result("getstorage", json!(""));
		assert_eq!(client.get_storage(H160::zero(), "").await.unwrap(), "");
	}
}
