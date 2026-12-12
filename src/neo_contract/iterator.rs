use std::{fmt, sync::Arc};

use crate::neo_types::StackItem;
use crate::{
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_contract::ContractError,
};

pub(super) fn checked_iterator_batch_size(size: usize) -> Result<i32, ContractError> {
	i32::try_from(size).ok().filter(|count| *count > 0).ok_or_else(|| {
		ContractError::InvalidArgError(format!(
			"Iterator batch size must be between 1 and {}",
			i32::MAX
		))
	})
}

// Only known read-only queries can replay a bare interop object.
// Opening the iterator and expanding it are lazy so zero limits and invalid
// batch sizes never send a request. Traversal errors never trigger replay.
pub(super) async fn collect_read_only_prefix<'a, T, P: JsonRpcProvider + 'a>(
	limit: usize,
	batch_size: usize,
	open: impl Future<Output = Result<NeoIterator<'a, T, P>, ContractError>>,
	expand: impl AsyncFnOnce(usize) -> Result<Vec<T>, ContractError>,
) -> Result<Vec<T>, ContractError> {
	if limit == 0 {
		return Ok(Vec::new());
	}
	checked_iterator_batch_size(batch_size)?;
	match open.await {
		Ok(iter) => iter.collect_up_to(limit, batch_size).await,
		Err(ContractError::IteratorUnavailable) => expand(limit).await,
		Err(error) => Err(error),
	}
}

struct Session<'a, P: JsonRpcProvider> {
	id: String,
	iterator: String,
	provider: Option<&'a RpcClient<P>>,
}

#[derive(Default, PartialEq)]
enum Position {
	#[default]
	Ready,
	// The node may have advanced while a response was lost or being mapped.
	Uncertain,
	Exhausted,
	Closed,
}

#[derive(Default)]
struct Traversal {
	buffer: std::vec::IntoIter<StackItem>,
	position: Position,
}

/// A contract iterator backed by local items, an RPC session, or both.
/// Buffered items are returned before any traversal request. An inline
/// response marked truncated cannot be read past its available values.
///
/// Use [Self::collect_up_to] or [Self::collect_all] to close the session after
/// collecting. For manual traversal, call [Self::terminate_session] when done.
/// To keep the handle across timeouts, use [Self::collect_up_to_ref].
/// Dropping an iterator cannot perform async cleanup.
pub struct NeoIterator<'a, T, P: JsonRpcProvider> {
	session: Option<Session<'a, P>>,
	truncated: bool,
	mapper: Arc<dyn Fn(StackItem) -> Result<T, ContractError> + Send + Sync>,
	state: futures_util::lock::Mutex<Traversal>,
}

impl<T, P: JsonRpcProvider> fmt::Debug for NeoIterator<'_, T, P> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("NeoIterator")
			.field("has_session", &self.session.is_some())
			.field("truncated", &self.truncated)
			.finish_non_exhaustive()
	}
}

impl<'a, T, P: JsonRpcProvider> NeoIterator<'a, T, P> {
	pub fn new(
		session_id: String,
		iterator_id: String,
		mapper: Arc<dyn Fn(StackItem) -> Result<T, ContractError> + Send + Sync>,
		provider: Option<&'a RpcClient<P>>,
	) -> Self {
		Self {
			session: Some(Session { id: session_id, iterator: iterator_id, provider }),
			truncated: false,
			mapper,
			state: Default::default(),
		}
	}

	pub(super) async fn from_invocation(
		mut output: crate::neo_types::InvocationResult,
		validation: Result<(), ContractError>,
		mapper: Arc<dyn Fn(StackItem) -> Result<T, ContractError> + Send + Sync>,
		provider: &'a RpcClient<P>,
	) -> Result<Self, ContractError> {
		let opened = (|| {
			validation?;
			let [item] = output.stack.as_slice() else {
				return Err(ContractError::InvalidResponse(format!(
					"Expected one iterator, received {} stack items",
					output.stack.len()
				)));
			};
			if !matches!(item, StackItem::Interop(_) | StackItem::Iterator(_)) {
				return Err(ContractError::UnexpectedReturnType(
					"Expected InteropInterface".into(),
				));
			}
			let session = output.result.session.as_deref().filter(|id| !id.trim().is_empty());
			let expansion = output.iterator_expansions.remove(&0);
			let id = output.iterator_ids.first_mut().and_then(Option::take);
			Self::from_response(session, id, expansion, mapper, provider)
		})();
		if opened.is_err() && provider.close_invocation_session(&mut output).await.is_err() {
			tracing::warn!("Failed to close invalid iterator session");
		}
		opened
	}

	fn from_response(
		session: Option<&str>,
		id: Option<String>,
		expansion: Option<crate::neo_types::IteratorExpansion>,
		mapper: Arc<dyn Fn(StackItem) -> Result<T, ContractError> + Send + Sync>,
		provider: &'a RpcClient<P>,
	) -> Result<Self, ContractError> {
		match (session, id, expansion) {
			(None, None, None) => Err(ContractError::IteratorUnavailable),
			(None, None, Some(values)) => Ok(Self::inline(values, mapper)),
			(Some(session), Some(id), prefix) if !id.trim().is_empty() => {
				let mut iter = Self::new(session.to_owned(), id, mapper, Some(provider));
				if let Some(prefix) = prefix {
					iter.state.get_mut().buffer = prefix.values.into_iter();
				}
				Ok(iter)
			},
			(None, Some(_), _) => Err(ContractError::InvalidResponse(
				"No session ID returned from iterator invocation".into(),
			)),
			_ => Err(ContractError::InvalidResponse(
				"Expected a session iterator ID or inline values".into(),
			)),
		}
	}

	pub(super) fn inline(
		expansion: crate::neo_types::IteratorExpansion,
		mapper: Arc<dyn Fn(StackItem) -> Result<T, ContractError> + Send + Sync>,
	) -> Self {
		Self {
			session: None,
			truncated: expansion.truncated,
			mapper,
			state: futures_util::lock::Mutex::new(Traversal {
				buffer: expansion.values.into_iter(),
				position: Position::Ready,
			}),
		}
	}

	/// Whether this iterator was opened with an RPC session.
	#[must_use]
	pub fn has_session(&self) -> bool {
		self.session.is_some()
	}

	/// Whether the node explicitly omitted results without a continuation.
	#[must_use]
	pub fn is_truncated(&self) -> bool {
		self.truncated
	}

	/// Read at most count items. A zero count never advances the iterator.
	/// A short batch may be the buffered prefix. Only an empty batch for
	/// a positive count means the iterator is exhausted.
	/// If the reply is lost, cancelled or cannot be mapped, the node may
	/// already have advanced. Close the session and restart the query if
	/// you need a complete result. Further positive reads fail until closed.
	pub async fn traverse(&self, count: i32) -> Result<Vec<T>, ContractError> {
		let count = u32::try_from(count).map_err(|_| {
			ContractError::InvalidArgError("Iterator traversal count must be non-negative".into())
		})?;
		if count == 0 {
			return Ok(Vec::new());
		}
		// Hold the lock while advancing either source. Do not consume buffered
		// items and issue a fallible RPC in the same read.
		let mut state = self.state.lock().await;
		match state.position {
			Position::Closed => {
				return Err(ContractError::InvalidStateError("Iterator session is closed".into()));
			},
			Position::Uncertain => {
				return Err(ContractError::InvalidStateError(
					"Iterator position is uncertain. Close the session and restart the query"
						.into(),
				));
			},
			Position::Exhausted => return Ok(Vec::new()),
			Position::Ready => {},
		}
		// Mark the cursor before a fallible operation. Cancellation drops
		// the lock guard but leaves the position uncertain.
		let items = if !state.buffer.as_slice().is_empty() {
			state.position = Position::Uncertain;
			state
				.buffer
				.by_ref()
				.take(count as usize)
				.map(|item| (self.mapper)(item))
				.collect::<Result<Vec<_>, _>>()?
		} else if let Some(session) = &self.session {
			let provider = session.provider.ok_or_else(|| {
				ContractError::ProviderNotSet("Provider is required for iterator traversal".into())
			})?;
			state.position = Position::Uncertain;
			provider
				.traverse_iterator_ref(&session.id, &session.iterator, count)
				.await?
				.into_iter()
				.map(|item| (self.mapper)(item))
				.collect::<Result<Vec<_>, _>>()?
		} else if self.truncated {
			return Err(ContractError::IteratorTruncated);
		} else {
			Vec::new()
		};
		state.position = if items.is_empty() { Position::Exhausted } else { Position::Ready };
		Ok(items)
	}

	/// Drain an iterator in batches and close its session. For large or
	/// unknown result sets, prefer [Self::collect_up_to] to bound memory use.
	pub async fn collect_all(self, batch_size: usize) -> Result<Vec<T>, ContractError> {
		self.collect_up_to(usize::MAX, batch_size).await
	}

	/// Collect at most max_items, requesting at most batch_size at a time.
	/// Requesting more than a truncated inline result contains returns an error.
	/// The session is closed on success or error. If both traversal and
	/// cleanup fail, the traversal error is returned.
	pub async fn collect_up_to(
		mut self,
		max_items: usize,
		batch_size: usize,
	) -> Result<Vec<T>, ContractError> {
		self.collect_up_to_ref(max_items, batch_size).await
	}

	/// Collect and close as in [Self::collect_up_to], borrowing the iterator.
	///
	/// If a timeout cancels the future or closing fails, the caller retains
	/// the iterator and can still await [Self::terminate_session]. Restart
	/// the query for a complete result after any interrupted traversal.
	pub async fn collect_up_to_ref(
		&mut self,
		max_items: usize,
		batch_size: usize,
	) -> Result<Vec<T>, ContractError> {
		let result = async {
			let batch_size = checked_iterator_batch_size(batch_size)? as usize;
			let mut items = Vec::new();
			while items.len() < max_items {
				let count = batch_size.min(max_items - items.len());
				let batch = self.traverse(count as i32).await?;
				if batch.is_empty() {
					break;
				}
				if items.is_empty() {
					items = batch;
				} else {
					items.extend(batch);
				}
			}
			Ok(items)
		}
		.await;

		match (result, self.terminate_session().await) {
			(Err(error), Err(cleanup)) => {
				tracing::warn!(error = %cleanup, "Failed to close iterator after traversal error");
				Err(error)
			},
			(Ok(_), Err(cleanup)) => Err(cleanup),
			(result, Ok(())) => result,
		}
	}

	/// Close the session once. A node rejection or RPC failure can be retried.
	pub async fn terminate_session(&self) -> Result<(), ContractError> {
		let mut state = self.state.lock().await;
		if state.position == Position::Closed {
			return Ok(());
		}
		if let Some(session) = &self.session {
			let provider = session.provider.ok_or_else(|| {
				ContractError::ProviderNotSet(
					"Provider is required for iterator session termination".into(),
				)
			})?;
			state.position = Position::Uncertain;
			if !provider.terminate_session(&session.id).await? {
				return Err(ContractError::InvalidResponse(
					"Node did not terminate the iterator session".into(),
				));
			}
		}
		state.position = Position::Closed;
		state.buffer = Default::default();
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::MockProvider;
	use serde_json::json;

	fn iterator(client: &RpcClient<MockProvider>) -> NeoIterator<'_, StackItem, MockProvider> {
		NeoIterator::new("session".into(), "iterator".into(), Arc::new(Ok), Some(client))
	}

	#[tokio::test]
	async fn cancelling_a_borrowed_collection_keeps_a_closable_handle() {
		#[derive(Debug)]
		struct Pending(MockProvider);
		#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
		#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
		impl JsonRpcProvider for Pending {
			type Error = crate::neo_clients::ProviderError;
			async fn fetch<A, R>(&self, method: &str, params: A) -> Result<R, Self::Error>
			where
				A: std::fmt::Debug + serde::Serialize + Send + Sync,
				R: serde::de::DeserializeOwned + Send,
			{
				if method == "traverseiterator" {
					return std::future::pending().await;
				}
				self.0.fetch(method, params).await
			}
		}
		let provider = MockProvider::new();
		provider.push_result("terminatesession", json!(true));
		let client = RpcClient::new(Pending(provider.clone()));
		let mut iter =
			NeoIterator::new("session".into(), "iterator".into(), Arc::new(Ok), Some(&client));
		let mut read = Box::pin(iter.collect_up_to_ref(2, 1));
		assert!(futures_util::poll!(&mut read).is_pending());
		drop(read);
		assert!(matches!(iter.traverse(1).await, Err(ContractError::InvalidStateError(_))));
		iter.terminate_session().await.unwrap();
		iter.terminate_session().await.unwrap();
		provider.assert_request("terminatesession", ["session"]).unwrap();
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn exhausted_session_does_not_repeat_remote_reads() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let iter = iterator(&client);
		provider.push_result("traverseiterator", json!([]));
		provider.push_result("terminatesession", json!(true));
		for _ in 0..3 {
			assert!(iter.traverse(1).await.unwrap().is_empty());
		}
		iter.terminate_session().await.unwrap();
		assert_eq!(provider.take_requests().len(), 2);
	}

	#[tokio::test]
	async fn an_unreadable_batch_prevents_accidentally_skipping_items() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let iter = iterator(&client);
		provider.push_result("traverseiterator", json!([{"type":"Integer","value":0.4}]));
		provider.push_result("terminatesession", json!(true));
		assert!(iter.traverse(1).await.is_err());
		assert!(matches!(iter.traverse(1).await, Err(ContractError::InvalidStateError(_))));
		iter.terminate_session().await.unwrap();
		assert_eq!(provider.take_requests().len(), 2);
	}

	#[tokio::test]
	async fn bounded_collection_shrinks_last_request_and_closes_once() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_result_with_params(
			"traverseiterator",
			json!(["session", "iterator", 2]),
			json!([StackItem::Integer(1), StackItem::Integer(2)]),
		);
		provider.push_result_with_params(
			"traverseiterator",
			json!(["session", "iterator", 1]),
			json!([StackItem::Integer(3)]),
		);
		provider.push_result("terminatesession", json!(true));
		let items = iterator(&client).collect_up_to(3, 2).await.unwrap();
		assert_eq!(items, [StackItem::Integer(1), StackItem::Integer(2), StackItem::Integer(3)]);
		let requests = provider.take_requests();
		assert_eq!(requests.len(), 3);
		assert_eq!(requests[2], ("terminatesession".into(), json!(["session"])));
		assert!(iterator(&client).collect_up_to(0, 2).await.unwrap().is_empty());
		assert_eq!(provider.take_requests().len(), 1);
	}

	#[tokio::test]
	async fn traversal_error_takes_priority_over_cleanup_failure() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_result("traverseiterator", json!([StackItem::Integer(4)]));
		provider.push_result("terminatesession", json!(false));
		let iter = NeoIterator::new(
			"session".into(),
			"iterator".into(),
			Arc::new(|_| Err::<(), _>(ContractError::UnexpectedReturnType("invalid item".into()))),
			Some(&client),
		);
		assert!(matches!(iter.collect_all(1).await, Err(ContractError::UnexpectedReturnType(_))));
		assert_eq!(provider.take_requests().len(), 2);
		provider.push_result("traverseiterator", json!([]));
		assert!(matches!(
			iterator(&client).collect_all(1).await,
			Err(ContractError::InvalidResponse(_))
		));
		assert_eq!(provider.take_requests().len(), 2);
	}

	#[tokio::test]
	async fn concurrent_termination_sends_only_one_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_result("terminatesession", json!(true));
		let iter = iterator(&client);
		let (first, second) = tokio::join!(iter.terminate_session(), iter.terminate_session());
		first.unwrap();
		second.unwrap();
		assert_eq!(provider.take_requests().len(), 1);
	}

	#[tokio::test]
	async fn empty_traversal_never_advances_the_node() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let iter = iterator(&client);
		assert!(iter.traverse(-1).await.is_err());
		assert!(iter.traverse(0).await.unwrap().is_empty());
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn traversal_rejects_unknown_stack_types_before_mapping() {
		let provider = MockProvider::new();
		provider.push_result("traverseiterator", json!([{"type":"Unknown","value":"123"}]));
		let client = RpcClient::new(provider);
		let err = iterator(&client).traverse(1).await.unwrap_err();
		assert!(err.to_string().contains("Unknown stack item type"), "{err}");
	}

	#[tokio::test]
	async fn traversal_rejects_a_batch_larger_than_requested() {
		let provider = MockProvider::new();
		provider
			.push_result("traverseiterator", json!([StackItem::Integer(1), StackItem::Integer(2)]));
		let client = RpcClient::new(provider);
		assert!(iterator(&client).traverse(1).await.is_err());
	}

	#[tokio::test]
	async fn failed_termination_is_retryable_and_success_is_terminal() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let iter = iterator(&client);
		provider.push_result("terminatesession", json!(false));
		assert!(iter.terminate_session().await.is_err());
		provider.push_result("terminatesession", json!(true));
		iter.terminate_session().await.unwrap();
		iter.terminate_session().await.unwrap();
		assert!(matches!(iter.traverse(1).await, Err(ContractError::InvalidStateError(_))));
		assert_eq!(provider.take_requests().len(), 2);
	}
}
