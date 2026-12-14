use crate::neo_error::unified::NeoError;
use crate::neo_types::{Address, ScriptHash};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::oneshot;

use super::WebSocketClient;

/// WebSocket subscription types
///
/// Defines the different types of events that can be subscribed to via WebSocket.
/// Each subscription type provides specific event data tailored to its purpose.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SubscriptionType {
	/// Subscribe to new blocks
	NewBlocks,
	/// Subscribe to new transactions
	NewTransactions,
	/// Subscribe to specific transaction confirmations
	TransactionConfirmation(String),
	/// Subscribe to contract events
	ContractEvents(ScriptHash),
	/// Subscribe to address activity
	AddressActivity(Address),
	/// Subscribe to token transfers
	TokenTransfers { token: ScriptHash, address: Option<Address> },
	/// Subscribe to execution results
	ExecutionResults,
	/// Subscribe to notification events
	Notifications { contract: Option<ScriptHash>, name: Option<String> },
}

/// WebSocket event data
///
/// Contains the actual event payload for different subscription types.
/// The variant used depends on the subscription type that triggered the event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EventData {
	/// New block event
	NewBlock { height: u32, hash: String, timestamp: u64, transactions: Vec<String> },
	/// New transaction event
	NewTransaction { hash: String, sender: String, size: u32, attributes: Vec<serde_json::Value> },
	/// Transaction confirmation event
	TransactionConfirmed { hash: String, block_height: u32, confirmations: u32, vm_state: String },
	/// Contract event
	ContractEvent { contract: String, event_name: String, state: Vec<serde_json::Value> },
	/// Address activity event
	AddressActivity { address: String, transaction: String, action: String, amount: Option<String> },
	/// Token transfer event
	TokenTransfer { from: String, to: String, amount: String, token: String, transaction: String },
	/// Execution result event
	ExecutionResult {
		trigger: String,
		vm_state: String,
		gas_consumed: String,
		stack: Vec<serde_json::Value>,
		notifications: Vec<serde_json::Value>,
	},
	/// Notification event
	Notification { contract: String, event_name: String, state: serde_json::Value },
	/// The event loop gave up reconnecting; no further events will arrive until
	/// `connect()` is called again. Consumers blocking on `recv()` would hang
	/// forever without this signal.
	Disconnected { reason: String },
}

/// WebSocket subscription handle
///
/// Represents an active subscription to blockchain events. The handle can be used
/// to cancel the subscription when it's no longer needed. Dropping the handle
/// will NOT automatically cancel the subscription.
pub struct SubscriptionHandle {
	pub(super) id: String,
	pub(super) subscription_type: SubscriptionType,
	pub(super) cancel_tx: oneshot::Sender<()>,
}

impl SubscriptionHandle {
	/// Get the subscription ID
	pub fn id(&self) -> &str {
		&self.id
	}

	/// Get the subscription type
	pub fn subscription_type(&self) -> &SubscriptionType {
		&self.subscription_type
	}

	/// Cancel the subscription
	pub fn cancel(self) {
		let _ = self.cancel_tx.send(());
	}
}

/// Builder for WebSocket client configuration
pub struct WebSocketClientBuilder {
	url: String,
	reconnect_interval: Duration,
	max_reconnect_attempts: u32,
}

impl WebSocketClientBuilder {
	/// Create a new builder with URL
	pub fn new(url: impl Into<String>) -> Self {
		Self {
			url: url.into(),
			reconnect_interval: Duration::from_secs(5),
			max_reconnect_attempts: 5,
		}
	}

	/// Set reconnection interval
	#[must_use]
	pub fn reconnect_interval(mut self, interval: Duration) -> Self {
		self.reconnect_interval = interval;
		self
	}

	/// Set maximum reconnection attempts
	#[must_use]
	pub fn max_reconnect_attempts(mut self, attempts: u32) -> Self {
		self.max_reconnect_attempts = attempts;
		self
	}

	/// Build the WebSocket client
	pub async fn build(self) -> Result<WebSocketClient, NeoError> {
		let mut client = WebSocketClient::new(&self.url).await?;
		client.set_reconnect_params(self.reconnect_interval, self.max_reconnect_attempts);
		Ok(client)
	}
}
