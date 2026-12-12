use super::{BlockId, RpcClient};
use crate::{
	neo_clients::{APITrait, JsonRpcProvider, ProviderError},
	neo_protocol::{
		BlockNotifications, ContainedNotification, Execution, ExecutionContainer, ExecutionRecord,
		ExecutionTrace, NotificationFilter, deserialize_rpc_hash, optional_rpc_hash,
		transaction_merkle_root,
	},
	neo_types::script_hash_from_uint160,
};
use futures_util::{StreamExt, stream};
use neo3_primitives::TriggerType;
use primitive_types::H256;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Deserialize, Serialize)]
struct Entry {
	#[serde(deserialize_with = "deserialize_rpc_hash")]
	hash: H256,
}

#[derive(Debug, Deserialize, Serialize)]
struct Block {
	index: u32,
	#[serde(default, deserialize_with = "optional_rpc_hash")]
	hash: Option<H256>,
	#[serde(deserialize_with = "deserialize_rpc_hash")]
	merkleroot: H256,
	tx: Vec<Entry>,
}

impl<P: JsonRpcProvider> RpcClient<P> {
	async fn block_entries(&self, id: BlockId) -> Result<Block, ProviderError> {
		let block: Block = self.request_block("getblock", id, 1).await?;
		if let BlockId::Index(expected) = id
			&& block.index != expected
		{
			return Err(ProviderError::ParseError(format!(
				"Requested block {expected}, received block {}",
				block.index
			)));
		}
		if transaction_merkle_root(block.tx.iter().map(|tx| tx.hash)) != Some(block.merkleroot) {
			return Err(ProviderError::ParseError(format!(
				"Duplicate transaction ID or invalid Merkle root in block {id}"
			)));
		}
		Ok(block)
	}

	/// Fetch transaction hashes in block order without decoding scripts, signers
	/// or witnesses. The node still returns a verbose block over the wire.
	///
	/// Requires a matching index, a transaction list with unique IDs and
	/// a matching Merkle root. An empty block has an empty list and a zero root.
	pub async fn get_block_transaction_hashes(
		&self,
		index: u32,
	) -> Result<Vec<H256>, ProviderError> {
		let block = self.block_entries(index.into()).await?;
		Ok(block.tx.into_iter().map(|tx| tx.hash).collect())
	}

	/// Read notifications for all three block execution phases. See
	/// [Self::get_block_notifications_filtered] for fallback behavior.
	pub async fn get_block_notifications(
		&self,
		id: impl Into<BlockId>,
	) -> Result<BlockNotifications, ProviderError> {
		self.get_block_notifications_filtered(id, &NotificationFilter::default()).await
	}

	/// Query NeoGo's `getblocknotifications` by height or display hash.
	/// Only JSON-RPC method not found (-32601) triggers reconstruction from logs.
	/// The node does not return a transaction list or proof of completeness.
	/// Use [Self::get_block_notifications_from_logs] to check log identities
	/// and transaction order against a verbose block.
	///
	/// ```no_run
	/// use neo3::prelude::*;
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	/// # async fn read(client: &RpcClient<HttpProvider>) -> Result<(), ProviderError> {
	/// let filter = NotificationFilter { name: Some("Transfer".into()), ..Default::default() };
	/// let events = client.get_block_notifications_filtered(15655900u32, &filter).await?;
	/// for (trigger, event) in events.iter() {
	///     if trigger == TriggerType::Application {
	///         println!("{:#x} {}", event.container, event.event_name);
	///     }
	/// }
	/// # Ok(()) }
	/// ```
	pub async fn get_block_notifications_filtered(
		&self,
		id: impl Into<BlockId>,
		filter: &NotificationFilter,
	) -> Result<BlockNotifications, ProviderError> {
		filter.validate().map_err(|err| ProviderError::IllegalState(err.into()))?;
		let id = id.into();
		let mut params = vec![match id {
			BlockId::Index(index) => json!(index),
			BlockId::Hash(hash) => json!(hash),
		}];
		if filter.contract.is_some() || filter.name.is_some() {
			params.push(json!(filter));
		}
		let groups: BlockNotifications = match self.request("getblocknotifications", params).await {
			Err(ProviderError::JsonRpcError(err)) if err.code == -32601 => {
				return self.get_block_notifications_from_logs(id, filter).await;
			},
			result => result?,
		};
		let mut block = match id {
			BlockId::Hash(hash) => Some(hash),
			BlockId::Index(_) => None,
		};
		for n in groups.on_persist.iter().chain(&groups.post_persist) {
			if *block.get_or_insert(n.container) != n.container {
				return Err(ProviderError::ParseError("Mismatched persistence block hash".into()));
			}
		}
		if groups.application.iter().any(|n| Some(n.container) == block) {
			return Err(ProviderError::ParseError("Expected a transaction notification".into()));
		}
		if groups.iter().any(|(_, n)| !filter.matches(n)) {
			return Err(ProviderError::ParseError(
				"Notification did not match the requested filter".into(),
			));
		}
		Ok(groups)
	}

	/// Reconstruct a block's notifications using `getblock` and `getapplicationlog`.
	/// Requires both block and transaction logs (N + 2 requests for N transactions).
	/// Up to four transaction logs are read concurrently, preserving block order.
	/// Missing logs fail the entire query. Only HALT executions contribute events.
	pub async fn get_block_notifications_from_logs(
		&self,
		id: impl Into<BlockId>,
		filter: &NotificationFilter,
	) -> Result<BlockNotifications, ProviderError> {
		filter.validate().map_err(|err| ProviderError::IllegalState(err.into()))?;
		let mut groups = BlockNotifications::default();
		self.replay_block(
			id.into(),
			|container| async move {
				let log = match container {
					ExecutionContainer::Block(hash) => self.get_block_application_log(hash).await?,
					ExecutionContainer::Transaction(hash) => self.get_application_log(hash).await?,
				};
				Ok(log.log.executions)
			},
			|record| {
				let group = match record.execution.trigger {
					TriggerType::OnPersist => &mut groups.on_persist,
					TriggerType::PostPersist => &mut groups.post_persist,
					_ => &mut groups.application,
				};
				collect(group, record.container, record.execution.result, filter);
			},
		)
		.await?;
		Ok(groups)
	}

	/// Reconstruct every persisted execution in a block, including faults and
	/// executions without notifications. OnPersist is followed by all transaction
	/// executions in block order, then PostPersist. Each record retains its index
	/// within the original log. Requires both block and transaction logs.
	///
	/// Makes N + 2 requests for N transactions with up to four logs in flight.
	/// The complete result is held in memory. Missing executions fail the query.
	pub async fn get_block_executions(
		&self,
		id: impl Into<BlockId>,
	) -> Result<Vec<ExecutionRecord>, ProviderError> {
		let mut records = Vec::new();
		self.visit_block_executions(id, |record| records.push(record)).await?;
		Ok(records)
	}

	/// Visit execution records as ordered logs arrive without holding the whole
	/// block in memory. This reads the same logs as [Self::get_block_executions].
	/// The callback can observe earlier records before a later request fails.
	/// Commit a checkpoint only after this method succeeds.
	///
	/// ```no_run
	/// use neo3::{neo_clients::{HttpProvider, RpcClient}, prelude::*};
	/// # async fn count(client: &RpcClient<HttpProvider>, hash: H256) -> Result<usize, ProviderError> {
	/// let mut faults = 0;
	/// client.visit_block_executions(hash, |row| {
	///     if row.execution.vm_state == VmState::Fault {
	///         faults += 1;
	///     }
	/// }).await?;
	/// # Ok(faults) }
	/// ```
	pub async fn visit_block_executions(
		&self,
		id: impl Into<BlockId>,
		visit: impl FnMut(ExecutionRecord),
	) -> Result<(), ProviderError> {
		self.replay_block(
			id.into(),
			|id| async move { Ok(self.request_trace(id).await?.executions) },
			visit,
		)
		.await
	}

	// Keep a single ordering and completeness check. Notification-only callers
	// can discard the call extension and each consumed execution immediately.
	async fn replay_block<
		E: Into<ExecutionTrace>,
		F: std::future::Future<Output = Result<Vec<E>, ProviderError>>,
	>(
		&self,
		id: BlockId,
		fetch: impl Fn(ExecutionContainer) -> F,
		mut emit: impl FnMut(ExecutionRecord),
	) -> Result<(), ProviderError> {
		let block = self.block_entries(id).await?;
		let hash = block
			.hash
			.ok_or_else(|| ProviderError::ParseError(format!("Missing hash for block {id}")))?;
		id.check(block.index, hash)?;
		let [before, after]: [E; 2] = fetch(ExecutionContainer::Block(hash))
			.await?
			.try_into()
			.map_err(|_| invalid_hooks(hash))?;
		let (before, after) = (before.into(), after.into());
		if before.trigger != TriggerType::OnPersist || after.trigger != TriggerType::PostPersist {
			return Err(invalid_hooks(hash));
		}
		emit(ExecutionRecord { container: hash, execution_index: 0, execution: before });
		let mut logs = stream::iter(block.tx)
			.map(|tx| {
				let log = fetch(ExecutionContainer::Transaction(tx.hash));
				async move { (tx.hash, log.await) }
			})
			.buffered(4);
		while let Some((tx, log)) = logs.next().await {
			let executions = log?;
			if executions.is_empty() {
				return Err(ProviderError::ParseError(format!(
					"No executions for transaction {tx:#x}"
				)));
			}
			for (execution_index, execution) in executions.into_iter().enumerate() {
				emit(ExecutionRecord {
					container: tx,
					execution_index,
					execution: execution.into(),
				});
			}
		}
		emit(ExecutionRecord { container: hash, execution_index: 1, execution: after });
		Ok(())
	}
}

fn invalid_hooks(hash: H256) -> ProviderError {
	ProviderError::ParseError(format!("Expected OnPersist then PostPersist for block {hash:#x}"))
}

fn collect(
	group: &mut Vec<ContainedNotification>,
	container: H256,
	execution: Execution,
	filter: &NotificationFilter,
) {
	if execution.vm_state == neo3_vm::VmState::Halt {
		group.extend(
			execution
				.notifications
				.into_iter()
				.map(|n| ContainedNotification {
					container,
					contract: script_hash_from_uint160(&n.contract),
					event_name: n.event_name,
					state: n.state,
				})
				.filter(|n| filter.matches(n)),
		);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{JsonRpcError, MockProvider};
	use primitive_types::H160;
	use serde_json::Value;

	fn event(hash: H256) -> Value {
		json!({"container":hash, "contract":H160::from_low_u64_be(99),
            "eventname":"Transfer", "state":{"type":"Array","value":[{"type":"Integer","value":"7"}]}})
	}

	fn execution(trigger: &str, state: &str) -> Value {
		let mut n = event(H256::zero());
		n.as_object_mut().unwrap().remove("container");
		json!({"trigger":trigger,"vmstate":state,"gasconsumed":"0","notifications":[n]})
	}

	fn rpc_error(code: i64) -> JsonRpcError {
		JsonRpcError { code, message: "RPC failure".into(), data: None }
	}

	#[test]
	fn repeated_groups_do_not_overwrite_each_other() {
		let body = r#"{"application":[],"application":[]}"#;
		assert!(serde_json::from_str::<BlockNotifications>(body).is_err());
	}

	#[tokio::test]
	async fn native_filter_and_empty_result() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let block = H256::from_low_u64_be(1);
		let contract = H160::from_low_u64_be(99);
		let filter = NotificationFilter { contract: Some(contract), name: Some("Transfer".into()) };
		let response = json!({"onpersist":[event(block)],"postpersist":[event(block)]});
		provider.push_result_with_params(
			"getblocknotifications",
			json!([block,{"contract":contract,"name":"Transfer"}]),
			response.clone(),
		);
		let groups = client.get_block_notifications_filtered(block, &filter).await.unwrap();
		assert_eq!(groups.len(), 2);
		assert_eq!(serde_json::to_value(groups).unwrap(), response);
		provider.push_result_with_params("getblocknotifications", json!([42]), json!({}));
		assert!(client.get_block_notifications(42u32).await.unwrap().is_empty());
		assert_eq!(provider.take_requests().len(), 2);
		for name in [String::new(), "界".repeat(11)] {
			let filter = NotificationFilter { name: Some(name), contract: None };
			assert!(client.get_block_notifications_filtered(block, &filter).await.is_err());
			assert!(client.get_block_notifications_from_logs(block, &filter).await.is_err());
		}
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn malformed_or_mismatched_responses_never_fall_back() {
		let block = H256::from_low_u64_be(1);
		let tx = H256::from_low_u64_be(2);
		let mut bad_state = event(tx);
		bad_state["state"]["value"][0] = json!({"type":"Integer","value":"broken"});
		let mut wrong = event(tx);
		wrong["eventname"] = json!("transfer");
		for bad in [
			json!([]),
			json!({"unknown":[]}),
			json!({"onpersist":null}),
			json!({"onpersist":[event(tx)]}),
			json!({"postpersist":[event(tx)]}),
			json!({"application":[event(block)]}),
			json!({"application":[event(tx),bad_state]}),
			json!({"application":[wrong]}),
		] {
			let provider = MockProvider::new();
			let client = RpcClient::new(provider.clone());
			provider.push_result("getblocknotifications", bad.clone());
			let filter = NotificationFilter { name: Some("Transfer".into()), contract: None };
			assert!(
				client.get_block_notifications_filtered(block, &filter).await.is_err(),
				"{bad}"
			);
			assert_eq!(provider.take_requests().len(), 1);
		}
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_error("getblocknotifications", rpc_error(-32602));
		assert!(
			matches!(client.get_block_notifications(block).await,Err(ProviderError::JsonRpcError(e)) if e.code == -32602)
		);
		assert_eq!(provider.take_requests().len(), 1);
	}

	#[tokio::test]
	async fn missing_method_replays_halted_executions_in_order() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let [block, a, b] = [1, 2, 3].map(H256::from_low_u64_be);
		provider.push_error("getblocknotifications", rpc_error(-32601));
		provider.push_result_with_params(
			"getblock",
			json!([hex::encode(block), 1]),
			json!({
				"index":42,"hash":block,"merkleroot":transaction_merkle_root([a,b].into_iter()),
				"tx":[{"hash":a},{"hash":b}]
			}),
		);
		let mut other = execution("Application", "HALT");
		other["notifications"][0]["contract"] = json!(H160::zero());
		for (id, result) in [
			(
				block,
				json!({"blockhash":block,"executions":[execution("OnPersist","HALT"),execution("PostPersist","HALT")]}),
			),
			(
				a,
				json!({"txid":a,"executions":[execution("Application","FAULT"),execution("Application","HALT"),other]}),
			),
			(
				b,
				json!({"txid":b,"executions":[execution("Application","HALT"),execution("Application","HALT")]}),
			),
		] {
			provider.push_result_with_params("getapplicationlog", json!([hex::encode(id)]), result);
		}
		let filter = NotificationFilter {
			contract: Some(H160::from_low_u64_be(99)),
			name: Some("Transfer".into()),
		};
		let groups = client.get_block_notifications_filtered(block, &filter).await.unwrap();
		assert_eq!(
			groups.iter().map(|(t, n)| (t, n.container)).collect::<Vec<_>>(),
			[
				(TriggerType::OnPersist, block),
				(TriggerType::Application, a),
				(TriggerType::Application, b),
				(TriggerType::Application, b),
				(TriggerType::PostPersist, block)
			]
		);
		assert_eq!(provider.take_requests().len(), 5);
		assert_eq!(client.get_block_notifications_from_logs(block, &filter).await.unwrap(), groups);
		assert_eq!(provider.take_requests().len(), 4);

		let records = client.get_block_executions(block).await.unwrap();
		assert_eq!(
			records.iter().map(|r| (r.container, r.execution_index)).collect::<Vec<_>>(),
			[(block, 0), (a, 0), (a, 1), (a, 2), (b, 0), (b, 1), (block, 1)]
		);
		assert_eq!(records[1].execution.vm_state, neo3_vm::VmState::Fault);
		assert_eq!(records[0].execution.trigger, TriggerType::OnPersist);
		assert_eq!(records[6].execution.trigger, TriggerType::PostPersist);
		assert_eq!(provider.take_requests().len(), 4);
	}

	#[tokio::test]
	async fn slow_first_transaction_bounds_prefetch_and_preserves_order() {
		#[derive(Debug)]
		struct SlowFirst {
			provider: MockProvider,
			release: tokio::sync::Notify,
		}
		#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
		#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
		impl JsonRpcProvider for SlowFirst {
			type Error = ProviderError;
			async fn fetch<T, R>(&self, method: &str, params: T) -> Result<R, ProviderError>
			where
				T: std::fmt::Debug + Serialize + Send + Sync,
				R: serde::de::DeserializeOwned + Send,
			{
				let delay = method == "getapplicationlog"
					&& serde_json::to_value(&params)?
						== json!([hex::encode(H256::from_low_u64_be(1))]);
				let result = self.provider.fetch(method, params).await?;
				if delay {
					self.release.notified().await;
				}
				Ok(result)
			}
		}
		let provider = MockProvider::new();
		let block = H256::from_low_u64_be(8);
		let ids = [1, 2, 3, 4, 5].map(H256::from_low_u64_be);
		provider.push_result(
			"getblock",
			json!({
				"index":7,"hash":block,"merkleroot":transaction_merkle_root(ids.into_iter()),
				"tx":ids.map(|hash|json!({"hash":hash}))
			}),
		);
		provider.push_result_with_params("getapplicationlog",json!([hex::encode(block)]),
            json!({"blockhash":block,"executions":[execution("OnPersist","HALT"),execution("PostPersist","HALT")]}));
		for tx in ids {
			provider.push_result_with_params(
				"getapplicationlog",
				json!([hex::encode(tx)]),
				json!({"txid":tx,"executions":[execution("Application","HALT")]}),
			);
		}
		let slow = SlowFirst { provider: provider.clone(), release: tokio::sync::Notify::new() };
		let client = RpcClient::new(&slow);
		let mut replay = Box::pin(client.get_block_executions(block));
		assert!(futures_util::poll!(&mut replay).is_pending());
		// Block and block log, then only the first four transactions. Later
		// replies must wait for the first even if they complete immediately.
		assert_eq!(provider.take_requests().len(), 6);
		slow.release.notify_one();
		let rows = replay.await.unwrap();
		assert_eq!(provider.take_requests().len(), 1);
		assert_eq!(rows[1..6].iter().map(|row| row.container).collect::<Vec<_>>(), ids);
	}

	#[tokio::test]
	async fn incomplete_or_reversed_logs_fail_the_whole_query() {
		let block = H256::from_low_u64_be(1);
		let tx = H256::from_low_u64_be(2);
		let before = execution("OnPersist", "HALT");
		let after = execution("PostPersist", "HALT");
		for hooks in [json!([]), json!([before]), json!([after, before]), json!([before, after])] {
			let provider = MockProvider::new();
			let client = RpcClient::new(provider.clone());
			provider.push_result(
				"getblock",
				json!({"hash":block,"index":42,"merkleroot":tx,"tx":[{"hash":tx}]}),
			);
			provider.push_result_with_params(
				"getapplicationlog",
				json!([hex::encode(block)]),
				json!({"blockhash":block,"executions":hooks}),
			);
			provider.push_result_with_params(
				"getapplicationlog",
				json!([hex::encode(tx)]),
				json!({"txid":tx,"executions":[]}),
			);
			assert!(matches!(
				client
					.get_block_notifications_from_logs(42u32, &NotificationFilter::default())
					.await,
				Err(ProviderError::ParseError(_))
			));
			let mut seen = Vec::new();
			let outcome = client
				.visit_block_executions(42u32, |row| seen.push(row.execution.trigger))
				.await;
			assert!(outcome.is_err());
			if hooks == json!([before, after]) {
				assert_eq!(seen, [TriggerType::OnPersist]);
			} else {
				assert!(seen.is_empty());
			}
		}
	}
}
