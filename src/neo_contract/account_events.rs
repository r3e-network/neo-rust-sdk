//! # NEP-91 Account Event Queries
//!
//! This module provides a dedicated, chainable query-builder API for retrieving
//! [NEP-91](https://github.com/neo-project/proposals/blob/master/nep-91.mediawiki)
//! account events — contract notifications (in the NEP-27 sense) whose payload
//! references a particular account script hash.
//!
//! Neo's JSON-RPC surface does not expose an "events by account + block range"
//! endpoint. Notifications are embedded inside the application log of each
//! transaction ([`get_application_log`](crate::neo_clients::APITrait::get_application_log)). [`AccountEventQuery`] builds on the
//! existing [`RpcClient`] / [`APITrait`](crate::neo_clients::APITrait) primitives (`getblock` and
//! `getapplicationlog`) to scan a block range, decode every transaction's
//! application log, and return only the notifications whose event `state`
//! contains the requested account script hash — optionally narrowed by an
//! emitting-contract filter and/or an event-name filter.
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
//! use neo3::neo_contract::AccountEventQuery;
//! use neo3::neo_types::ScriptHash;
//! use std::str::FromStr;
//!
//! async fn account_activity() -> Result<(), Box<dyn std::error::Error>> {
//!     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
//!     let client = RpcClient::new(provider);
//!
//!     let account = ScriptHash::from_str("0x0000000000000000000000000000000000000001")?;
//!
//!     // Every notification referencing `account` between blocks 100 and 200.
//!     let events = AccountEventQuery::new(account)
//!         .event_name("Transfer")
//!         .block_range(100, 200)
//!         .limit(50)
//!         .execute(&client)
//!         .await?;
//!
//!     for event in events {
//!         println!("block {} tx {:?} -> {:?}", event.block_index, event.tx_hash, event.state);
//!     }
//!     Ok(())
//! }
//! ```

use super::{
	EventCursor,
	event_cursor::{EventFilter, EventQueryOptions, impl_event_query_options},
};
use super::{
	EventRecord,
	events::{matching_records, records_from_log},
};
use primitive_types::{H160, H256};

use crate::{
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::{ContractError, ContractEventResult},
	neo_protocol::{ApplicationLog, LogNotification},
	neo_types::{ScriptHashExtension, StackItem},
};

use crate::neo_builder::script_hash_from_uint160;

/// A single account event notification, paired with the chain context
/// (transaction hash and block index) in which it was emitted.
///
/// This is a type alias for [`ContractEventResult`]: the on-chain payload shape
/// (`contract`, `event_name`, `state`) and location metadata are identical to a
/// NEP-27 contract event; an account event is simply one whose `state` references
/// a particular account.
pub type AccountEventResult = ContractEventResult;

/// A chainable builder for querying account events over JSON-RPC.
///
/// Filters supported:
/// - **account script hash** (required) — only notifications whose `state`
///   references this account are returned.
/// - **contract filter** (optional) — when set, only notifications emitted by
///   this contract are considered.
/// - **event name** (optional) — when set, only notifications whose `eventname`
///   matches exactly are returned; when unset, all event names match.
/// - **block range** (required by [`execute`](Self::execute)) — the inclusive
///   `from..=to` span of blocks to scan.
/// - **limit** (optional) — an early-exit cap on the number of results. When
///   combined with `page_size`, the smaller value is used.
/// - **pagination** (optional) — [`offset`](Self::offset) and [`page_size`](Self::page_size)
///   allow clients to page through large result sets without loading everything into memory.
///
/// Construct with [`AccountEventQuery::new`] (or the [`address`](Self::address)
/// convenience constructor), chain the filter setters, then run
/// [`execute`](Self::execute) against an [`RpcClient`].
///
/// Unlike [`ContractEventQuery`](crate::neo_contract::ContractEventQuery), this
/// builder does not implement [`Default`] because an account is always required.
///
/// # Performance
///
/// Scanning 100 blocks with five transactions each takes 100 block requests
/// and 500 log requests without an early result cap. The client reads only the
/// transaction hashes from each verbose block. Filters apply locally.
///
/// Keep ranges narrow and set [Self::limit] to stop early. A new call to
/// [Self::execute] starts from the beginning even with [Self::offset]. For
/// multiple consecutive pages, [Self::cursor] reuses the current block and log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountEventQuery {
	account: H160,
	contract_filter: Option<H160>,
	pub(super) options: EventQueryOptions,
}

impl AccountEventQuery {
	/// Starts a new query for events referencing `account`.
	pub fn new(account: H160) -> Self {
		Self { account, contract_filter: None, options: EventQueryOptions::default() }
	}

	/// Starts a new query from an account's address string (for example a
	/// Base58Check `N...` address).
	///
	/// # Errors
	///
	/// Returns [`ContractError::InvalidArgError`] if `addr` is not a valid Neo
	/// address.
	pub fn address(addr: &str) -> Result<Self, ContractError> {
		let account = H160::from_address(addr).map_err(|e| {
			ContractError::InvalidArgError(format!("Invalid account address '{addr}': {e}"))
		})?;
		Ok(Self::new(account))
	}

	/// Restricts results to notifications emitted by a single contract.
	pub fn contract(mut self, contract: H160) -> Self {
		self.contract_filter = Some(contract);
		self
	}

	impl_event_query_options!(options);

	/// The account script hash this query targets.
	pub fn account(&self) -> H160 {
		self.account
	}

	/// The emitting-contract filter, if any.
	pub fn contract_filter(&self) -> Option<H160> {
		self.contract_filter
	}

	/// Recursively checks whether `state` references `account`.
	///
	/// Arrays, structs, and maps are traversed depth-first. A leaf
	/// [`StackItem::ByteString`] (or [`StackItem::Buffer`]) matches when its
	/// decoded byte value is exactly 20 bytes long and equals the account's
	/// script hash in the node's little-endian wire form (`UInt160` bytes).
	fn stack_item_contains_account(state: &StackItem, account: &H160) -> bool {
		match state {
			StackItem::Array(value) | StackItem::Struct(value) => {
				value.iter().any(|item| Self::stack_item_contains_account(item, account))
			},
			StackItem::Map(entries) => entries.iter().any(|(key, value)| {
				Self::stack_item_contains_account(key, account)
					|| Self::stack_item_contains_account(value, account)
			}),
			StackItem::ByteString(bytes) | StackItem::Buffer(bytes) => {
				bytes.iter().eq(account.as_bytes().iter().rev())
			},
			_ => false,
		}
	}

	/// Returns `true` when `notification` matches this query's contract filter,
	/// event-name filter, and references the target account within its `state`.
	///
	/// This is the pure predicate used during scanning and is exposed so callers
	/// can filter notifications they obtained through other means (for example a
	/// WebSocket subscription) using the exact same rules.
	pub fn matches_account(&self, notification: &LogNotification) -> bool {
		// The node models the emitting contract as its canonical `UInt160`.
		if let Some(contract) = self.contract_filter
			&& script_hash_from_uint160(&notification.contract) != contract
		{
			return false;
		}
		if let Some(name) = &self.options.event_name
			&& notification.event_name != *name
		{
			return false;
		}
		Self::stack_item_contains_account(&notification.state, &self.account)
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
	) -> Vec<AccountEventResult> {
		matching_records(tx_hash, block_index, log, self.options.successful_only, |n| {
			self.matches_account(n)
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
		records_from_log(block_index, log, self.options.successful_only, |n| {
			self.matches_account(n)
		})
	}

	/// Executes the query against `client`, scanning the configured block range.
	///
	/// For each block the client extracts transaction hashes in block order
	/// and validates the transaction ID of each application log. Each log
	/// is decoded and filtered. Scanning stops early once
	/// the effective result cap has been collected. The cap is the smaller of
	/// [`limit`](Self::limit) and [`page_size`](Self::page_size) when both are set.
	/// If [`offset`](Self::offset) is set, that many matching events are discarded
	/// once across the complete scan before beginning result collection.
	///
	/// # Performance Warning
	///
	/// This method scans **every transaction in every block** within the configured
	/// range. A range of 10,000 blocks with average transaction density can require
	/// tens of thousands of sequential RPC calls. See the module-level documentation
	/// for optimization strategies.
	///
	/// # Errors
	///
	/// Returns [`ContractError::InvalidArgError`] if the block range is missing or
	/// inverted, or a wrapped [`ContractError::ProviderError`] if any RPC call
	/// fails. An empty execution list returns [ContractError::InvalidResponse].
	pub async fn execute<P>(
		&self,
		client: &RpcClient<P>,
	) -> Result<Vec<AccountEventResult>, ContractError>
	where
		P: JsonRpcProvider,
	{
		self.cursor(client)?
			.read_page(self.options.effective_result_cap().unwrap_or(usize::MAX))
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
			.read_records(self.options.effective_result_cap().unwrap_or(usize::MAX))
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
		let range = self.options.validated_range("AccountEventQuery")?;
		Ok(EventCursor::new(
			client,
			EventFilter::Account(self.clone()),
			range,
			self.options.offset,
			self.options.limit,
			self.options.page_size,
		))
	}

	/// Compatibility wrapper for [`execute`](Self::execute).
	///
	/// Earlier versions used the indexed `getnep17transfers` RPC here. That RPC can
	/// apply server-side history and result limits, and it returns sent and received
	/// transfers as separate collections. Those constraints make it impossible to
	/// guarantee the same complete, canonical block/transaction/notification order
	/// as [`execute`](Self::execute), which in turn makes offset pagination unsafe.
	///
	/// For correctness and API compatibility, this method now delegates directly to
	/// [`execute`](Self::execute). It accepts the same filters and has identical
	/// ordering, pagination, performance, and error behavior. New code should call
	/// [`execute`](Self::execute) directly.
	///
	/// # Errors
	///
	/// Returns the same errors as [`execute`](Self::execute).
	///
	/// # Example
	///
	/// ```no_run
	/// use neo3::{neo_clients::{HttpProvider, RpcClient}, neo_contract::AccountEventQuery};
	/// use neo3::neo_types::ScriptHash;
	/// use std::str::FromStr;
	///
	/// async fn query_transfers_fast() -> Result<(), Box<dyn std::error::Error>> {
	///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	///     let client = RpcClient::new(provider);
	///
	///     let account = ScriptHash::from_str("0x0000000000000000000000000000000000000001")?;
	///
	///     // Compatibility entry point; equivalent to execute().
	///     let transfers = AccountEventQuery::new(account)
	///         .event_name("Transfer")
	///         .block_range(1_000_000, 1_000_100)
	///         .execute_fast(&client)
	///         .await?;
	///
	///     for transfer in transfers {
	///         println!("block {} tx {:?}", transfer.block_index, transfer.tx_hash);
	///     }
	///     Ok(())
	/// }
	/// ```
	pub async fn execute_fast<P>(
		&self,
		client: &RpcClient<P>,
	) -> Result<Vec<AccountEventResult>, ContractError>
	where
		P: JsonRpcProvider,
	{
		self.execute(client).await
	}
}

#[cfg(test)]
#[path = "account_events_tests.rs"]
mod tests;
