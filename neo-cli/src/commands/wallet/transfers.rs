use super::CliState;
use crate::{
	errors::CliError,
	utils_core::{create_table, print_info, print_section_header, print_warning},
};
use comfy_table::{Cell, Color};
use neo3::{
	neo_types::{AddressExtension, ScriptHashExtension},
	neo_wallets::WalletTrait,
};

pub(super) async fn handle_transfer(
	asset: String,
	to: String,
	amount: String,
	from: Option<String>,
	fee: Option<String>,
	dry_run: bool,
	state: &mut CliState,
) -> Result<(), CliError> {
	let extra_network_fee = fee
		.as_deref()
		.map(|fee| {
			let amount = neo3::sdk::DecimalAmount::parse(fee, 8)
				.map_err(|e| CliError::InvalidInput(format!("Invalid fee amount '{fee}': {e}")))?;
			amount
				.raw()
				.parse::<i64>()
				.map_err(|e| CliError::InvalidInput(format!("Invalid fee amount '{fee}': {e}")))
		})
		.transpose()?;

	let sender = from
		.as_deref()
		.map(|address| {
			address.address_to_script_hash().map_err(|err| {
				CliError::InvalidInput(format!("Invalid sender address '{address}': {err}"))
			})
		})
		.transpose()?;
	use crate::commands::defi::tokens::{TransferOptions, transfer_token};
	transfer_token(
		&asset,
		&to,
		&amount,
		TransferOptions { extra_network_fee, sender, dry_run, ..Default::default() },
		state,
	)
	.await
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct RawNep17Balances {
	address: String,
	#[serde(rename = "balance")]
	balances: Vec<RawNep17Balance>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct RawNep17Balance {
	#[serde(rename = "assethash")]
	pub(super) asset_hash: neo3::neo_types::ScriptHash,
	pub(super) symbol: Option<String>,
	#[serde(default, deserialize_with = "balance_precision")]
	pub(super) decimals: Option<String>,
	pub(super) amount: String,
	#[serde(rename = "lastupdatedblock", default)]
	pub(super) last_updated_block: u64,
}

fn balance_precision<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<Option<String>, D::Error> {
	use serde::Deserialize;
	#[derive(Deserialize)]
	#[serde(untagged)]
	enum Precision {
		Text(String),
		Number(u64),
	}
	Ok(Option::<Precision>::deserialize(deserializer)?.map(|value| match value {
		Precision::Text(text) => text,
		Precision::Number(number) => number.to_string(),
	}))
}

impl RawNep17Balance {
	// A display label from a node is not an asset identity.
	pub(super) fn metadata(&self) -> (&str, Option<&str>) {
		use neo3::sdk::Token;
		match self.asset_hash.0 {
			Token::NEO_HASH => return ("NEO", Some("0")),
			Token::GAS_HASH => return ("GAS", Some("8")),
			_ => {},
		}
		let symbol = match self.symbol.as_deref() {
			Some(s) if s.eq_ignore_ascii_case("NEO") => "NEO (custom)",
			Some(s) if s.eq_ignore_ascii_case("GAS") => "GAS (custom)",
			Some(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()) => s,
			_ => "<unknown>",
		};
		(symbol, self.decimals.as_deref())
	}

	pub(super) fn formatted_amount(&self, decimals: Option<&str>) -> Result<String, CliError> {
		let scale = decimals.unwrap_or("0").parse::<u8>().map_err(|err| {
			CliError::Rpc(format!("Invalid decimals for token {:#x}: {err}", self.asset_hash))
		})?;
		let amount =
			neo3::sdk::DecimalAmount::try_from_raw(&self.amount, scale).map_err(|err| {
				CliError::Rpc(format!("Invalid balance for token {:#x}: {err}", self.asset_hash))
			})?;
		if decimals.is_none() {
			return Ok(format!("{} base units", amount.raw()));
		}
		Ok(amount.to_fixed_string())
	}
}

pub(super) async fn handle_balance(
	address: Option<String>,
	token: Option<String>,
	detailed: bool,
	state: &CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;

	print_section_header("Wallet Balances");

	let mut addresses: Vec<String> = if let Some(addr) = address {
		vec![addr]
	} else {
		let wallet = state.wallet.as_ref().ok_or_else(|| {
			CliError::WalletNotLoaded(
				"No wallet open. Use 'wallet --file PATH' before the subcommand.".into(),
			)
		})?;
		wallet.accounts().into_iter().map(|a| a.get_address()).collect()
	};

	if addresses.is_empty() {
		return Err(CliError::Wallet("Wallet has no accounts.".to_string()));
	}

	addresses.sort();
	addresses.dedup();

	for address in addresses {
		let script_hash = address
			.address_to_script_hash()
			.map_err(|e| CliError::InvalidInput(format!("Invalid address '{address}': {e}")))?;

		let response: serde_json::Value = rpc_client
			.request("getnep17balances", [script_hash.to_address()])
			.await
			.map_err(|e| CliError::Network(format!("Failed to query balances: {e}")))?;
		let balances: RawNep17Balances = serde_json::from_value(response)
			.map_err(|e| CliError::Rpc(format!("Invalid NEP-17 balance response: {e}")))?;
		if balances.address != address {
			return Err(CliError::Rpc(
				"Balance response does not match the requested address".into(),
			));
		}

		println!();
		print_info(&format!("Address: {address}"));

		let token_filter = token.as_deref().map(str::trim);
		let mut seen = std::collections::HashSet::new();

		let mut table = create_table();
		if detailed {
			table.set_header(vec![
				Cell::new("Symbol").fg(Color::Cyan),
				Cell::new("Amount").fg(Color::Cyan),
				Cell::new("Decimals").fg(Color::Cyan),
				Cell::new("Asset Hash").fg(Color::Cyan),
				Cell::new("Updated").fg(Color::Cyan),
			]);
		} else {
			table.set_header(vec![
				Cell::new("Symbol").fg(Color::Cyan),
				Cell::new("Amount").fg(Color::Cyan),
			]);
		}

		let mut rows = 0usize;
		for bal in balances.balances {
			let (symbol, decimals) = bal.metadata();
			let asset_hex = bal.asset_hash.to_hex();
			if let Some(filter) = token_filter {
				let hex = filter
					.strip_prefix("0x")
					.or_else(|| filter.strip_prefix("0X"))
					.unwrap_or(filter);
				if !symbol.eq_ignore_ascii_case(filter) && !asset_hex.eq_ignore_ascii_case(hex) {
					continue;
				}
			}
			if !seen.insert(bal.asset_hash) {
				return Err(CliError::Rpc(format!(
					"Duplicate asset in balance response: {asset_hex}"
				)));
			}

			let amount = bal.formatted_amount(decimals)?;
			let decimals_str = decimals.unwrap_or("unknown");
			rows += 1;
			if detailed {
				table.add_row(vec![
					Cell::new(symbol),
					Cell::new(amount),
					Cell::new(decimals_str),
					Cell::new(asset_hex),
					Cell::new(bal.last_updated_block.to_string()),
				]);
			} else {
				table.add_row(vec![Cell::new(symbol), Cell::new(amount)]);
			}
		}

		if rows == 0 {
			print_warning("No balances found (or filtered out).");
		} else {
			println!("{table}");
		}
	}

	Ok(())
}
