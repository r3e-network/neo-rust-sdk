use super::{
	HttpProvider, HttpReply, JsonRpcError, ProviderError, Request, Response, attach_retry_after,
};
use crate::neo_clients::{BatchResults, check_batch};
use serde::{
	Deserialize, Serialize, Serializer,
	de::{self, DeserializeOwned, SeqAccess, Visitor},
	ser::SerializeSeq,
};
use serde_json::value::RawValue;
use std::fmt;

struct Payload<'a, T> {
	first: u64,
	calls: &'a [(&'a str, T)],
}

impl<T: Serialize> Serialize for Payload<'_, T> {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		let mut seq = serializer.serialize_seq(Some(self.calls.len()))?;
		for (offset, (method, params)) in self.calls.iter().enumerate() {
			let id = self.first + offset as u64;
			// Borrowing a zero-sized parameter would stop Request from omitting it.
			if size_of::<T>() == 0 {
				seq.serialize_element(&Request::new(id, method, ()))?;
			} else {
				seq.serialize_element(&Request::new(id, method, params))?;
			}
		}
		seq.end()
	}
}

impl HttpProvider {
	pub(super) async fn send_batch<T: Serialize + Sync, R: DeserializeOwned>(
		&self,
		calls: &[(&str, T)],
	) -> Result<BatchResults<R>, ProviderError> {
		check_batch(calls)?;
		if calls.is_empty() {
			return Ok(Vec::new());
		}
		let first = self.reserve_ids(calls.len() as u64)?;
		let reply = self.post(&Payload { first, calls }).await?;
		Batch { first, count: calls.len() }.decode(reply)
	}
}

struct Batch {
	first: u64,
	count: usize,
}

// A server that cannot process the batch may return one error with a null ID.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rejection<'a> {
	jsonrpc: &'a str,
	#[serde(rename = "id")]
	_id: (),
	error: JsonRpcError,
}

impl Batch {
	fn decode<R: DeserializeOwned>(
		self,
		reply: HttpReply,
	) -> Result<BatchResults<R>, ProviderError> {
		let HttpReply { body, status_error, retry_after } = reply;
		if body.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
			&& let Ok(Rejection { jsonrpc: "2.0", mut error, .. }) = serde_json::from_slice(&body)
		{
			attach_retry_after(&mut error, retry_after);
			return Err(ProviderError::JsonRpcError(error));
		}
		if let Some(error) = status_error {
			return Err(ProviderError::HTTPError(error.into()));
		}

		let mut de = serde_json::Deserializer::from_slice(&body);
		let entries = serde::Deserializer::deserialize_seq(&mut de, self)?;
		de.end()?;
		Ok(entries
			.into_iter()
			.map(|entry| match entry {
				Ok(raw) => serde_json::from_str(raw.get()).map_err(ProviderError::SerdeJson),
				Err(mut error) => {
					attach_retry_after(&mut error, retry_after);
					Err(ProviderError::JsonRpcError(error))
				},
			})
			.collect())
	}
}

// Bound allocation by the request count. Validate the entire envelope before
// running any caller-provided result deserializer.
impl<'de> Visitor<'de> for Batch {
	type Value = Vec<Result<&'de RawValue, JsonRpcError>>;

	fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "an array of {} JSON-RPC responses", self.count)
	}

	fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
		let mut slots = vec![None; self.count];
		while let Some(response) = seq.next_element::<Response<'de>>()? {
			let (id, entry) = match response {
				Response::Success { id, result } => (id, Ok(result)),
				Response::Error { id, error } => (id, Err(error)),
				Response::Notification { .. } => {
					return Err(de::Error::custom("notification in RPC batch"));
				},
			};
			let slot = id
				.checked_sub(self.first)
				.and_then(|offset| usize::try_from(offset).ok())
				.and_then(|offset| slots.get_mut(offset))
				.ok_or_else(|| {
					de::Error::custom(format!("unexpected RPC batch response ID {id}"))
				})?;
			if slot.replace(entry).is_some() {
				return Err(de::Error::custom(format!("duplicate RPC batch response ID {id}")));
			}
		}
		slots
			.into_iter()
			.enumerate()
			.map(|(offset, slot)| {
				slot.ok_or_else(|| {
					de::Error::custom(format!(
						"missing RPC batch response ID {}",
						self.first + offset as u64
					))
				})
			})
			.collect()
	}
}

#[cfg(test)]
mod tests {
	use super::super::tests::provider_returning_status;
	use super::*;
	use crate::neo_clients::{
		BlockId, HttpRateLimitRetryPolicy, JsonRpcProvider, MAX_RPC_BATCH_SIZE, MockProvider,
		RetryClient, RpcClient, RwClient,
	};
	use primitive_types::H256;
	use serde_json::{Value, json};
	use std::{sync::atomic::Ordering, time::Duration};

	fn decode(text: &str) -> Result<BatchResults<Value>, ProviderError> {
		Batch { first: 7, count: 1 }.decode(HttpReply {
			body: text.as_bytes().to_vec(),
			status_error: None,
			retry_after: None,
		})
	}

	#[test]
	fn batch_requires_exact_response_coverage() {
		let ok = r#"{"jsonrpc":"2.0","id":7,"result":null}"#;
		let good = format!("[{ok}]");
		assert_eq!(decode(&good).unwrap().remove(0).unwrap(), Value::Null);
		for bad in [
			"[]",
			ok,
			&format!("[{ok},{ok}]"),
			&format!("{good} []"),
			&good.replace('7', "6"),
			&good.replace('7', "8"),
			&good.replace('7', "null"),
			&good.replace('7', r#""7""#),
			&good.replace('7', r#"7,"id":7"#),
			r#"[{"jsonrpc":"2.0","id":null,"error":{"code":1,"message":"x"}}]"#,
			r#"[{"jsonrpc":"2.0","method":"event","params":[] }]"#,
			r#"{"jsonrpc":"2.0","id":0,"error":{"code":1,"message":"x"}}"#,
			r#"{"jsonrpc":"2.0","error":{"code":1,"message":"x"}}"#,
			r#"{"jsonrpc":"2.0","id":null,"result":1,"error":{"code":1,"message":"x"}}"#,
		] {
			assert!(matches!(decode(bad), Err(ProviderError::SerdeJson(_))), "{bad}");
		}
	}

	#[test]
	fn batch_serialization_and_shared_id_ranges() {
		let provider = HttpProvider::default();
		let other = provider.clone();
		assert_eq!(provider.reserve_ids(1).unwrap(), 1);
		let first = other.reserve_ids(2).unwrap();
		assert_eq!(provider.reserve_ids(1).unwrap(), 4);
		let hash = H256::repeat_byte(0xab);
		let calls = [("getblock", (BlockId::Index(3), 1)), ("getblockheader", (hash.into(), 1))];
		assert_eq!(
			serde_json::to_value(Payload { first, calls: &calls }).unwrap(),
			json!([
				{"jsonrpc":"2.0","id":2,"method":"getblock","params":[3,1]},
				{"jsonrpc":"2.0","id":3,"method":"getblockheader","params":["ab".repeat(32),1]}
			])
		);
		assert_eq!(
			serde_json::to_value(Payload { first: 4, calls: &[("getblockcount", ())] }).unwrap(),
			json!([
				{"jsonrpc":"2.0","id":4,"method":"getblockcount"}
			])
		);
		provider.id.store(u64::MAX - 1, Ordering::Relaxed);
		assert!(other.reserve_ids(2).is_err());
		assert_eq!(provider.reserve_ids(1).unwrap(), u64::MAX - 1);
		assert!(provider.reserve_ids(1).is_err());
	}

	#[tokio::test]
	async fn batch_keeps_individual_failures_and_duplicate_lookups_in_order() {
		let hash = H256::repeat_byte(0x12);
		let body = json!([
			{"jsonrpc":"2.0","id":3,"error":{"code":-100,"message":"unknown block"}},
			{"jsonrpc":"2.0","id":2,"result":"bad hash"},
			{"jsonrpc":"2.0","id":4,"result":hash},
			{"jsonrpc":"2.0","id":1,"result":hash}
		]);
		let provider =
			provider_returning_status("200 OK\r\nRetry-After: 2", &body.to_string()).await;
		let rw = RwClient::new(provider, HttpProvider::default());
		let rows = RpcClient::new(rw).get_block_hashes_batch(&[5, 6, 7, 5]).await.unwrap();
		assert_eq!(rows[0].as_ref().unwrap(), &hash);
		assert!(matches!(rows[1], Err(ProviderError::SerdeJson(_))));
		let Err(ProviderError::JsonRpcError(error)) = &rows[2] else { panic!() };
		assert_eq!(error.retry_after(), Some(Duration::from_secs(2)));
		assert_eq!(rows[3].as_ref().unwrap(), &hash);
	}

	#[tokio::test]
	async fn batch_headers_match_requested_indices_and_hashes() {
		let hash = H256::repeat_byte(0x34);
		let body = json!([
			{"jsonrpc":"2.0","id":2,"result":{"index":4,"hash":hash,"size":123,"version":0,
				"previousblockhash":hash,"merkleroot":hash,"time":1000,"nonce":"0","nextconsensus":"test","confirmations":1}},
			{"jsonrpc":"2.0","id":1,"result":{"index":3,"hash":hash,"size":123,"version":0,
				"previousblockhash":hash,"merkleroot":hash,"time":1000,"nonce":"0","nextconsensus":"test","confirmations":1}},
			{"jsonrpc":"2.0","id":3,"result":{"index":5,"hash":hash,"size":123,"version":0,
				"previousblockhash":hash,"merkleroot":hash,"time":1000,"nonce":"0","nextconsensus":"test","confirmations":1}}
		]);
		let client = RpcClient::new(provider_returning_status("200 OK", &body.to_string()).await);
		let rows = client
			.get_blocks_batch(&[4.into(), hash.into(), H256::zero().into()], false)
			.await
			.unwrap();
		assert!(matches!(rows[0], Err(ProviderError::ParseError(_))));
		assert_eq!(rows[1].as_ref().unwrap().index, 4);
		assert!(matches!(rows[2], Err(ProviderError::ParseError(_))));
	}

	#[tokio::test]
	async fn batch_rejections_retain_backoff_and_are_never_replayed() {
		let body = r#" {"jsonrpc":"2.0","id":null,"error":{"code":429,"message":"rate limited"}}"#;
		let provider =
			provider_returning_status("429 Too Many Requests\r\nRetry-After: 3", body).await;
		let retry = RetryClient::new(provider.clone(), Box::new(HttpRateLimitRetryPolicy), 3, 1);
		let err = RpcClient::new(retry).get_block_hashes_batch(&[1, 2]).await.unwrap_err();
		let ProviderError::JsonRpcError(error) = err else { panic!("{err}") };
		assert_eq!(error.retry_after(), Some(Duration::from_secs(3)));
		assert_eq!(provider.id.load(Ordering::Relaxed), 3);
		let provider =
			provider_returning_status("503 Service Unavailable", "temporarily down").await;
		assert!(matches!(
			provider.fetch_batch::<_, Value>(&[("a", ())]).await,
			Err(ProviderError::HTTPError(_))
		));
	}

	#[tokio::test]
	async fn batch_local_errors_and_empty_inputs_do_not_dispatch() {
		let mock = MockProvider::new();
		let client = RpcClient::new(mock.clone());
		assert!(client.get_block_hashes_batch(&[]).await.unwrap().is_empty());
		assert!(matches!(
			client.get_block_hashes_batch(&[1]).await,
			Err(ProviderError::UnsupportedRPC)
		));
		assert!(matches!(
			client.get_block_hashes_batch(&[0; MAX_RPC_BATCH_SIZE + 1]).await,
			Err(ProviderError::ParseError(_))
		));
		let rw = RwClient::new(mock.clone(), mock.clone());
		for calls in [[("getblockcount", ()), ("submitblock", ())], [("ok", ()), (" ", ())]] {
			assert!(matches!(
				rw.fetch_batch::<_, Value>(&calls).await,
				Err(ProviderError::ParseError(_))
			));
		}
		assert!(mock.take_requests().is_empty());
	}
}
