//! Query historical events and stream live NeoGo events.
use super::wallet::CliState;
use crate::errors::CliError;
use neo3::{
	neo_clients::BlockId,
	neo_contract::{AccountEventQuery, ContractEventQuery},
	neo_protocol::NotificationFilter,
	neo_types::{ScriptHashExtension, VmState},
};
use primitive_types::H160;
use std::io::{self, Write};

#[derive(clap::Args, Debug)]
pub struct EventArgs {
	/// First block index, inclusive
	#[arg(long)]
	from: u32,

	/// Last block index, inclusive (defaults to --from)
	#[arg(long)]
	to: Option<u32>,

	/// Emitting contract's 20-byte display hash
	#[arg(long, required_unless_present = "account", value_parser = parse_contract)]
	contract: Option<H160>,

	/// N3 address or 20-byte display hash referenced in the notification state
	#[arg(long, required_unless_present = "contract", value_parser = parse_account)]
	account: Option<H160>,

	/// Exact, case-sensitive event name
	#[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
	event: Option<String>,

	/// Require all executions in each transaction to halt without exceptions
	#[arg(long)]
	successful_only: bool,

	/// Number of matching notifications to skip
	#[arg(long, default_value_t = 0)]
	offset: usize,

	/// Stop after this many matches (defaults to the entire range)
	#[arg(long)]
	limit: Option<usize>,
}

fn parse_contract(value: &str) -> Result<H160, String> {
	super::blockchain::parse_h160(value, "contract hash").map_err(|err| err.to_string())
}

fn parse_account(value: &str) -> Result<H160, String> {
	H160::from_address(value)
		.or_else(|_| super::blockchain::parse_h160(value, "account hash"))
		.map_err(|_| "Expected an N3 address or a 20-byte account hash".to_owned())
}

impl EventArgs {
	pub(super) async fn run(self, state: &CliState) -> Result<(), CliError> {
		let to = self.to.unwrap_or(self.from);
		if to < self.from {
			return Err(CliError::Input("--to must be at least --from".into()));
		}
		let client = state.get_rpc_client()?;
		let limit = self.limit.unwrap_or(usize::MAX);
		let records = if let Some(account) = self.account {
			let mut query = AccountEventQuery::new(account);
			if let Some(contract) = self.contract {
				query = query.contract(contract);
			}
			if let Some(name) = self.event {
				query = query.event_name(name);
			}
			if self.successful_only {
				query = query.successful_only();
			}
			query
				.block_range(self.from, to)
				.offset(self.offset)
				.limit(limit)
				.execute_records(client)
				.await
		} else {
			let contract = self
				.contract
				.ok_or_else(|| CliError::Input("Pass --contract or --account".into()))?;
			let mut query = ContractEventQuery::new(contract);
			if let Some(name) = self.event {
				query = query.event_name(name);
			}
			if self.successful_only {
				query = query.successful_only();
			}
			query
				.block_range(self.from, to)
				.offset(self.offset)
				.limit(limit)
				.execute_records(client)
				.await
		}
		.map_err(|err| {
			CliError::Rpc(format!(
				"Event query for blocks {} through {to} failed: {err}",
				self.from
			))
		})?;

		// Wait for the requested scan to succeed before publishing results.
		super::output_json(state, &records)
	}
}

#[derive(clap::Args, Debug)]
pub struct BlockNotificationArgs {
	/// Block index or 32-byte display hash
	#[arg(long, short = 'i')]
	identifier: BlockId,

	/// Emitting contract's 20-byte display hash
	#[arg(long, value_parser = parse_contract)]
	contract: Option<H160>,

	/// Exact, case-sensitive event name (1 to 32 UTF-8 bytes)
	#[arg(long)]
	event: Option<String>,

	/// Skip the NeoGo extension and use block and transaction application logs
	#[arg(long)]
	from_logs: bool,
}

impl BlockNotificationArgs {
	pub(super) async fn run(self, state: &CliState) -> Result<(), CliError> {
		let client = state.get_rpc_client()?;
		let filter = NotificationFilter { contract: self.contract, name: self.event };
		let result = if self.from_logs {
			client.get_block_notifications_from_logs(self.identifier, &filter).await
		} else {
			client.get_block_notifications_filtered(self.identifier, &filter).await
		}
		.map_err(|err| {
			CliError::Rpc(format!("Notifications for block {} failed: {err}", self.identifier))
		})?;
		super::output_json(state, &result)
	}
}

#[derive(clap::Args, Debug)]
pub struct ExecutionArgs {
	/// Block index or 32-byte display hash
	#[arg(long, short = 'i')]
	identifier: BlockId,

	/// Restrict results to this VM state
	#[arg(long,value_parser=parse_state,value_name="HALT|FAULT")]
	state: Option<VmState>,

	/// Restrict results to this block hash or transaction ID
	#[arg(long,value_parser=parse_container)]
	container: Option<primitive_types::H256>,
}

fn parse_state(value: &str) -> Result<VmState, String> {
	if value.eq_ignore_ascii_case("halt") {
		Ok(VmState::Halt)
	} else if value.eq_ignore_ascii_case("fault") {
		Ok(VmState::Fault)
	} else {
		Err("Expected HALT or FAULT".into())
	}
}

impl ExecutionArgs {
	pub(super) async fn run(self, state: &CliState) -> Result<(), CliError> {
		let mut records = Vec::new();
		state
			.get_rpc_client()?
			.visit_block_executions(self.identifier, |record| {
				if self.state.is_none_or(|s| s == record.execution.vm_state)
					&& self.container.is_none_or(|id| id == record.container)
				{
					records.push(record);
				}
			})
			.await
			.map_err(|err| {
				CliError::Rpc(format!("Executions for block {} failed: {err}", self.identifier))
			})?;
		super::output_json(state, &records)
	}
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum Feed {
	Block,
	Transaction,
	Execution,
	Notification,
}

#[derive(clap::Args, Debug)]
pub struct SubscribeArgs {
	/// NeoGo WebSocket endpoint (default uses the selected network and /ws)
	#[arg(long)]
	pub(crate) url: Option<String>,

	/// Comma-separated feeds. Defaults to block when no filters are set
	#[arg(long, value_enum, value_delimiter = ',')]
	events: Vec<Feed>,

	/// Also subscribe to notifications from this contract
	#[arg(long, value_parser = parse_contract)]
	contract: Option<H160>,

	/// Also subscribe to notifications with this exact name
	#[arg(long)]
	event: Option<String>,

	/// Also subscribe to executions in this VM state
	#[arg(long,value_parser=parse_state,value_name="HALT|FAULT")]
	state: Option<VmState>,

	/// Also subscribe to executions for this block hash or transaction ID
	#[arg(long, value_parser = parse_container)]
	container: Option<primitive_types::H256>,

	/// Stop after receiving this many events
	#[arg(long)]
	count: Option<std::num::NonZeroUsize>,

	/// Stop listening after this many seconds, including idle time
	#[arg(long, value_name = "SECONDS")]
	duration: Option<std::num::NonZeroU32>,
}

fn parse_container(value: &str) -> Result<primitive_types::H256, String> {
	super::blockchain::parse_h256(value, "container hash").map_err(|err| err.to_string())
}

pub(super) fn ws_endpoint(rpc: &str, native: bool) -> Result<String, CliError> {
	let invalid = || CliError::Config("Expected an HTTP or HTTPS network endpoint".into());
	let mut url = url::Url::parse(rpc).map_err(|_| invalid())?;
	let scheme = match url.scheme() {
		"http" => "ws",
		"https" => "wss",
		_ => return Err(invalid()),
	};
	url.set_scheme(scheme).map_err(|_| invalid())?;
	if native && url.path() == "/" {
		url.set_path("/ws");
	}
	Ok(url.into())
}

impl SubscribeArgs {
	pub(crate) async fn run(self, state: &CliState) -> Result<(), CliError> {
		use neo3::sdk::websocket::{NeoGoError, NeoGoFeed, NeoGoStream};
		let endpoint = match self.url {
			Some(url) => url,
			None => {
				let network = state.current_network.as_ref().ok_or(CliError::NoRpcClient)?;
				ws_endpoint(&network.rpc_url, true)?
			},
		};
		let mut feeds = Vec::new();
		if self.events.contains(&Feed::Block) {
			feeds.push(NeoGoFeed::Blocks);
		}
		if self.events.contains(&Feed::Transaction) {
			feeds.push(NeoGoFeed::Transactions);
		}
		if self.events.contains(&Feed::Execution)
			|| self.state.is_some()
			|| self.container.is_some()
		{
			feeds.push(NeoGoFeed::Executions { state: self.state, container: self.container });
		}
		if self.events.contains(&Feed::Notification)
			|| self.contract.is_some()
			|| self.event.is_some()
		{
			feeds.push(NeoGoFeed::Notifications { contract: self.contract, name: self.event });
		}
		if feeds.is_empty() {
			feeds.push(NeoGoFeed::Blocks);
		}
		let network_error = |err: NeoGoError| CliError::Network(err.to_string());
		let mut stream = NeoGoStream::connect(&endpoint, feeds).await.map_err(network_error)?;
		let watch = async {
			let mut out = io::BufWriter::new(io::stdout());
			for _ in 0..self.count.map_or(usize::MAX, |n| n.get()) {
				let event = stream.next_event().await.map_err(network_error)?;
				serde_json::to_writer(&mut out, &event)?;
				writeln!(out)?;
				out.flush()?;
			}
			Ok::<_, CliError>(())
		};
		let deadline = async {
			if let Some(duration) = self.duration {
				tokio::time::sleep(std::time::Duration::from_secs(duration.get().into())).await;
			} else {
				std::future::pending::<()>().await;
			}
		};
		tokio::select! {
			result = watch => result?,
			result = tokio::signal::ctrl_c() => result?,
			() = deadline => {},
		}
		stream.close().await.map_err(network_error)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn websocket_endpoint_preserves_paths_ports_and_query_values() {
		assert_eq!(
			ws_endpoint("https://node.example:1234/", true).unwrap(),
			"wss://node.example:1234/ws"
		);
		assert_eq!(ws_endpoint("http://localhost:10332", false).unwrap(), "ws://localhost:10332/");
		assert_eq!(
			ws_endpoint("https://http.example/https?arg=http", true).unwrap(),
			"wss://http.example/https?arg=http"
		);
		assert!(ws_endpoint("file:///test", true).is_err());
	}
}
