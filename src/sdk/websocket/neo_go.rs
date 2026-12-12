//! [NeoGo JSON-RPC subscriptions](https://github.com/nspcc-dev/neo-go/blob/master/docs/notifications.md).
use super::{limited_websocket_config, valid_websocket_url};
use crate::{
	neo_config::NeoConstants,
	neo_protocol::{
		ContainedNotification, ExecutionTrace, NotificationFilter, WireExecution,
		deserialize_rpc_hash, transaction_merkle_root,
	},
	neo_types::{StackItem, VmState},
};
use futures_util::{SinkExt, StreamExt};
use primitive_types::{H160, H256};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};
use tokio::net::TcpStream;
use tokio_tungstenite::{
	MaybeTlsStream, WebSocketStream, connect_async_with_config, tungstenite::Message,
};

/// A native NeoGo feed. Select at most one of each kind on a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGoFeed {
	/// Newly persisted blocks.
	Blocks,
	/// Transactions in newly persisted blocks.
	Transactions,
	/// Application and persistence executions, optionally restricted to a
	/// final VM state (Halt or Fault) and a block or transaction hash.
	Executions { state: Option<VmState>, container: Option<H256> },
	/// Execution notifications, optionally filtered by contract and exact name.
	Notifications { contract: Option<H160>, name: Option<String> },
}

impl NeoGoFeed {
	fn method(&self) -> &'static str {
		match self {
			Self::Blocks => "block_added",
			Self::Transactions => "transaction_added",
			Self::Executions { .. } => "transaction_executed",
			Self::Notifications { .. } => "notification_from_execution",
		}
	}

	fn params(&self) -> Result<Value, NeoGoError> {
		if let Self::Notifications { contract, name } = self {
			let filter = NotificationFilter { contract: *contract, name: name.clone() };
			filter.validate().map_err(NeoGoError::Invalid)?;
			if contract.is_some() || name.is_some() {
				return Ok(json!([self.method(), filter]));
			}
		}
		if let Self::Executions { state, container } = self {
			let mut filter = serde_json::Map::new();
			if let Some(state) = state {
				let name = state
					.final_name()
					.ok_or(NeoGoError::Invalid("Execution state must be HALT or FAULT"))?;
				filter.insert("state".into(), json!(name));
			}
			if let Some(hash) = container {
				filter.insert("container".into(), json!(hash));
			}
			if !filter.is_empty() {
				return Ok(json!([self.method(), filter]));
			}
		}
		Ok(json!([self.method()]))
	}
}

/// A live NeoGo event. All hashes use SDK display order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NeoGoEvent {
	/// Block index, display hash, timestamp in milliseconds and ordered transaction IDs.
	Block { index: u32, hash: H256, time: u64, transactions: Vec<H256> },
	/// Transaction ID, sender address and byte size.
	Transaction { hash: H256, sender: String, size: u32 },
	/// The container is a block hash for persistence hooks and a transaction
	/// hash for Application. Includes the stack, notifications, VM state and recorded calls.
	Execution { container: H256, execution: ExecutionTrace },
	/// The container can be a block or transaction. The feed does not supply
	/// execution indexes or proof of successful execution.
	Notification { container: H256, contract: H160, event_name: String, state: StackItem },
}

/// Errors from a native NeoGo event stream.
#[derive(Debug, thiserror::Error)]
pub enum NeoGoError {
	#[error("Invalid NeoGo subscription or response: {0}")]
	Invalid(&'static str),
	#[error("Invalid NeoGo execution: {0}")]
	Execution(String),
	#[error("Invalid NeoGo JSON: {0}")]
	Json(#[from] serde_json::Error),
	#[error("NeoGo WebSocket error: {0}")]
	Transport(#[from] tokio_tungstenite::tungstenite::Error),
	#[error("NeoGo RPC error {code}: {message}")]
	Rpc { code: i64, message: String },
	#[error("NeoGo reported missed events. Reconcile from the last processed block")]
	MissedEvents,
	#[error("NeoGo WebSocket closed")]
	Closed,
	#[error("Timed out waiting for NeoGo subscription control messages")]
	Timeout,
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A single NeoGo connection with server-confirmed subscriptions.
///
/// Read events with [Self::next_event]. There is no background task or
/// transparent reconnect. Handle [NeoGoError::MissedEvents] and connection
/// loss by checking the affected blocks before resuming. [Self::close]
/// cancels all feeds using the IDs assigned by the node.
///
/// ```no_run
/// use neo3::sdk::websocket::{NeoGoFeed, NeoGoStream, NeoGoError};
///
/// async fn first_block(url: &str) -> Result<(), NeoGoError> {
///     let mut stream = NeoGoStream::connect(url, [NeoGoFeed::Blocks]).await?;
///     println!("{:?}", stream.next_event().await?);
///     stream.close().await
/// }
/// ```
pub struct NeoGoStream {
	socket: Socket,
	feeds: Vec<NeoGoFeed>,
	ids: Vec<String>,
	pending: VecDeque<NeoGoEvent>,
	// Used only during setup, across all subscription acknowledgments.
	pending_bytes_left: usize,
}

fn control_timeout() -> Duration {
	NeoConstants::rpc_request_timeout().unwrap_or(Duration::from_secs(30))
}

impl NeoGoStream {
	/// Open a connection and wait for every subscription to be acknowledged.
	/// The handshake and subscriptions share one timeout (30 seconds unless
	/// `NEO3_RPC_TIMEOUT_SECS` is configured).
	pub async fn connect(
		url: &str,
		feeds: impl IntoIterator<Item = NeoGoFeed>,
	) -> Result<Self, NeoGoError> {
		if !valid_websocket_url(url) {
			return Err(NeoGoError::Invalid(
				"Expected a ws or wss endpoint with a host and no fragment",
			));
		}
		let mut selected = Vec::<NeoGoFeed>::new();
		let mut params = Vec::new();
		for feed in feeds {
			if selected.iter().any(|f| f.method() == feed.method()) {
				return Err(NeoGoError::Invalid("Repeated feed"));
			}
			params.push(feed.params()?);
			selected.push(feed);
		}
		if selected.is_empty() {
			return Err(NeoGoError::Invalid("Select at least one feed"));
		}
		tokio::time::timeout(control_timeout(), async {
			let max_bytes = NeoConstants::max_rpc_message_size();
			let config = limited_websocket_config(max_bytes);
			let (socket, _) = connect_async_with_config(url, Some(config), false).await?;
			let mut stream = Self {
				socket,
				feeds: Vec::new(),
				ids: Vec::new(),
				pending: VecDeque::new(),
				pending_bytes_left: max_bytes,
			};
			for (index, (feed, param)) in selected.into_iter().zip(params).enumerate() {
				stream.feeds.push(feed);
				let result = stream.control(index + 1, "subscribe", param).await?;
				let Value::String(id) = result else {
					return Err(NeoGoError::Invalid("Expected a subscription ID"));
				};
				if id.is_empty() || stream.ids.contains(&id) {
					return Err(NeoGoError::Invalid("Empty or repeated subscription ID"));
				}
				stream.ids.push(id);
			}
			Ok(stream)
		})
		.await
		.map_err(|_| NeoGoError::Timeout)?
	}

	/// Wait for one event. Callers can bound this wait with `tokio::time::timeout`.
	/// A lost connection or a gap is returned as an error, never an empty event.
	pub async fn next_event(&mut self) -> Result<NeoGoEvent, NeoGoError> {
		if let Some(event) = self.pending.pop_front() {
			return Ok(event);
		}
		let (message, _) = self.receive().await?;
		self.parse_event(message)
	}

	/// Unsubscribe every feed, wait for the node's acknowledgments and close
	/// the socket. Pending events are discarded when closing.
	pub async fn close(mut self) -> Result<(), NeoGoError> {
		tokio::time::timeout(control_timeout(), async {
			for (i, id) in std::mem::take(&mut self.ids).into_iter().enumerate() {
				if self.control(self.feeds.len() + i + 1, "unsubscribe", json!([id])).await? != true
				{
					return Err(NeoGoError::Invalid("Unsubscribe was not confirmed"));
				}
			}
			self.socket.close(None).await?;
			Ok(())
		})
		.await
		.map_err(|_| NeoGoError::Timeout)?
	}

	async fn receive(&mut self) -> Result<(Value, usize), NeoGoError> {
		loop {
			let message = self.socket.next().await.ok_or(NeoGoError::Closed)??;
			let wire_size = message.len();
			let json: Value = match message {
				Message::Text(text) => serde_json::from_str(&text)?,
				Message::Binary(bytes) => serde_json::from_slice(&bytes)?,
				Message::Close(_) => return Err(NeoGoError::Closed),
				Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
			};
			if json["jsonrpc"] != "2.0" {
				return Err(NeoGoError::Invalid("Expected JSON-RPC 2.0"));
			}
			if json["method"] == "event_missed" {
				return Err(NeoGoError::MissedEvents);
			}
			return Ok((json, wire_size));
		}
	}

	async fn control(
		&mut self,
		id: usize,
		method: &str,
		params: Value,
	) -> Result<Value, NeoGoError> {
		let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
		self.socket.send(Message::Text(request.to_string().into())).await?;
		loop {
			let (mut reply, wire_size) = self.receive().await?;
			if reply.get("id").is_none() {
				// A previously registered feed can produce events before the
				// next acknowledgment. Preserve wire order without an unbounded queue.
				let event = self.parse_event(reply)?;
				if method == "subscribe" {
					if self.pending.len() >= 32 {
						return Err(NeoGoError::Invalid(
							"Too many events before subscription confirmation",
						));
					}
					self.pending_bytes_left =
						self.pending_bytes_left.checked_sub(wire_size).ok_or(
							NeoGoError::Invalid("Pending events exceed the RPC message size limit"),
						)?;
					self.pending.push_back(event);
				}
				continue;
			}
			if reply["id"] != id
				|| reply.get("method").is_some()
				|| reply.get("result").is_some() == reply.get("error").is_some()
			{
				return Err(NeoGoError::Invalid("Invalid or mismatched JSON-RPC response"));
			}
			if let Some(error) = reply.get("error") {
				#[derive(Deserialize)]
				struct RpcError {
					code: i64,
					message: String,
				}
				let error: RpcError = serde_json::from_value(error.clone())?;
				return Err(NeoGoError::Rpc { code: error.code, message: error.message });
			}
			return Ok(reply["result"].take());
		}
	}

	fn parse_event(&self, mut value: Value) -> Result<NeoGoEvent, NeoGoError> {
		if value.get("id").is_some()
			|| value.get("error").is_some()
			|| value.get("result").is_some()
		{
			return Err(NeoGoError::Invalid("Invalid notification envelope"));
		}
		let feed = self
			.feeds
			.iter()
			.find(|f| value["method"] == f.method())
			.ok_or(NeoGoError::Invalid("Unexpected notification method"))?;
		let [item]: [Value; 1] = serde_json::from_value(value["params"].take())?;
		decode_event(feed, item)
	}
}

fn decode_event(feed: &NeoGoFeed, item: Value) -> Result<NeoGoEvent, NeoGoError> {
	#[derive(Deserialize)]
	struct Id {
		#[serde(deserialize_with = "deserialize_rpc_hash")]
		hash: H256,
	}
	match feed {
		NeoGoFeed::Blocks => {
			#[derive(Deserialize)]
			struct Block {
				index: u32,
				#[serde(deserialize_with = "deserialize_rpc_hash")]
				hash: H256,
				time: u64,
				#[serde(deserialize_with = "deserialize_rpc_hash")]
				merkleroot: H256,
				tx: Vec<Id>,
			}
			let block: Block = serde_json::from_value(item)?;
			if transaction_merkle_root(block.tx.iter().map(|tx| tx.hash)) != Some(block.merkleroot)
			{
				return Err(NeoGoError::Invalid(
					"Duplicate transaction ID or invalid block Merkle root",
				));
			}
			Ok(NeoGoEvent::Block {
				index: block.index,
				hash: block.hash,
				time: block.time,
				transactions: block.tx.into_iter().map(|tx| tx.hash).collect(),
			})
		},
		NeoGoFeed::Transactions => {
			#[derive(Deserialize)]
			struct Transaction {
				#[serde(deserialize_with = "deserialize_rpc_hash")]
				hash: H256,
				sender: String,
				size: u32,
			}
			let tx: Transaction = serde_json::from_value(item)?;
			Ok(NeoGoEvent::Transaction { hash: tx.hash, sender: tx.sender, size: tx.size })
		},
		NeoGoFeed::Executions { state, container } => {
			use neo3_primitives::TriggerType;
			#[derive(Deserialize)]
			struct ResultRow {
				#[serde(deserialize_with = "deserialize_rpc_hash")]
				container: H256,
				#[serde(flatten)]
				execution: WireExecution<Vec<crate::neo_protocol::ContractInvocation>>,
			}
			let row: ResultRow = serde_json::from_value(item)?;
			let execution =
				ExecutionTrace::try_from(row.execution).map_err(NeoGoError::Execution)?;
			if !matches!(
				execution.trigger,
				TriggerType::Application | TriggerType::OnPersist | TriggerType::PostPersist
			) {
				return Err(NeoGoError::Invalid("Unexpected execution trigger"));
			}
			if state.is_some_and(|s| s != execution.vm_state)
				|| container.is_some_and(|c| c != row.container)
			{
				return Err(NeoGoError::Invalid("Execution did not match the requested filter"));
			}
			Ok(NeoGoEvent::Execution { container: row.container, execution })
		},
		NeoGoFeed::Notifications { contract, name } => {
			let n: ContainedNotification = serde_json::from_value(item)?;
			if contract.is_some_and(|c| c != n.contract)
				|| name.as_ref().is_some_and(|s| s != &n.event_name)
			{
				return Err(NeoGoError::Invalid("Notification did not match the requested filter"));
			}
			Ok(NeoGoEvent::Notification {
				container: n.container,
				contract: n.contract,
				event_name: n.event_name,
				state: n.state,
			})
		},
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::net::TcpListener;
	use tokio_tungstenite::accept_async;

	type Server = WebSocketStream<TcpStream>;

	async fn request(server: &mut Server) -> Value {
		let text = server.next().await.unwrap().unwrap().into_text().unwrap();
		serde_json::from_str(&text).unwrap()
	}

	async fn send(server: &mut Server, value: Value) {
		server.send(Message::Text(value.to_string().into())).await.unwrap();
	}

	fn block() -> Value {
		json!({"jsonrpc":"2.0","method":"block_added","params":[{
			"index":42,"hash":H256::repeat_byte(2),"time":123,
			"merkleroot":H256::repeat_byte(1),"tx":[{"hash":H256::repeat_byte(1)}]
		}]})
	}

	#[tokio::test]
	async fn confirms_native_feeds_preserves_interleaved_events_and_uses_server_ids() {
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let url = format!("ws://{}/ws", listener.local_addr().unwrap());
		let contract = H160::from_low_u64_be(0x1234);
		let server = tokio::spawn(async move {
			let mut socket = accept_async(listener.accept().await.unwrap().0).await.unwrap();
			for (id, params, handle) in [
				(1, json!(["block_added"]), "a"),
				(
					2,
					json!(["notification_from_execution",{"contract":format!("{contract:#x}"),"name":"Transfer"}]),
					"b",
				),
				(3, json!(["transaction_added"]), "c"),
			] {
				assert_eq!(
					request(&mut socket).await,
					json!({"jsonrpc":"2.0","method":"subscribe","id":id,"params":params})
				);
				if id == 2 {
					send(&mut socket, block()).await;
				}
				send(&mut socket, json!({"jsonrpc":"2.0","id":id,"result":handle})).await;
			}
			let data = json!({"jsonrpc":"2.0","method":"notification_from_execution","params":[{
				"container":H256::repeat_byte(1),"contract":contract,"eventname":"Transfer",
				"state":{"type":"Array","value":[{"type":"Integer","value":"77"}]}
			}]});
			socket
				.send(Message::Binary(data.to_string().into_bytes().into()))
				.await
				.unwrap();
			send(
				&mut socket,
				json!({"jsonrpc":"2.0","method":"transaction_added","params":[{
					"hash":H256::repeat_byte(1),"size":230,"sender":"NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP"
				}]}),
			)
			.await;
			for (id, handle) in [(4, "a"), (5, "b"), (6, "c")] {
				assert_eq!(
					request(&mut socket).await,
					json!({"jsonrpc":"2.0","id":id,"method":"unsubscribe","params":[handle]})
				);
				if id == 4 {
					send(&mut socket, block()).await;
				}
				send(&mut socket, json!({"jsonrpc":"2.0","id":id,"result":true})).await;
			}
			assert!(matches!(socket.next().await, Some(Ok(Message::Close(_)))));
		});
		let run = async {
			let mut stream = NeoGoStream::connect(
				&url,
				[
					NeoGoFeed::Blocks,
					NeoGoFeed::Notifications {
						contract: Some(contract),
						name: Some("Transfer".into()),
					},
					NeoGoFeed::Transactions,
				],
			)
			.await
			.unwrap();
			assert_eq!(
				stream.next_event().await.unwrap(),
				NeoGoEvent::Block {
					index: 42,
					hash: H256::repeat_byte(2),
					time: 123,
					transactions: vec![H256::repeat_byte(1)]
				}
			);
			assert_eq!(
				stream.next_event().await.unwrap(),
				NeoGoEvent::Notification {
					contract,
					container: H256::repeat_byte(1),
					event_name: "Transfer".into(),
					state: StackItem::Array(vec![StackItem::Integer(77)])
				}
			);
			assert!(matches!(
				stream.next_event().await.unwrap(),
				NeoGoEvent::Transaction { size: 230, .. }
			));
			stream.close().await.unwrap();
			server.await.unwrap();
		};
		tokio::time::timeout(Duration::from_secs(5), run).await.unwrap();
	}

	#[tokio::test]
	async fn rejects_unconfirmed_feeds_and_reports_gaps_and_closure() {
		for reply in [
			json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"unsupported"}}),
			json!({"jsonrpc":"2.0","id":1,"result":true}),
			json!({"jsonrpc":"2.0","id":2,"result":"wrong"}),
			json!({"jsonrpc":"2.0","id":1,"result":""}),
			json!({"jsonrpc":"2.0","id":1,"result":"ok","error":null}),
			json!({"jsonrpc":"2.0","id":1,"result":"ok"}),
		] {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let url = format!("ws://{}/ws", listener.local_addr().unwrap());
			let success = reply["result"] == "ok" && reply.get("error").is_none();
			let rejected = reply["error"].is_object();
			let server = tokio::spawn(async move {
				let mut socket = accept_async(listener.accept().await.unwrap().0).await.unwrap();
				request(&mut socket).await;
				send(&mut socket, reply).await;
				if success {
					send(&mut socket, json!({"jsonrpc":"2.0","method":"event_missed","params":[]}))
						.await;
					socket.close(None).await.unwrap();
				}
			});
			let result = NeoGoStream::connect(&url, [NeoGoFeed::Blocks]).await;
			if success {
				let mut stream = result.unwrap();
				assert!(matches!(stream.next_event().await, Err(NeoGoError::MissedEvents)));
				assert!(matches!(stream.next_event().await, Err(NeoGoError::Closed)));
			} else if rejected {
				assert!(matches!(result, Err(NeoGoError::Rpc { code: -32601, .. })));
			} else {
				assert!(matches!(result, Err(NeoGoError::Invalid(_))));
			}
			server.await.unwrap();
		}
	}

	#[test]
	fn execution_filters_check_state_container_and_trigger() {
		let hash = H256::from_low_u64_be(7);
		let feed = NeoGoFeed::Executions { state: Some(VmState::Fault), container: Some(hash) };
		assert_eq!(
			feed.params().unwrap(),
			json!(["transaction_executed",{"state":"FAULT","container":hash}])
		);
		assert!(
			NeoGoFeed::Executions { state: Some(VmState::Break), container: None }
				.params()
				.is_err()
		);
		let payload = json!({"container":hash,"trigger":"Application","vmstate":"FAULT",
            "gasconsumed":"9007199254740993","exception":"failed","stack":[{"type":"Integer","value":"12"}],"notifications":[]});
		let mut event = decode_event(&feed, payload.clone()).unwrap();
		let encoded = serde_json::to_value(&event).unwrap();
		assert_eq!(encoded["type"], "execution");
		assert_eq!(encoded["container"], json!(hash));
		assert_eq!(encoded["execution"]["gasconsumed"], "9007199254740993");
		assert_eq!(encoded["execution"]["exception"], "failed");
		assert_eq!(encoded["execution"]["stack"], payload["stack"]);
		if let NeoGoEvent::Execution { execution, .. } = &mut event {
			execution.vm_state = VmState::None;
		}
		assert!(serde_json::to_value(event).is_err());
		for (field, value) in [
			("vmstate", json!("HALT")),
			("vmstate", json!("BREAK")),
			("container", json!(H256::zero())),
			("container", json!("0x07")),
			("trigger", json!("Verification")),
			("notifications", json!([{}])),
			("stack", json!([{"type":"Unknown"}])),
		] {
			let mut invalid = payload.clone();
			invalid[field] = value;
			assert!(decode_event(&feed, invalid).is_err(), "{field}");
		}
	}

	#[test]
	fn filters_and_payloads_are_checked_before_delivery() {
		let contract = H160::from_low_u64_be(1234);
		let notifications = |name| NeoGoFeed::Notifications { contract: Some(contract), name };
		assert!(notifications(Some("测".repeat(11))).params().is_err());
		assert_eq!(
			NeoGoFeed::Notifications { contract: None, name: None }.params().unwrap(),
			json!(["notification_from_execution"])
		);
		let filter = notifications(Some("Transfer".into()));
		let payload = json!({"name":"Transfer","container":H256::zero(),"contract":contract,"state":{"type":"Any"}});
		assert!(decode_event(&filter, payload.clone()).is_ok());
		for (key, value) in [
			("name", json!("transfer")),
			("container", json!("0x01")),
			("contract", json!(H160::zero())),
			("state", json!({"type":"Array","value":[{"type":"Unknown"}]})),
		] {
			let mut bad = payload.clone();
			bad[key] = value;
			assert!(decode_event(&filter, bad).is_err());
		}
		let mut bad = block()["params"][0].take();
		bad["merkleroot"] = json!(H256::zero());
		assert!(decode_event(&NeoGoFeed::Blocks, bad).is_err());
	}
}
