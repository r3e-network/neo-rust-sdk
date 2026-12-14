//! # NEP-27 Contract Event Queries
//!
//! This module provides a dedicated, chainable query-builder API for retrieving
//! [NEP-27](https://github.com/neo-project/proposals/blob/master/nep-27.mdk)
//! contract events (notifications) emitted by a smart contract.
//!
//! Neo's JSON-RPC surface does not expose a single "events by contract + block
//! range" endpoint. Instead, notifications are embedded inside the application log
//! of each transaction ([`get_application_log`](crate::neo_clients::APITrait::get_application_log)). [`ContractEventQuery`] builds on
//! the existing [`RpcClient`] / [`APITrait`](crate::neo_clients::APITrait) primitives (`getblock` and
//! `getapplicationlog`) to scan a block range, decode every transaction's
//! application log, and return only the notifications that match the requested
//! contract script hash and (optionally) event name.
//!
//! Because the query is built on top of the shared RPC client rather than
//! duplicating transport logic, it works transparently with any
//! [`JsonRpcProvider`] — HTTP, WebSocket, or the in-memory `MockProvider` used in
//! tests.
//!
//! ## Example
//!
//! ```no_run
//! use neo3::neo_clients::{HttpProvider, RpcClient};
//! use neo3::neo_contract::ContractEventQuery;
//! use neo3::neo_types::ScriptHash;
//! use std::str::FromStr;
//!
//! async fn transfer_events() -> Result<(), Box<dyn std::error::Error>> {
//!     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
//!     let client = RpcClient::new(provider);
//!
//!     let gas = ScriptHash::from_str("0xd2a4cff31913016155e38e474a2c06d08be276cf")?;
//!
//!     // Read up to 50 GAS transfers from successful transactions.
//!     let events = ContractEventQuery::new(gas)
//!         .successful_only()
//!         .event_name("Transfer")
//!         .block_range(100, 200)
//!         .limit(50)
//!         .execute_records(&client)
//!         .await?;
//!
//!     for record in events {
//!         let (tx, execution, notification) = record.position();
//!         println!("block {} tx {tx:#x} execution {execution} notification {notification}",
//!             record.event.block_index);
//!     }
//!     Ok(())
//! }
//! ```

use super::{
	EventCursor,
	event_cursor::{EventFilter, EventQueryOptions, impl_event_query_options},
};
use primitive_types::{H160, H256};
use serde::{Deserialize, Serialize};

use crate::neo_builder::script_hash_from_uint160;
use crate::{
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::ContractError,
	neo_protocol::{ApplicationLog, LogNotification},
	neo_types::StackItem,
};

/// A notification with its execution index and the outcome of the whole log.
///
/// Notification indexes restart at zero for each execution. Use [Self::position]
/// to distinguish two identical notifications in a single transaction. The JSON
/// form adds `execution_index` and `log_successful` to the event fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventRecord {
	/// Zero-based position in the unfiltered application log.
	pub execution_index: usize,
	/// True if every execution halted without an exception. A contract can
	/// still return false. See [ApplicationLog::is_successful].
	pub log_successful: bool,
	/// The notification and its location within the execution.
	#[serde(flatten)]
	pub event: ContractEventResult,
}

impl EventRecord {
	/// Transaction ID, execution index and notification index, in that order.
	/// This key identifies an event within a stable chain on one network.
	#[must_use]
	pub fn position(&self) -> (H256, usize, usize) {
		(self.event.tx_hash, self.execution_index, self.event.notification_index)
	}
}

pub(super) fn records_from_log(
	block_index: u32,
	log: &ApplicationLog,
	successful_only: bool,
	matches: impl Fn(&LogNotification) -> bool,
) -> Result<Vec<EventRecord>, ContractError> {
	let tx_hash = log.transaction_hash().ok_or_else(|| {
		ContractError::InvalidResponse("Expected a transaction application log".into())
	})?;
	log.validate_transaction(tx_hash).map_err(ContractError::InvalidResponse)?;
	if log.executions.is_empty() {
		return Err(ContractError::InvalidResponse(format!(
			"Empty application log for transaction {tx_hash:#x} in block {block_index}"
		)));
	}
	Ok(matching_records(tx_hash, block_index, log, successful_only, matches).collect())
}

pub(super) fn matching_records<'a>(
	tx_hash: H256,
	block_index: u32,
	log: &'a ApplicationLog,
	successful_only: bool,
	matches: impl Fn(&LogNotification) -> bool + 'a,
) -> impl Iterator<Item = EventRecord> + 'a {
	let log_successful = log.is_successful();
	let executions = if successful_only && !log_successful { &[][..] } else { &log.executions[..] };
	executions
		.iter()
		.enumerate()
		.flat_map(|(execution_index, execution)| {
			execution
				.notifications
				.iter()
				.enumerate()
				.map(move |(index, notification)| (execution_index, index, notification))
		})
		.filter(move |(_, _, notification)| matches(notification))
		.map(move |(execution_index, index, notification)| EventRecord {
			execution_index,
			log_successful,
			event: ContractEventResult::from_notification(
				notification,
				tx_hash,
				block_index,
				index,
			),
		})
}

/// A single NEP-27 contract event notification, paired with the chain context
/// (transaction hash and block index) in which it was emitted.
///
/// This is the typed result returned by [`ContractEventQuery::execute`]. It
/// mirrors the on-chain [`LogNotification`] payload (`contract`, `event_name`,
/// `state`) while adding the location metadata that callers typically need to
/// correlate an event with the transaction that produced it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractEventResult {
	/// The script hash of the contract that emitted the notification.
	#[serde(deserialize_with = "crate::neo_protocol::deserialize_rpc_script_hash")]
	pub contract: H160,
	/// The name of the emitted event (for example `"Transfer"`).
	pub event_name: String,
	/// The event payload, as an arbitrary NeoVM [`StackItem`].
	#[serde(deserialize_with = "crate::neo_types::deserialize_event_state")]
	pub state: StackItem,
	/// The hash of the transaction whose application log contained this event.
	#[serde(deserialize_with = "crate::neo_protocol::deserialize_rpc_hash")]
	pub tx_hash: H256,
	/// The index of the block that included the transaction.
	pub block_index: u32,
	/// The position within one execution. For logs with multiple executions,
	/// use [EventRecord::position] to distinguish notifications across them.
	pub notification_index: usize,
}

impl ContractEventResult {
	/// Creates a new [`ContractEventResult`] from its raw components.
	pub fn new(
		contract: H160,
		event_name: String,
		state: StackItem,
		tx_hash: H256,
		block_index: u32,
		notification_index: usize,
	) -> Self {
		Self { contract, event_name, state, tx_hash, block_index, notification_index }
	}

	/// Builds a result from a decoded [`LogNotification`] plus its chain context.
	fn from_notification(
		notification: &LogNotification,
		tx_hash: H256,
		block_index: u32,
		notification_index: usize,
	) -> Self {
		Self {
			contract: script_hash_from_uint160(&notification.contract),
			event_name: notification.event_name.clone(),
			state: notification.state.clone(),
			tx_hash,
			block_index,
			notification_index,
		}
	}
}

/// A chainable builder for querying NEP-27 contract events over JSON-RPC.
///
/// Filters supported:
/// - **contract script hash** (required) — only notifications emitted by this
///   contract are returned.
/// - **event name** (optional) — when set, only notifications whose `eventname`
///   matches exactly are returned; when unset, all events of the contract match.
/// - **block range** (required by [`execute`](Self::execute)) — the inclusive
///   `from..=to` span of blocks to scan.
/// - **limit** (optional) — an early-exit cap on the number of results.
/// - **pagination** (optional) — skip matches with [Self::offset], then fetch
///   pages with [Self::page_size] and [Self::cursor].
///
/// Construct with [`ContractEventQuery::new`], chain the filter setters, then run
/// [`execute`](Self::execute) against an [`RpcClient`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContractEventQuery {
	contract: H160,
	pub(super) options: EventQueryOptions,
}

impl ContractEventQuery {
	/// Starts a new query for events emitted by `contract`.
	pub fn new(contract: H160) -> Self {
		Self { contract, ..Default::default() }
	}

	impl_event_query_options!(options);

	/// The contract script hash this query targets.
	pub fn contract(&self) -> H160 {
		self.contract
	}

	/// Returns `true` when `notification` matches this query's contract and
	/// (optional) event-name filters.
	///
	/// This is the pure predicate used during scanning and is exposed so callers
	/// can filter notifications they obtained through other means (for example a
	/// WebSocket subscription) using the exact same rules.
	pub fn matches(&self, notification: &LogNotification) -> bool {
		// The node models the emitting contract as its canonical `UInt160`.
		if script_hash_from_uint160(&notification.contract) != self.contract {
			return false;
		}
		match &self.options.event_name {
			Some(name) => notification.event_name == *name,
			None => true,
		}
	}

	/// Extracts every matching event from a decoded [`ApplicationLog`], tagging
	/// each with the supplied `tx_hash` and `block_index`.
	///
	/// This performs no I/O: it is the response-parsing half of the query and can
	/// be reused on logs fetched independently of [`execute`](Self::execute).
	pub fn collect_from_log(
		&self,
		tx_hash: H256,
		block_index: u32,
		log: &ApplicationLog,
	) -> Vec<ContractEventResult> {
		matching_records(tx_hash, block_index, log, self.options.successful_only, |n| {
			self.matches(n)
		})
		.map(|record| record.event)
		.collect()
	}

	/// Extract matching records from a transaction log without making RPC calls.
	/// Uses the ID from the log. The caller supplies the block index. As with
	/// [Self::collect_from_log], range, offset and result limits do not apply.
	///
	/// Returns an error for a missing transaction ID, block log, unexpected
	/// trigger or empty execution list.
	pub fn records_from_log(
		&self,
		block_index: u32,
		log: &ApplicationLog,
	) -> Result<Vec<EventRecord>, ContractError> {
		records_from_log(block_index, log, self.options.successful_only, |n| self.matches(n))
	}

	/// Executes the query against `client`, scanning the configured block range.
	///
	/// For each block the client extracts transaction hashes in block order
	/// and validates the transaction ID of each application log. Each log
	/// is decoded and filtered. Scanning stops early once
	/// the smaller of [Self::limit] and [Self::page_size] has been reached.
	/// With neither set, the complete range is scanned. Use [Self::cursor]
	/// to read further pages without rescanning earlier blocks.
	///
	/// # Errors
	///
	/// Returns [`ContractError::InvalidArgError`] if the block range is missing or
	/// inverted, or a wrapped [`ContractError::ProviderError`] if any RPC call
	/// fails. An empty execution list returns [ContractError::InvalidResponse].
	pub async fn execute<P>(
		&self,
		client: &RpcClient<P>,
	) -> Result<Vec<ContractEventResult>, ContractError>
	where
		P: JsonRpcProvider,
	{
		self.cursor(client)?
			.read_page(self.options.page_size.unwrap_or(usize::MAX))
			.await
	}

	/// Run [Self::execute] with the execution index and log outcome included.
	/// Filters, offset, page size and limit apply exactly as in [Self::execute].
	/// For multiple pages, use [EventCursor::next_records].
	pub async fn execute_records<P: JsonRpcProvider>(
		&self,
		client: &RpcClient<P>,
	) -> Result<Vec<EventRecord>, ContractError> {
		self.cursor(client)?
			.read_records(self.options.page_size.unwrap_or(usize::MAX))
			.await
	}

	/// Create a reusable cursor without making a request. The default page size
	/// is 100 events. Each call to [EventCursor::next_page] continues where the
	/// previous page stopped. The limit is shared across all pages.
	///
	/// Returns [ContractError::InvalidArgError] for a missing or inverted range.
	pub fn cursor<'a, P: JsonRpcProvider>(
		&self,
		client: &'a RpcClient<P>,
	) -> Result<EventCursor<'a, P>, ContractError> {
		let range = self.options.validated_range("ContractEventQuery")?;
		Ok(EventCursor::new(
			client,
			EventFilter::Contract(self.clone()),
			range,
			self.options.offset,
			self.options.limit,
			self.options.page_size,
		))
	}
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
