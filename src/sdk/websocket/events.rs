//! WebSocket JSON-RPC message parsing and subscription payload builders.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{RwLock, mpsc};

use super::types::{EventData, SubscriptionType};
use crate::neo_error::unified::{ErrorRecovery, NeoError};

fn event_field_error(message: impl Into<String>) -> NeoError {
	NeoError::Network {
		message: message.into(),
		source: None,
		recovery: ErrorRecovery::new()
			.suggest("Inspect the raw event payload from the node")
			.suggest("Verify the node matches the expected WebSocket schema"),
	}
}

pub(super) async fn process_text_message(
	text: &str,
	max_message_size: usize,
	subscriptions: &Arc<RwLock<HashMap<String, SubscriptionType>>>,
	event_tx: &mpsc::UnboundedSender<(SubscriptionType, EventData)>,
) -> Result<(), NeoError> {
	if text.len() > max_message_size {
		return Err(NeoError::Network {
			message: format!("WebSocket message exceeded {} bytes", max_message_size),
			source: None,
			recovery: ErrorRecovery::new(),
		});
	}

	let json: serde_json::Value = serde_json::from_str(text).map_err(|e| NeoError::Network {
		message: format!("Failed to parse WebSocket message: {}", e),
		source: None,
		recovery: ErrorRecovery::new(),
	})?;

	// Parse event and subscription ID
	if let Some(event_data) = parse_event(&json)?
		&& let Some(sub_id) = json.get("subscription").and_then(|s| s.as_str())
	{
		let subs = subscriptions.read().await;
		if let Some(sub_type) = subs.get(sub_id) {
			let _ = event_tx.send((sub_type.clone(), event_data));
		}
	}

	Ok(())
}

/// Parse event from JSON
pub(super) fn parse_event(json: &serde_json::Value) -> Result<Option<EventData>, NeoError> {
	let event_type = json.get("type").and_then(|t| t.as_str()).unwrap_or("");

	let required_str = |field: &str| -> Result<String, NeoError> {
		json.get(field).and_then(|v| v.as_str()).map(str::to_string).ok_or_else(|| {
			event_field_error(format!(
				"WebSocket event '{event_type}' missing or invalid '{field}' field"
			))
		})
	};

	let required_u32 = |field: &str| -> Result<u32, NeoError> {
		json.get(field)
			.and_then(|v| v.as_u64())
			.and_then(|v| u32::try_from(v).ok())
			.ok_or_else(|| {
				event_field_error(format!(
					"WebSocket event '{event_type}' missing or invalid '{field}' field"
				))
			})
	};

	let required_u64 = |field: &str| -> Result<u64, NeoError> {
		json.get(field).and_then(|v| v.as_u64()).ok_or_else(|| {
			event_field_error(format!(
				"WebSocket event '{event_type}' missing or invalid '{field}' field"
			))
		})
	};

	let event_data = match event_type {
		"block_added" => Some(EventData::NewBlock {
			height: required_u32("height")?,
			hash: required_str("hash")?,
			timestamp: required_u64("timestamp")?,
			transactions: json
				.get("transactions")
				.and_then(|t| t.as_array())
				.ok_or_else(|| {
					event_field_error(
						"WebSocket event 'block_added' missing or invalid 'transactions' field",
					)
				})?
				.iter()
				.map(|value| {
					value.as_str().map(str::to_string).ok_or_else(|| {
						event_field_error(
							"WebSocket event 'block_added' contains non-string transaction id",
						)
					})
				})
				.collect::<Result<Vec<_>, _>>()?,
		}),
		"transaction_added" => Some(EventData::NewTransaction {
			hash: required_str("hash")?,
			sender: required_str("sender")?,
			size: required_u32("size")?,
			attributes: json.get("attributes").and_then(|a| a.as_array()).cloned().ok_or_else(
				|| {
					event_field_error(
						"WebSocket event 'transaction_added' missing or invalid 'attributes' field",
					)
				},
			)?,
		}),
		"transaction_confirmed" => Some(EventData::TransactionConfirmed {
			hash: required_str("hash")?,
			block_height: required_u32("block_height")?,
			confirmations: required_u32("confirmations")?,
			vm_state: required_str("vm_state")?,
		}),
		"notification" => Some(EventData::Notification {
			contract: required_str("contract")?,
			event_name: required_str("event_name")?,
			state: json.get("state").cloned().ok_or_else(|| {
				event_field_error("WebSocket event 'notification' missing 'state' field")
			})?,
		}),
		"contract_event" => Some(EventData::ContractEvent {
			contract: required_str("contract")?,
			event_name: required_str("event_name")?,
			state: json.get("state").and_then(|s| s.as_array()).cloned().unwrap_or_default(),
		}),
		"address_activity" => Some(EventData::AddressActivity {
			address: required_str("address")?,
			transaction: required_str("transaction")?,
			action: required_str("action")?,
			amount: json.get("amount").and_then(|v| v.as_str()).map(str::to_string),
		}),
		"token_transfer" => Some(EventData::TokenTransfer {
			from: required_str("from")?,
			to: required_str("to")?,
			amount: required_str("amount")?,
			token: required_str("token")?,
			transaction: required_str("transaction")?,
		}),
		"execution_result" => Some(EventData::ExecutionResult {
			trigger: required_str("trigger")?,
			vm_state: required_str("vm_state")?,
			gas_consumed: required_str("gas_consumed")?,
			stack: json.get("stack").and_then(|s| s.as_array()).cloned().unwrap_or_default(),
			notifications: json
				.get("notifications")
				.and_then(|n| n.as_array())
				.cloned()
				.unwrap_or_default(),
		}),
		_ => None,
	};

	Ok(event_data)
}

/// Static version of create_subscription_request for use in spawned tasks
pub(super) fn create_subscription_request_static(sub_type: &SubscriptionType, id: &str) -> String {
	let method = match sub_type {
		SubscriptionType::NewBlocks => "subscribe_blocks",
		SubscriptionType::NewTransactions => "subscribe_transactions",
		SubscriptionType::TransactionConfirmation(_) => "subscribe_tx_confirmation",
		SubscriptionType::ContractEvents(_) => "subscribe_contract_events",
		SubscriptionType::AddressActivity(_) => "subscribe_address_activity",
		SubscriptionType::TokenTransfers { .. } => "subscribe_token_transfers",
		SubscriptionType::ExecutionResults => "subscribe_execution_results",
		SubscriptionType::Notifications { .. } => "subscribe_notifications",
	};

	let params = match sub_type {
		SubscriptionType::TransactionConfirmation(hash) => serde_json::json!([hash]),
		SubscriptionType::ContractEvents(contract) => serde_json::json!([contract]),
		SubscriptionType::AddressActivity(address) => serde_json::json!([address.to_string()]),
		SubscriptionType::TokenTransfers { token, address } => {
			if let Some(addr) = address {
				serde_json::json!([token, addr.to_string()])
			} else {
				serde_json::json!([token])
			}
		},
		SubscriptionType::Notifications { contract, name } => {
			let mut params = vec![];
			if let Some(c) = contract {
				params.push(serde_json::json!(c));
			}
			if let Some(n) = name {
				params.push(serde_json::json!(n));
			}
			serde_json::json!(params)
		},
		_ => serde_json::json!([]),
	};

	serde_json::json!({
		"jsonrpc": "2.0",
		"method": method,
		"params": params,
		"id": id,
	})
	.to_string()
}

pub(super) fn create_unsubscribe_request_static(id: &str) -> String {
	serde_json::json!({
		"jsonrpc": "2.0",
		"method": "unsubscribe",
		"params": [id],
		"id": format!("unsub_{}", id),
	})
	.to_string()
}
