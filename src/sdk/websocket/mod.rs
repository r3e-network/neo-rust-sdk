//! WebSocket support for real-time blockchain updates
//!
//! For native NeoGo JSON-RPC feeds use [NeoGoStream]. The [WebSocketClient]
//! below is for gateways using custom `subscribe_blocks` and related methods.
//!
//! This module provides comprehensive WebSocket connectivity for Neo blockchain,
//! enabling real-time event subscriptions, transaction monitoring, and live
//! notifications with automatic reconnection and error recovery.
#![allow(missing_docs, missing_debug_implementations)]
//!
//! ## Features
//!
//! - **Real-time Events**: Subscribe to blockchain events as they happen
//! - **Auto-reconnection**: Automatic reconnection with exponential backoff
//! - **Multiple Subscriptions**: Support for 8 different subscription types
//! - **Error Recovery**: Graceful handling of connection issues
//!
//! ## Example
//!
//! ```rust,no_run
//! use neo3::sdk::websocket::{WebSocketClient, SubscriptionType};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     // Connect to WebSocket endpoint
//!     let mut client = WebSocketClient::new("ws://localhost:10332/ws").await?;
//!     client.connect().await?;
//!
//!     // Subscribe to new blocks
//!     let handle = client.subscribe(SubscriptionType::NewBlocks).await?;
//!     
//!     // Process events
//!     if let Some(mut receiver) = client.take_event_receiver() {
//!         while let Some((sub_type, event)) = receiver.recv().await {
//!             println!("Received event: {:?}", event);
//!         }
//!     }
//!     
//!     Ok(())
//! }
//! ```

mod events;
mod neo_go;
#[cfg(test)]
mod tests;
mod types;

pub use neo_go::{NeoGoError, NeoGoEvent, NeoGoFeed, NeoGoStream};
pub use types::{EventData, SubscriptionHandle, SubscriptionType, WebSocketClientBuilder};

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{
	SinkExt, StreamExt,
	stream::{SplitSink, SplitStream},
};
use tokio::net::TcpStream;
use tokio::sync::{RwLock, mpsc, oneshot};
use tokio_tungstenite::{
	MaybeTlsStream, WebSocketStream, connect_async_with_config,
	tungstenite::protocol::{Message, WebSocketConfig},
};

use crate::config::NeoConstants;
use crate::neo_error::unified::{ErrorRecovery, NeoError};
#[cfg(test)]
use crate::neo_types::ScriptHash;
use events::{
	create_subscription_request_static, create_unsubscribe_request_static, process_text_message,
};

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;
type WsWrite = SplitSink<WsStream, Message>;
type WsRead = SplitStream<WsStream>;

fn valid_websocket_url(url: &str) -> bool {
	url::Url::parse(url).is_ok_and(|parsed| {
		matches!(parsed.scheme(), "ws" | "wss")
			&& parsed.host().is_some()
			&& parsed.fragment().is_none()
	})
}

fn limited_websocket_config(max_message_size: usize) -> WebSocketConfig {
	WebSocketConfig::default()
		.max_message_size(Some(max_message_size))
		.max_frame_size(Some(max_message_size))
}

async fn connect_socket(url: &str, max_message_size: usize) -> Result<WsStream, String> {
	let config = limited_websocket_config(max_message_size);
	let connect_fut = connect_async_with_config(url, Some(config), false);
	let connect_result = if let Some(timeout) = NeoConstants::rpc_request_timeout() {
		match tokio::time::timeout(timeout, connect_fut).await {
			Ok(res) => res,
			Err(_) => return Err(format!("timed out after {timeout:?}")),
		}
	} else {
		connect_fut.await
	};
	connect_result.map(|(stream, _)| stream).map_err(|e| e.to_string())
}

/// WebSocket client for real-time blockchain updates
///
/// The main client for establishing WebSocket connections to Neo nodes and
/// managing event subscriptions. Supports automatic reconnection, concurrent
/// subscriptions, and efficient event distribution.
///
/// ## Architecture
///
/// The client uses a background task for event processing, allowing non-blocking
/// operation. Events are distributed through channels to ensure thread safety
/// and efficient message passing.
pub struct WebSocketClient {
	url: String,
	subscriptions: Arc<RwLock<HashMap<String, SubscriptionType>>>,
	event_tx: mpsc::UnboundedSender<(SubscriptionType, EventData)>,
	event_rx: Option<mpsc::UnboundedReceiver<(SubscriptionType, EventData)>>,
	reconnect_interval: Duration,
	max_reconnect_attempts: u32,
	command_tx: Arc<RwLock<Option<mpsc::UnboundedSender<Message>>>>,
	shutdown: Option<oneshot::Sender<()>>,
}

impl WebSocketClient {
	/// Create a new WebSocket client
	///
	/// Creates a client configured for the specified WebSocket URL.
	/// The client is not connected automatically - call `connect()` to establish
	/// the connection.
	///
	/// # Arguments
	///
	/// * `url` - WebSocket URL (must start with ws:// or wss://)
	///
	/// # Errors
	///
	/// Returns an error if the URL is invalid or doesn't use WebSocket protocol
	pub async fn new(url: &str) -> Result<Self, NeoError> {
		if !valid_websocket_url(url) {
			return Err(NeoError::Network {
				message: "Invalid WebSocket URL. Expected a ws or wss endpoint with a host and no fragment".into(),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Check the WebSocket URL format")
					.suggest("Ensure the URL starts with ws:// or wss://")
					.doc("https://docs.neo.org/docs/n3/develop/tool/sdk/websocket"),
			});
		}

		let (event_tx, event_rx) = mpsc::unbounded_channel();

		Ok(Self {
			url: url.to_string(),
			subscriptions: Arc::new(RwLock::new(HashMap::new())),
			event_tx,
			event_rx: Some(event_rx),
			reconnect_interval: Duration::from_secs(5),
			max_reconnect_attempts: 5,
			command_tx: Arc::new(RwLock::new(None)),
			shutdown: None,
		})
	}

	async fn is_connected(&self) -> bool {
		self.command_tx.read().await.as_ref().is_some_and(|tx| !tx.is_closed())
	}

	/// Connect to the WebSocket server
	///
	/// Establishes a connection to the WebSocket endpoint and starts the
	/// background event processing loop. If already connected, this method
	/// will return successfully without creating a duplicate connection.
	///
	/// # Errors
	///
	/// Returns an error if:
	/// - Network connection fails
	/// - Server is unreachable
	/// - WebSocket handshake fails
	pub async fn connect(&mut self) -> Result<(), NeoError> {
		if self.is_connected().await {
			return Ok(());
		}

		let max_message_size = NeoConstants::max_rpc_message_size();
		let ws_stream = connect_socket(self.url.as_str(), max_message_size).await.map_err(|e| {
			NeoError::Network {
				message: format!("Failed to connect to WebSocket: {e}"),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Check network connection")
					.suggest("Verify the WebSocket server is running")
					.suggest("Try a different WebSocket endpoint")
					.retryable(true)
					.retry_after(self.reconnect_interval),
			}
		})?;

		let (command_tx, command_rx) = mpsc::unbounded_channel();
		*self.command_tx.write().await = Some(command_tx);
		self.start_event_loop(ws_stream, command_rx).await;

		// A fresh connection starts with an empty node-side subscription set:
		// re-send every subscription registered on this client, otherwise
		// handles created before a disconnect stay silent forever. Entries are
		// cloned first so sending never holds the map lock.
		let pending: Vec<(String, SubscriptionType)> = {
			let subs = self.subscriptions.read().await;
			subs.iter().map(|(id, sub_type)| (id.clone(), sub_type.clone())).collect()
		};
		for (id, sub_type) in pending {
			let request = self.create_subscription_request(&sub_type, &id);
			if let Err(e) = self.send_message(request).await {
				tracing::warn!(subscription_id = %id, error = %e, "Failed to restore subscription");
			}
		}

		Ok(())
	}

	/// Disconnect from the WebSocket server
	pub async fn disconnect(&mut self) -> Result<(), NeoError> {
		let tx = self.command_tx.write().await.take();
		if let Some(shutdown) = self.shutdown.take() {
			let _ = shutdown.send(());
			if let Some(tx) = tx {
				tx.closed().await;
			}
		}

		Ok(())
	}

	/// Subscribe to blockchain events
	///
	/// Creates a new subscription for the specified event type. Multiple
	/// subscriptions of the same type are allowed and will receive duplicate
	/// events. The subscription remains active until explicitly cancelled
	/// or the connection is lost.
	///
	/// # Arguments
	///
	/// * `subscription_type` - The type of events to subscribe to
	///
	/// # Returns
	///
	/// A `SubscriptionHandle` that can be used to cancel the subscription
	///
	/// # Errors
	///
	/// Returns an error if the subscription request fails to send
	pub async fn subscribe(
		&mut self,
		subscription_type: SubscriptionType,
	) -> Result<SubscriptionHandle, NeoError> {
		// Ensure we're connected
		if !self.is_connected().await {
			self.connect().await?;
		}

		let subscription_id = self.generate_subscription_id();

		// Register subscription before sending so early server events are never dropped;
		// roll back if queuing/sending the subscription request fails.
		{
			let mut subs = self.subscriptions.write().await;
			subs.insert(subscription_id.clone(), subscription_type.clone());
		}

		let request = self.create_subscription_request(&subscription_type, &subscription_id);
		if let Err(err) = self.send_message(request).await {
			let mut subs = self.subscriptions.write().await;
			subs.remove(&subscription_id);
			return Err(err);
		}

		// Create cancellation channel
		let (cancel_tx, cancel_rx) = oneshot::channel();

		let subscriptions = Arc::downgrade(&self.subscriptions);
		let subscription_id_for_task = subscription_id.clone();
		let command_tx = Arc::downgrade(&self.command_tx);
		tokio::spawn(async move {
			// Dropping the handle should NOT cancel the subscription.
			if cancel_rx.await.is_err() {
				return;
			}

			let Some(subscriptions) = subscriptions.upgrade() else { return };
			let removed = subscriptions.write().await.remove(&subscription_id_for_task).is_some();
			if !removed {
				return;
			}

			let Some(command_tx) = command_tx.upgrade() else { return };
			let guard = command_tx.read().await;
			let Some(tx) = guard.as_ref() else {
				return;
			};

			let request = create_unsubscribe_request_static(&subscription_id_for_task);
			let _ = tx.send(Message::Text(request.into()));
		});

		Ok(SubscriptionHandle { id: subscription_id, subscription_type, cancel_tx })
	}

	/// Unsubscribe from blockchain events
	pub async fn unsubscribe(&mut self, handle: SubscriptionHandle) -> Result<(), NeoError> {
		// Remove from subscriptions
		{
			let mut subs = self.subscriptions.write().await;
			subs.remove(&handle.id);
		}

		// Send unsubscribe request
		if self.is_connected().await {
			let request = self.create_unsubscribe_request(&handle.id);
			self.send_message(request).await?;
		}

		Ok(())
	}

	/// Get event receiver
	pub fn take_event_receiver(
		&mut self,
	) -> Option<mpsc::UnboundedReceiver<(SubscriptionType, EventData)>> {
		self.event_rx.take()
	}

	/// Set reconnection parameters
	pub fn set_reconnect_params(&mut self, interval: Duration, max_attempts: u32) {
		self.reconnect_interval = interval;
		self.max_reconnect_attempts = max_attempts;
	}

	#[cfg(test)]
	pub(super) fn parse_event(json: &serde_json::Value) -> Result<Option<EventData>, NeoError> {
		events::parse_event(json)
	}

	#[cfg(test)]
	pub(super) async fn process_text_message(
		text: &str,
		max_message_size: usize,
		subscriptions: &Arc<RwLock<HashMap<String, SubscriptionType>>>,
		event_tx: &mpsc::UnboundedSender<(SubscriptionType, EventData)>,
	) -> Result<(), NeoError> {
		events::process_text_message(text, max_message_size, subscriptions, event_tx).await
	}

	#[cfg(test)]
	pub(super) fn create_subscription_request_static(
		sub_type: &SubscriptionType,
		id: &str,
	) -> String {
		events::create_subscription_request_static(sub_type, id)
	}

	/// Start the event processing loop
	async fn start_event_loop(
		&mut self,
		ws_stream: WsStream,
		mut command_rx: mpsc::UnboundedReceiver<Message>,
	) {
		let subscriptions = self.subscriptions.clone();
		let event_tx = self.event_tx.clone();
		// The client alone owns the shutdown sender. Dropping it cancels even a
		// pending handshake, backoff or socket write, without retaining the client.
		let (shutdown_tx, shutdown_rx) = oneshot::channel();
		self.shutdown = Some(shutdown_tx);
		let reconnect_interval = self.reconnect_interval;
		let max_reconnect_attempts = self.max_reconnect_attempts;
		let url = self.url.clone();

		tokio::spawn(async move {
			let mut reconnect_attempts = 0;
			let mut sent_subscriptions = HashSet::<String>::new();
			let max_message_size = NeoConstants::max_rpc_message_size();
			let (mut ws_write, mut ws_read) = ws_stream.split();

			let run = async {
				loop {
					tokio::select! { biased;
						cmd = command_rx.recv() => match cmd {
							Some(msg) => {
								handle_outbound_command(msg, &mut ws_write, &mut sent_subscriptions).await;
							}
							None => break,
						},
						next = ws_read.next() => {
							let should_reconnect = handle_inbound_message(
								next,
								max_message_size,
								&subscriptions,
								&event_tx,
								&mut ws_write,
								&mut reconnect_attempts,
							).await;

							if !should_reconnect {
								continue;
							}

							sent_subscriptions.clear();
							if let Some((new_write, new_read)) = reconnect_with_backoff(
								&url,
								max_message_size,
								reconnect_interval,
								max_reconnect_attempts,
								&mut reconnect_attempts,
								&subscriptions,
								&mut sent_subscriptions,
							).await {
								ws_write = new_write;
								ws_read = new_read;
							} else {
								tracing::warn!(
									attempts = reconnect_attempts,
									max_attempts = max_reconnect_attempts,
									"Max reconnection attempts reached, stopping event loop"
								);
								command_rx.close();
								let _ = event_tx.send((
									SubscriptionType::NewBlocks,
									EventData::Disconnected {
										reason: format!(
											"gave up reconnecting after {} failed attempts",
											max_reconnect_attempts
										),
									},
								));
								break;
							}
						}
					}
				}
			};
			tokio::select! {
				biased;
				_ = shutdown_rx => {},
				_ = run => {},
			}
			let _ = tokio::time::timeout(Duration::from_secs(1), ws_write.close()).await;
		});
	}

	/// Send a message through the WebSocket
	async fn send_message(&mut self, message: String) -> Result<(), NeoError> {
		if message.len() > NeoConstants::max_rpc_message_size() {
			return Err(NeoError::Network {
				message: "WebSocket message too large".to_string(),
				source: None,
				recovery: ErrorRecovery::new()
					.suggest("Reduce message size")
					.suggest("If needed, increase NEO3_MAX_RPC_MESSAGE_SIZE (bytes)"),
			});
		}

		let guard = self.command_tx.read().await;
		let Some(tx) = guard.as_ref() else {
			return Err(NeoError::Network {
				message: "WebSocket not connected".to_string(),
				source: None,
				recovery: ErrorRecovery::new().suggest("Call connect() before sending messages"),
			});
		};

		tx.send(Message::Text(message.into())).map_err(|e| NeoError::Network {
			message: format!("Failed to queue WebSocket message: {}", e),
			source: None,
			recovery: ErrorRecovery::new().suggest("Check WebSocket connection").retryable(true),
		})?;

		Ok(())
	}

	/// Generate a unique subscription ID
	fn generate_subscription_id(&self) -> String {
		use rand::Rng;
		let mut rng = rand::rng();
		format!("sub_{:016x}", rng.random::<u64>())
	}

	/// Create subscription request message
	fn create_subscription_request(&self, sub_type: &SubscriptionType, id: &str) -> String {
		create_subscription_request_static(sub_type, id)
	}

	/// Create unsubscribe request message
	fn create_unsubscribe_request(&self, id: &str) -> String {
		create_unsubscribe_request_static(id)
	}
}

async fn handle_outbound_command(
	msg: Message,
	ws_write: &mut WsWrite,
	sent_subscriptions: &mut HashSet<String>,
) {
	let mut subscribe_id = None;
	let mut unsubscribe_id = None;

	if let Message::Text(text) = &msg
		&& let Ok(json) = serde_json::from_str::<serde_json::Value>(text)
		&& let Some(method) = json.get("method").and_then(|m| m.as_str())
	{
		if method.starts_with("subscribe_") {
			subscribe_id = json.get("id").and_then(|id| id.as_str()).map(ToString::to_string);
		} else if method == "unsubscribe" {
			unsubscribe_id = json
				.get("params")
				.and_then(|p| p.as_array())
				.and_then(|a| a.first())
				.and_then(|v| v.as_str())
				.map(ToString::to_string);
		}
	}

	if let Some(id) = &subscribe_id
		&& sent_subscriptions.contains(id)
	{
		return;
	}

	if let Err(e) = ws_write.send(msg).await {
		tracing::warn!(error = %e, "WebSocket send error");
	} else {
		if let Some(id) = subscribe_id {
			sent_subscriptions.insert(id);
		}
		if let Some(id) = unsubscribe_id {
			sent_subscriptions.remove(&id);
		}
	}
}

async fn handle_inbound_message(
	next: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>,
	max_message_size: usize,
	subscriptions: &Arc<RwLock<HashMap<String, SubscriptionType>>>,
	event_tx: &mpsc::UnboundedSender<(SubscriptionType, EventData)>,
	ws_write: &mut WsWrite,
	reconnect_attempts: &mut u32,
) -> bool {
	match next {
		Some(Ok(msg)) => {
			if !matches!(msg, Message::Close(_)) {
				*reconnect_attempts = 0;
			}
			match msg {
				Message::Text(text) => {
					if let Err(e) =
						process_text_message(&text, max_message_size, subscriptions, event_tx).await
					{
						tracing::warn!(error = %e, "Error processing WebSocket message");
					}
					false
				},
				Message::Ping(data) => {
					if let Err(e) = ws_write.send(Message::Pong(data)).await {
						tracing::warn!(error = %e, "Failed to send Pong");
					}
					false
				},
				Message::Close(frame) => {
					tracing::info!(?frame, "WebSocket closed");
					true
				},
				_ => false,
			}
		},
		Some(Err(e)) => {
			tracing::warn!(error = %e, "WebSocket error");
			true
		},
		None => {
			tracing::info!("WebSocket connection closed");
			true
		},
	}
}

async fn reconnect_with_backoff(
	url: &str,
	max_message_size: usize,
	reconnect_interval: Duration,
	max_reconnect_attempts: u32,
	reconnect_attempts: &mut u32,
	subscriptions: &Arc<RwLock<HashMap<String, SubscriptionType>>>,
	sent_subscriptions: &mut HashSet<String>,
) -> Option<(WsWrite, WsRead)> {
	while *reconnect_attempts < max_reconnect_attempts {
		*reconnect_attempts += 1;
		tracing::info!(
			attempt = *reconnect_attempts,
			max_attempts = max_reconnect_attempts,
			"Attempting WebSocket reconnection"
		);

		let delay = super::retry::backoff_delay(reconnect_interval, *reconnect_attempts);
		tokio::time::sleep(delay).await;

		match connect_socket(url, max_message_size).await {
			Ok(new_ws) => {
				let (mut ws_write, ws_read) = new_ws.split();
				tracing::info!("WebSocket reconnected successfully");

				// Resubscribe to all active subscriptions.
				// Clone the entries first: sending on the socket
				// must not hold the map lock, or cancel and
				// unsubscribe writers stall.
				let pending: Vec<(String, SubscriptionType)> = {
					let subs = subscriptions.read().await;
					subs.iter()
						.filter(|(id, _)| !sent_subscriptions.contains(*id))
						.map(|(id, sub_type)| (id.clone(), sub_type.clone()))
						.collect()
				};
				for (id, sub_type) in pending {
					let request = create_subscription_request_static(&sub_type, &id);
					if let Err(e) = ws_write.send(Message::Text(request.into())).await {
						tracing::warn!(
							subscription_id = %id,
							error = %e,
							"Failed to resubscribe"
						);
					} else {
						sent_subscriptions.insert(id);
					}
				}
				return Some((ws_write, ws_read));
			},
			Err(e) => {
				tracing::warn!(error = %e, "WebSocket reconnection failed");
			},
		}
	}
	None
}
