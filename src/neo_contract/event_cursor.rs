use super::{
	AccountEventQuery, ContractError, ContractEventQuery, ContractEventResult, EventRecord,
};
use crate::{
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_protocol::{Execution, LogNotification},
	neo_types::script_hash_from_uint160,
};
use primitive_types::H256;
use std::{iter::Enumerate, ops::RangeInclusive, vec::IntoIter};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct EventQueryOptions {
	pub(super) event_name: Option<String>,
	pub(super) from_block: Option<u32>,
	pub(super) to_block: Option<u32>,
	pub(super) limit: Option<usize>,
	pub(super) offset: Option<usize>,
	pub(super) page_size: Option<usize>,
	pub(super) successful_only: bool,
}

impl EventQueryOptions {
	pub(super) fn validated_range(&self, query_name: &str) -> Result<(u32, u32), ContractError> {
		let from = self.from_block.ok_or_else(|| {
			ContractError::InvalidArgError(format!(
				"{query_name} requires a starting block; call from_block(..) or block_range(..) before execute(..)"
			))
		})?;
		let to = self.to_block.ok_or_else(|| {
			ContractError::InvalidArgError(format!(
				"{query_name} requires an ending block; call to_block(..) or block_range(..) before execute(..)"
			))
		})?;
		if from > to {
			return Err(ContractError::InvalidArgError(format!(
				"Invalid block range: start block {from} is greater than end block {to}"
			)));
		}
		Ok((from, to))
	}

	pub(super) fn effective_result_cap(&self) -> Option<usize> {
		match (self.limit, self.page_size) {
			(Some(limit), Some(page_size)) => Some(limit.min(page_size)),
			(Some(limit), None) => Some(limit),
			(None, Some(page_size)) => Some(page_size),
			(None, None) => None,
		}
	}
}

macro_rules! impl_event_query_options {
	($field:ident) => {
		/// Restricts results to a single event name (for example `"Transfer"`).
		pub fn event_name(mut self, name: impl Into<String>) -> Self {
			self.$field.event_name = Some(name.into());
			self
		}

		/// Include notifications only when every execution halted without an exception.
		///
		/// By default notifications from faulted transactions are also returned.
		/// This filter applies before pagination and to [`Self::collect_from_log`].
		/// It requires the whole log, so matching an individual notification is unchanged.
		#[must_use]
		pub fn successful_only(mut self) -> Self {
			self.$field.successful_only = true;
			self
		}

		/// Sets the inclusive block range `from..=to` to scan.
		pub fn block_range(mut self, from: u32, to: u32) -> Self {
			self.$field.from_block = Some(from);
			self.$field.to_block = Some(to);
			self
		}

		/// Sets the first (inclusive) block of the scan range.
		pub fn from_block(mut self, from: u32) -> Self {
			self.$field.from_block = Some(from);
			self
		}

		/// Sets the last (inclusive) block of the scan range.
		pub fn to_block(mut self, to: u32) -> Self {
			self.$field.to_block = Some(to);
			self
		}

		/// Caps the number of returned events, stopping the scan early once reached.
		pub fn limit(mut self, limit: usize) -> Self {
			self.$field.limit = Some(limit);
			self
		}

		/// Sets the pagination offset (number of results to skip).
		pub fn offset(mut self, offset: usize) -> Self {
			self.$field.offset = Some(offset);
			self
		}

		/// Sets the maximum number of results to return per page.
		pub fn page_size(mut self, size: usize) -> Self {
			self.$field.page_size = Some(size);
			self
		}

		/// The pagination offset, if configured.
		pub fn pagination_offset(&self) -> Option<usize> {
			self.$field.offset
		}

		/// The page size, if configured.
		pub fn page_size_value(&self) -> Option<usize> {
			self.$field.page_size
		}

		/// The event-name filter, if any.
		pub fn event_name_filter(&self) -> Option<&str> {
			self.$field.event_name.as_deref()
		}

		/// The inclusive lower bound of the block range, if set.
		pub fn from_block_index(&self) -> Option<u32> {
			self.$field.from_block
		}

		/// The inclusive upper bound of the block range, if set.
		pub fn to_block_index(&self) -> Option<u32> {
			self.$field.to_block
		}

		/// The result cap, if set.
		pub fn result_limit(&self) -> Option<usize> {
			self.$field.limit
		}
	};
}

pub(super) use impl_event_query_options;

pub(super) enum EventFilter {
	Account(AccountEventQuery),
	Contract(ContractEventQuery),
}

impl EventFilter {
	fn successful_only(&self) -> bool {
		match self {
			Self::Account(query) => query.options.successful_only,
			Self::Contract(query) => query.options.successful_only,
		}
	}

	fn matches(&self, notification: &LogNotification) -> bool {
		match self {
			Self::Account(query) => query.matches_account(notification),
			Self::Contract(query) => query.matches(notification),
		}
	}
}

/// A single pass through the blocks and transaction logs of an event query.
///
/// Construct with [AccountEventQuery::cursor] or [ContractEventQuery::cursor].
/// The cursor owns a snapshot of the query filters and borrows the RPC client.
/// It retains only the current block's transaction hashes, the remaining part
/// of one log and the page being assembled. It creates no session on the node.
///
/// Pages preserve block, transaction, execution and notification order. The
/// offset applies once at the start and the limit spans all pages. Use a
/// stable block range, since reading later blocks does not detect chain changes.
pub struct EventCursor<'a, P> {
	client: &'a RpcClient<P>,
	filter: EventFilter,
	blocks: RangeInclusive<u32>,
	height: u32,
	transactions: IntoIter<H256>,
	log: Option<PendingLog>,
	skip: usize,
	remaining: usize,
	page_size: usize,
	page: Vec<EventRecord>,
}

/// Keep the notification index local to each execution. Moving out of the
/// iterators lets a page end mid-log without cloning VM stack items.
struct PendingLog {
	hash: H256,
	log_successful: bool,
	execution_index: usize,
	executions: Enumerate<IntoIter<Execution>>,
	notifications: Enumerate<IntoIter<LogNotification>>,
}

impl Iterator for PendingLog {
	type Item = (usize, usize, LogNotification);

	fn next(&mut self) -> Option<Self::Item> {
		loop {
			if let Some((index, notification)) = self.notifications.next() {
				return Some((self.execution_index, index, notification));
			}
			let (execution_index, execution) = self.executions.next()?;
			self.execution_index = execution_index;
			self.notifications = execution.notifications.into_iter().enumerate();
		}
	}
}

impl<'a, P: JsonRpcProvider> EventCursor<'a, P> {
	pub(super) fn new(
		client: &'a RpcClient<P>,
		filter: EventFilter,
		(from, to): (u32, u32),
		offset: Option<usize>,
		limit: Option<usize>,
		page_size: Option<usize>,
	) -> Self {
		Self {
			client,
			filter,
			blocks: from..=to,
			height: from,
			transactions: IntoIter::default(),
			log: None,
			skip: offset.unwrap_or_default(),
			remaining: limit.unwrap_or(usize::MAX),
			page_size: page_size.unwrap_or(100),
			page: Vec::new(),
		}
	}

	/// Fetch the next page. An empty vector means no more events are available.
	/// A page size or limit of zero never issues requests.
	///
	/// On an RPC or validation error the cursor retains the partial page.
	/// Retrying resumes at the failed request. Cancelling this future while
	/// waiting for a response has the same effect. Successfully read blocks
	/// and logs are never fetched again by this cursor.
	pub async fn next_page(&mut self) -> Result<Vec<ContractEventResult>, ContractError> {
		self.read_page(self.page_size).await
	}

	/// Fetch the next page with the execution index and log outcome included.
	///
	/// This shares progress, limits and retry behavior with [Self::next_page].
	/// Switching methods continues the scan without repeating previous matches.
	/// Use [EventRecord::position] as a key within a stable chain.
	pub async fn next_records(&mut self) -> Result<Vec<EventRecord>, ContractError> {
		self.read_records(self.page_size).await
	}

	pub(super) async fn read_page(
		&mut self,
		size: usize,
	) -> Result<Vec<ContractEventResult>, ContractError> {
		Ok(self.read_records(size).await?.into_iter().map(|record| record.event).collect())
	}

	pub(super) async fn read_records(
		&mut self,
		size: usize,
	) -> Result<Vec<EventRecord>, ContractError> {
		let cap = size.min(self.remaining);
		while self.page.len() < cap {
			if let Some(log) = &mut self.log {
				let hash = log.hash;
				let log_successful = log.log_successful;
				for (execution_index, index, notification) in log.by_ref() {
					if !self.filter.matches(&notification) {
						continue;
					}
					if self.skip > 0 {
						self.skip -= 1;
						continue;
					}
					self.page.push(EventRecord {
						execution_index,
						log_successful,
						event: ContractEventResult::new(
							script_hash_from_uint160(&notification.contract),
							notification.event_name,
							notification.state,
							hash,
							self.height,
							index,
						),
					});
					if self.page.len() == cap {
						break;
					}
				}
				if self.page.len() == cap {
					break;
				}
				self.log = None;
			}

			// Peek before each await. Commit progress only after validation.
			if let Some(&hash) = self.transactions.as_slice().first() {
				let log = self.client.get_application_log(hash).await?;
				if log.executions.is_empty() {
					return Err(ContractError::InvalidResponse(format!(
						"Empty application log for transaction {hash:#x} in block {}",
						self.height
					)));
				}
				self.transactions.next();
				let log_successful = log.is_successful();
				if self.filter.successful_only() && !log_successful {
					continue;
				}
				self.log = Some(PendingLog {
					hash,
					log_successful,
					execution_index: 0,
					executions: log.log.executions.into_iter().enumerate(),
					notifications: IntoIter::default().enumerate(),
				});
			} else if !self.blocks.is_empty() {
				let height = *self.blocks.start();
				let hashes = self.client.get_block_transaction_hashes(height).await?;
				self.blocks.next();
				self.height = height;
				self.transactions = hashes.into_iter();
			} else {
				break;
			}
		}
		self.remaining -= self.page.len();
		if self.remaining == 0 {
			// The limit can be reached in the middle of a large block or log.
			self.log = None;
			self.transactions = IntoIter::default();
		}
		Ok(std::mem::take(&mut self.page))
	}
}
