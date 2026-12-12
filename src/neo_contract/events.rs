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

use super::{EventCursor, event_cursor::EventFilter};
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
	event_name: Option<String>,
	from_block: Option<u32>,
	to_block: Option<u32>,
	limit: Option<usize>,
	offset: Option<usize>,
	page_size: Option<usize>,
	pub(super) successful_only: bool,
}

impl ContractEventQuery {
	/// Starts a new query for events emitted by `contract`.
	pub fn new(contract: H160) -> Self {
		Self { contract, ..Default::default() }
	}

	/// Restricts results to a single event name (for example `"Transfer"`).
	pub fn event_name(mut self, name: impl Into<String>) -> Self {
		self.event_name = Some(name.into());
		self
	}

	/// Include notifications only when every execution halted without an exception.
	///
	/// By default notifications from faulted transactions are also returned.
	/// This filter applies before pagination and to [`Self::collect_from_log`].
	/// It requires the whole log, so matching an individual notification is unchanged.
	#[must_use]
	pub fn successful_only(mut self) -> Self {
		self.successful_only = true;
		self
	}

	/// Sets the inclusive block range `from..=to` to scan.
	pub fn block_range(mut self, from: u32, to: u32) -> Self {
		self.from_block = Some(from);
		self.to_block = Some(to);
		self
	}

	/// Sets the first (inclusive) block of the scan range.
	pub fn from_block(mut self, from: u32) -> Self {
		self.from_block = Some(from);
		self
	}

	/// Sets the last (inclusive) block of the scan range.
	pub fn to_block(mut self, to: u32) -> Self {
		self.to_block = Some(to);
		self
	}

	/// Caps the number of returned events, stopping the scan early once reached.
	pub fn limit(mut self, limit: usize) -> Self {
		self.limit = Some(limit);
		self
	}

	/// Skip this many matching events once, before collecting the first page.
	pub fn offset(mut self, offset: usize) -> Self {
		self.offset = Some(offset);
		self
	}

	/// Return up to this many events in a page. A zero size makes no requests.
	pub fn page_size(mut self, size: usize) -> Self {
		self.page_size = Some(size);
		self
	}

	/// The pagination offset, if configured.
	pub fn pagination_offset(&self) -> Option<usize> {
		self.offset
	}

	/// The page size, if configured.
	pub fn page_size_value(&self) -> Option<usize> {
		self.page_size
	}

	/// The contract script hash this query targets.
	pub fn contract(&self) -> H160 {
		self.contract
	}

	/// The event-name filter, if any.
	pub fn event_name_filter(&self) -> Option<&str> {
		self.event_name.as_deref()
	}

	/// The inclusive lower bound of the block range, if set.
	pub fn from_block_index(&self) -> Option<u32> {
		self.from_block
	}

	/// The inclusive upper bound of the block range, if set.
	pub fn to_block_index(&self) -> Option<u32> {
		self.to_block
	}

	/// The result cap, if set.
	pub fn result_limit(&self) -> Option<usize> {
		self.limit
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
		match &self.event_name {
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
		matching_records(tx_hash, block_index, log, self.successful_only, |n| self.matches(n))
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
		records_from_log(block_index, log, self.successful_only, |n| self.matches(n))
	}

	/// Validates the configured block range, returning the inclusive bounds.
	fn validated_range(&self) -> Result<(u32, u32), ContractError> {
		let from = self.from_block.ok_or_else(|| {
			ContractError::InvalidArgError(
				"ContractEventQuery requires a starting block; call from_block(..) or \
				 block_range(..) before execute(..)"
					.to_string(),
			)
		})?;
		let to = self.to_block.ok_or_else(|| {
			ContractError::InvalidArgError(
				"ContractEventQuery requires an ending block; call to_block(..) or \
				 block_range(..) before execute(..)"
					.to_string(),
			)
		})?;
		if from > to {
			return Err(ContractError::InvalidArgError(format!(
				"Invalid block range: start block {from} is greater than end block {to}"
			)));
		}
		Ok((from, to))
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
		self.cursor(client)?.read_page(self.page_size.unwrap_or(usize::MAX)).await
	}

	/// Run [Self::execute] with the execution index and log outcome included.
	/// Filters, offset, page size and limit apply exactly as in [Self::execute].
	/// For multiple pages, use [EventCursor::next_records].
	pub async fn execute_records<P: JsonRpcProvider>(
		&self,
		client: &RpcClient<P>,
	) -> Result<Vec<EventRecord>, ContractError> {
		self.cursor(client)?.read_records(self.page_size.unwrap_or(usize::MAX)).await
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
		let range = self.validated_range()?;
		Ok(EventCursor::new(
			client,
			EventFilter::Contract(self.clone()),
			range,
			self.offset,
			self.limit,
			self.page_size,
		))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		neo_builder::{uint160_from_script_hash, uint256_from_h256},
		neo_clients::{MockProvider, RpcClient},
		neo_protocol::{Execution, NeoBlock, RTransaction},
	};
	use neo3_primitives::TriggerType;
	use neo3_rpc_client::models::RpcApplicationLog;
	use neo3_vm::VmState;
	use serde_json::json;
	use std::str::FromStr;

	fn sample_contract() -> H160 {
		H160::repeat_byte(0xef)
	}

	fn notification(contract: H160, event_name: &str) -> LogNotification {
		LogNotification {
			contract: uint160_from_script_hash(&contract),
			event_name: event_name.to_string(),
			state: StackItem::Null,
		}
	}

	fn application_log(tx_hash: H256, notifications: Vec<LogNotification>) -> ApplicationLog {
		ApplicationLog::new(RpcApplicationLog {
			tx_id: Some(uint256_from_h256(&tx_hash)),
			block_hash: None,
			executions: vec![Execution {
				trigger: TriggerType::Application,
				vm_state: VmState::Halt,
				gas_consumed: "0".to_string(),
				exception_message: None,
				stack: vec![],
				notifications,
			}],
		})
	}

	#[tokio::test]
	async fn invalid_notification_does_not_advance_the_event_cursor_or_shift_indexes() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = sample_contract();
		let hash = H256::from_low_u64_be(1234);
		provider
			.push_result("getblock", json!({"index":12,"merkleroot":hash,"tx":[{"hash":hash}]}));
		let log = application_log(
			hash,
			vec![notification(contract, "First"), notification(contract, "Second")],
		);
		let valid = serde_json::to_value(log).unwrap();
		let mut damaged = valid.clone();
		damaged["executions"][0]["notifications"][0] = json!({"eventname":"First"});
		provider.push_result("getapplicationlog", damaged);
		let query = ContractEventQuery::new(contract).event_name("Second").block_range(12, 12);
		let mut cursor = query.cursor(&client).unwrap();
		assert!(cursor.next_page().await.is_err());
		assert_eq!(provider.take_requests().len(), 2);
		provider.push_result("getapplicationlog", valid);
		let page = cursor.next_page().await.unwrap();
		assert_eq!(page.len(), 1);
		assert_eq!(page[0].notification_index, 1);
		assert_eq!(provider.take_requests().len(), 1);
	}

	#[test]
	fn builder_stores_filters() {
		let contract = H160::repeat_byte(0xab);
		let query = ContractEventQuery::new(contract)
			.event_name("Transfer")
			.block_range(10, 20)
			.limit(5);

		assert_eq!(query.contract(), contract);
		assert_eq!(query.event_name_filter(), Some("Transfer"));
		assert_eq!(query.from_block_index(), Some(10));
		assert_eq!(query.to_block_index(), Some(20));
		assert_eq!(query.result_limit(), Some(5));
	}

	#[test]
	fn from_and_to_block_setters_are_independent() {
		let query = ContractEventQuery::new(H160::repeat_byte(0x01)).from_block(7).to_block(9);
		assert_eq!(query.from_block_index(), Some(7));
		assert_eq!(query.to_block_index(), Some(9));
	}

	#[test]
	fn matches_filters_by_contract_and_event_name() {
		let contract = H160::repeat_byte(0xab);
		let other = H160::repeat_byte(0xcd);

		// No event-name filter: only the contract matters.
		let any_event = ContractEventQuery::new(contract);
		assert!(any_event.matches(&notification(contract, "Transfer")));
		assert!(any_event.matches(&notification(contract, "Approval")));
		assert!(!any_event.matches(&notification(other, "Transfer")));

		// With event-name filter: both must match.
		let transfers = ContractEventQuery::new(contract).event_name("Transfer");
		assert!(transfers.matches(&notification(contract, "Transfer")));
		assert!(!transfers.matches(&notification(contract, "Approval")));
		assert!(!transfers.matches(&notification(other, "Transfer")));
	}

	#[test]
	fn collect_from_log_extracts_only_matching_notifications() {
		let contract = H160::repeat_byte(0xab);
		let other = H160::repeat_byte(0xcd);
		let tx_hash = H256::repeat_byte(0x11);

		let log = application_log(
			tx_hash,
			vec![
				notification(contract, "Transfer"), // index 0: match
				notification(other, "Transfer"),    // index 1: wrong contract
				notification(contract, "Approval"), // index 2: wrong event
				notification(contract, "Transfer"), // index 3: match
			],
		);

		let query = ContractEventQuery::new(contract).event_name("Transfer");
		let results = query.collect_from_log(tx_hash, 42, &log);

		assert_eq!(results.len(), 2);
		assert_eq!(results[0].notification_index, 0);
		assert_eq!(results[1].notification_index, 3);
		for result in &results {
			assert_eq!(result.contract, contract);
			assert_eq!(result.event_name, "Transfer");
			assert_eq!(result.tx_hash, tx_hash);
			assert_eq!(result.block_index, 42);
		}
	}

	#[tokio::test]
	async fn execute_requires_a_block_range() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider);

		// No range configured at all.
		let err = ContractEventQuery::new(H160::repeat_byte(0xab))
			.execute(&client)
			.await
			.unwrap_err();
		assert!(
			matches!(err, ContractError::InvalidArgError(msg) if msg.contains("starting block"))
		);

		// Only the start block configured.
		let err = ContractEventQuery::new(H160::repeat_byte(0xab))
			.from_block(5)
			.execute(&client)
			.await
			.unwrap_err();
		assert!(matches!(err, ContractError::InvalidArgError(msg) if msg.contains("ending block")));

		// Inverted range.
		let err = ContractEventQuery::new(H160::repeat_byte(0xab))
			.block_range(20, 10)
			.execute(&client)
			.await
			.unwrap_err();
		assert!(matches!(err, ContractError::InvalidArgError(msg) if msg.contains("greater than")));
	}

	#[tokio::test]
	async fn execute_scans_blocks_and_filters_notifications() {
		let contract = sample_contract();
		let other = H160::repeat_byte(0xcd);
		let tx_hash =
			H256::from_str("0x1111111111111111111111111111111111111111111111111111111111111111")
				.unwrap();

		// Build a block that contains exactly one transaction.
		let tx = RTransaction::new(
			tx_hash,
			0,
			0,
			0,
			String::new(),
			"0".to_string(),
			"0".to_string(),
			0,
			vec![],
			vec![],
			String::new(),
			vec![],
		);
		let block = NeoBlock {
			hash: H256::zero(),
			size: 0,
			version: 0,
			prev_block_hash: H256::zero(),
			merkle_root_hash: tx.hash,
			time: 0,
			nonce: "0".to_string(),
			index: 100,
			primary: None,
			next_consensus: String::new(),
			witnesses: None,
			transactions: Some(vec![tx]),
			confirmations: 1,
			next_block_hash: None,
		};

		// Application log with one matching and one non-matching notification.
		let log = application_log(
			tx_hash,
			vec![notification(other, "Transfer"), notification(contract, "Transfer")],
		);

		let provider = MockProvider::new();
		// getblock params are [index, 1] (full transactions).
		provider.push_result_with_params(
			"getblock",
			json!([100, 1]),
			serde_json::to_value(&block).unwrap(),
		);
		// getapplicationlog params are [hex(tx_hash)] (no 0x prefix, little-endian bytes).
		provider.push_result_with_params(
			"getapplicationlog",
			json!([hex::encode(tx_hash.0)]),
			serde_json::to_value(&log).unwrap(),
		);
		let client = RpcClient::new(provider.clone());

		let results = ContractEventQuery::new(contract)
			.event_name("Transfer")
			.block_range(100, 100)
			.execute(&client)
			.await
			.unwrap();

		assert_eq!(results.len(), 1);
		assert_eq!(results[0].contract, contract);
		assert_eq!(results[0].event_name, "Transfer");
		assert_eq!(results[0].tx_hash, tx_hash);
		assert_eq!(results[0].block_index, 100);
		assert_eq!(results[0].notification_index, 1);

		// Both RPC methods were exercised exactly once.
		let requests = provider.take_requests();
		let methods: Vec<String> = requests.iter().map(|(m, _)| m.clone()).collect();
		assert_eq!(methods, vec!["getblock".to_string(), "getapplicationlog".to_string()]);
	}

	#[tokio::test]
	async fn execute_honours_limit() {
		let contract = sample_contract();
		let tx_hash =
			H256::from_str("0x2222222222222222222222222222222222222222222222222222222222222222")
				.unwrap();

		let tx = RTransaction::new(
			tx_hash,
			0,
			0,
			0,
			String::new(),
			"0".to_string(),
			"0".to_string(),
			0,
			vec![],
			vec![],
			String::new(),
			vec![],
		);
		let block = NeoBlock {
			hash: H256::zero(),
			size: 0,
			version: 0,
			prev_block_hash: H256::zero(),
			merkle_root_hash: tx.hash,
			time: 0,
			nonce: "0".to_string(),
			index: 200,
			primary: None,
			next_consensus: String::new(),
			witnesses: None,
			transactions: Some(vec![tx]),
			confirmations: 1,
			next_block_hash: None,
		};

		// Three matching notifications, but the limit caps the result at two.
		let log = application_log(
			tx_hash,
			vec![
				notification(contract, "Transfer"),
				notification(contract, "Transfer"),
				notification(contract, "Transfer"),
			],
		);

		let provider = MockProvider::new();
		provider.push_result_with_params(
			"getblock",
			json!([200, 1]),
			serde_json::to_value(&block).unwrap(),
		);
		provider.push_result_with_params(
			"getapplicationlog",
			json!([hex::encode(tx_hash.0)]),
			serde_json::to_value(&log).unwrap(),
		);
		let client = RpcClient::new(provider);

		let results = ContractEventQuery::new(contract)
			.event_name("Transfer")
			.block_range(200, 200)
			.limit(2)
			.execute(&client)
			.await
			.unwrap();

		assert_eq!(results.len(), 2);
	}

	#[tokio::test]
	async fn contract_event_query_limit_zero_makes_no_rpc_calls() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let results = ContractEventQuery::new(sample_contract())
			.block_range(1, 10)
			.limit(0)
			.execute(&client)
			.await
			.unwrap();
		assert!(results.is_empty());
		assert!(provider.take_requests().is_empty());
	}
}
