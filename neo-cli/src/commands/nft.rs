use super::{blockchain::parse_h160, display_amount, output_json};
use crate::{
	commands::wallet::CliState,
	errors::CliError,
	utils_core::{
		create_table, print_info, print_section_header, print_success, prompt_password,
		prompt_yes_no,
	},
};
use clap::{Args, Subcommand};
use comfy_table::{Cell, Color};
use neo3::{
	builder::{AccountSigner, ScriptBuilder, ScriptBuilderExt, Signer, TransactionBuilder},
	neo_clients::APITrait,
	neo_contract::{NftContract, NonFungibleTokenTrait, TokenTrait},
	neo_protocol::AccountTrait,
	neo_types::{
		AddressExtension, ContractParameter, ContractParameterExt, ScriptHashExtension, StackItem,
		script_hash_from_uint160,
	},
	neo_wallets::WalletTrait,
};
use primitive_types::H160;
use std::path::{Path, PathBuf};

#[derive(Args, Debug)]
pub struct NftArgs {
	#[command(subcommand)]
	pub command: NftCommands,
}

#[derive(Args, Debug)]
pub struct NftAction {
	/// NFT contract hash
	#[arg(short, long)]
	contract: String,
	/// UTF-8 token ID or 0x-prefixed hexadecimal bytes
	#[arg(short = 'i', long)]
	token_id: String,
	/// NEP-6 wallet path for signing, or for selecting a default sender
	#[arg(long, value_name = "PATH")]
	wallet: Option<PathBuf>,
	/// Simulate with the sender's address, without signing or sending
	#[arg(long)]
	dry_run: bool,
}

#[derive(Subcommand, Debug)]
pub enum NftCommands {
	/// Mint a new NFT
	#[command(about = "Mint a new NFT")]
	Mint {
		#[command(flatten)]
		action: NftAction,

		/// Recipient address
		#[arg(short, long, help = "Address to receive the NFT")]
		to: String,

		/// Metadata URI
		#[arg(short, long, help = "URI pointing to token metadata")]
		metadata: Option<String>,

		/// Properties (JSON format)
		#[arg(short, long, help = "Token properties in JSON format")]
		properties: Option<String>,

		/// Signing account (uses wallet default if omitted)
		#[arg(short, long, help = "Signing account address")]
		account: Option<String>,
	},

	/// Transfer a NEP-11 token or a fractional share
	#[command(about = "Transfer a NEP-11 token or a fractional share")]
	Transfer {
		#[command(flatten)]
		action: NftAction,

		/// Sender address
		#[arg(short, long, help = "Current owner address")]
		from: String,

		/// Recipient address
		#[arg(short, long, help = "New owner address")]
		to: String,

		/// Share of a divisible NFT, e.g. 0.05 for 5%. Omit for non-divisible tokens
		#[arg(long, value_name = "FRACTION")]
		amount: Option<String>,

		/// Transfer data (optional)
		#[arg(short, long, help = "Additional transfer data")]
		data: Option<String>,
	},

	/// List NFTs owned by an address
	#[command(about = "List NFTs owned by an address")]
	List {
		/// Owner address
		#[arg(short, long, help = "Address to check for NFTs")]
		owner: String,

		/// Contract hash (optional, lists from all contracts if not specified)
		#[arg(short, long, help = "Specific contract to check")]
		contract: Option<String>,

		/// Show detailed information
		#[arg(short, long, help = "Show detailed NFT information")]
		detailed: bool,
	},

	/// Get NFT information
	#[command(about = "Get detailed information about an NFT")]
	Info {
		/// Contract hash of the NFT collection
		#[arg(short, long, help = "NFT contract hash")]
		contract: String,

		/// Token ID
		#[arg(short = 'i', long, help = "UTF-8 token ID or 0x-prefixed hexadecimal bytes")]
		token_id: String,
	},

	/// Get NFT metadata
	#[command(about = "Get NFT metadata")]
	Metadata {
		/// Contract hash of the NFT collection
		#[arg(short, long, help = "NFT contract hash")]
		contract: String,

		/// Token ID
		#[arg(short = 'i', long, help = "UTF-8 token ID or 0x-prefixed hexadecimal bytes")]
		token_id: String,

		/// Save the on-chain properties as JSON using a generated name
		#[arg(short, long)]
		download: bool,

		/// Save the on-chain properties as JSON at this path
		#[arg(short, long, value_name = "PATH")]
		output: Option<PathBuf>,
	},

	/// Burn an NFT
	#[command(about = "Burn (destroy) an NFT")]
	Burn {
		#[command(flatten)]
		action: NftAction,

		/// Owner address
		#[arg(short, long, help = "Current owner address")]
		owner: String,
	},

	/// Set NFT properties
	#[command(about = "Set properties for an NFT")]
	SetProperties {
		#[command(flatten)]
		action: NftAction,

		/// Properties (JSON format)
		#[arg(short, long, help = "Properties in JSON format")]
		properties: String,

		/// Signing account (uses wallet default if omitted)
		#[arg(short, long, help = "Signing account address")]
		account: Option<String>,
	},

	/// Get collection information
	#[command(about = "Get information about an NFT collection")]
	Collection {
		/// Contract hash of the NFT collection
		#[arg(short, long, help = "NFT contract hash")]
		contract: String,
	},
}

// Resolve the precision of a divisible transfer only after checking the
// sender and network. The same parameters drive simulation and submission.
enum NftCall {
	Prepared(&'static str, Vec<ContractParameter>),
	DivisibleTransfer { recipient: H160, amount: String, id: Vec<u8>, data: ContractParameter },
}

/// Keep read-only queries independent of wallets and transaction prompts.
pub async fn handle_nft_command(args: NftArgs, state: &mut CliState) -> Result<(), CliError> {
	let recipient = |address: &str| {
		address
			.address_to_script_hash()
			.map_err(|err| CliError::InvalidInput(format!("Invalid recipient address: {err}")))
	};
	let token =
		|action: &NftAction| token_id_bytes(&action.token_id).map(ContractParameter::byte_array);
	let (action, call, sender) = match args.command {
		NftCommands::Mint { action, to, metadata, properties, account } => {
			let mut params = vec![ContractParameter::h160(&recipient(&to)?), token(&action)?];
			if let Some(uri) = metadata {
				params.push(ContractParameter::string(uri));
			}
			if let Some(value) = properties {
				params.push(json_contract_parameter(&value, "properties")?);
			}
			(action, NftCall::Prepared("mint", params), account)
		},
		NftCommands::Transfer { action, from, to, amount, data } => {
			let recipient = recipient(&to)?;
			let id = token_id_bytes(&action.token_id)?;
			let data = optional_data_parameter(data)?;
			let call = match amount {
				Some(amount) => NftCall::DivisibleTransfer { recipient, amount, id, data },
				None => NftCall::Prepared(
					"transfer",
					vec![
						ContractParameter::h160(&recipient),
						ContractParameter::byte_array(id),
						data,
					],
				),
			};
			(action, call, Some(from))
		},
		NftCommands::Burn { action, owner } => {
			let params = vec![token(&action)?];
			(action, NftCall::Prepared("burn", params), Some(owner))
		},
		NftCommands::SetProperties { action, properties, account } => {
			let params = vec![token(&action)?, json_contract_parameter(&properties, "properties")?];
			(action, NftCall::Prepared("setProperties", params), account)
		},
		NftCommands::List { owner, contract, detailed } => {
			return handle_list_nfts(owner, contract, detailed, state).await;
		},
		NftCommands::Info { contract, token_id } => {
			return handle_nft_info(contract, token_id, state).await;
		},
		NftCommands::Metadata { contract, token_id, download, output } => {
			return handle_nft_metadata(contract, token_id, download, output, state).await;
		},
		NftCommands::Collection { contract } => {
			return handle_collection_info(contract, state).await;
		},
	};
	send_nft_transaction(action, call, sender.as_deref(), state).await
}

fn token_id_bytes(token_id: &str) -> Result<Vec<u8>, CliError> {
	if let Some(digits) = token_id.strip_prefix("0x").or_else(|| token_id.strip_prefix("0X")) {
		if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
			return Err(CliError::InvalidInput("Invalid token-id hex".into()));
		}
		return hex::decode(digits)
			.map_err(|e| CliError::InvalidInput(format!("Invalid token-id hex: {e}")));
	}
	if token_id.is_empty() {
		return Err(CliError::InvalidInput("Supply a UTF-8 token ID or 0x-prefixed hex".into()));
	}
	Ok(token_id.as_bytes().to_vec())
}

fn display_token_id(id: &[u8]) -> String {
	format!("0x{}", hex::encode(id))
}

fn optional_data_parameter(data: Option<String>) -> Result<ContractParameter, CliError> {
	let Some(data) = data else {
		return Ok(ContractParameter::any());
	};

	let trimmed = data.trim();
	if trimmed.is_empty() {
		return Ok(ContractParameter::any());
	}

	match neo3::neo_types::parse_contract_data(trimmed) {
		Ok(value) => Ok(value),
		// Free-form text is accepted here, but invalid VM values inside
		// syntactically valid JSON must not silently turn into strings.
		Err(neo3::TypeError::Deserialization(_)) => Ok(ContractParameter::string(data)),
		Err(err) => Err(CliError::InvalidInput(format!("Invalid transfer data: {err}"))),
	}
}

fn json_contract_parameter(input: &str, label: &str) -> Result<ContractParameter, CliError> {
	neo3::neo_types::parse_contract_data(input)
		.map_err(|e| CliError::InvalidInput(format!("Invalid {label} JSON: {e}")))
}

async fn send_nft_transaction(
	action: NftAction,
	call: NftCall,
	signer_address: Option<&str>,
	state: &mut CliState,
) -> Result<(), CliError> {
	let contract_hash = parse_h160(&action.contract, "contract hash")?;
	if let Some(path) = action.wallet {
		state.wallet = Some(super::defi::utils::load_wallet(&path, None).await?);
		state.wallet_path = Some(path);
		state.wallet_password = None;
	}
	let wallet = state.wallet.as_ref();
	let sender = match signer_address {
		Some(address) => address
			.address_to_script_hash()
			.map_err(|e| CliError::InvalidInput(format!("Invalid signer address: {e}")))?,
		None => wallet
			.and_then(|w| w.default_account())
			.ok_or_else(|| {
				CliError::Wallet(
					"Specify --account or provide a --wallet with a default account".into(),
				)
			})?
			.get_script_hash(),
	};
	if !action.dry_run || wallet.is_some() {
		let account = wallet
			.ok_or_else(|| {
				CliError::Wallet("Supply --wallet PATH to sign or use --dry-run".into())
			})?
			.get_account(&sender)
			.ok_or_else(|| CliError::Wallet("Sender not found in wallet".into()))?;
		if !action.dry_run {
			super::check_local_signer(account)?;
		}
	}
	let client = state.checked_rpc_client().await?;
	let (method, params, share) = match call {
		NftCall::Prepared(method, params) => (method, params, None),
		NftCall::DivisibleTransfer { recipient, amount, id, data } => {
			let mut collection = NftContract::new(&contract_hash, Some(client));
			let decimals = collection
				.get_decimals()
				.await
				.map_err(|e| CliError::Rpc(format!("Failed to read NFT decimals: {e}")))?;
			if decimals == 0 {
				return Err(CliError::InvalidInput("Omit --amount for a non-divisible NFT".into()));
			}
			let (display, units) =
				super::defi::utils::parse_amount_with_decimals(&amount, decimals)?;
			let params = collection
				.divisible_transfer_parameters(&sender, &recipient, units, id, Some(data))
				.await
				.map_err(|e| CliError::InvalidInput(e.to_string()))?;
			("transfer", params, Some(display))
		},
	};
	let simulation = client
		.invoke_function_diagnostics(
			contract_hash,
			method.to_string(),
			params.clone(),
			vec![Signer::from(AccountSigner::called_by_entry_hash160(sender)?)],
		)
		.await?;
	if method == "transfer" {
		super::validate_transfer_result(&simulation)?;
	} else if simulation.has_state_fault() {
		return Err(CliError::TransactionFailed(format!(
			"NFT {method} failed: {}",
			simulation.exception.as_deref().unwrap_or("VM fault")
		)));
	} else if matches!(simulation.stack.as_slice(), [StackItem::Boolean(false)]) {
		// These contract-specific methods may return void or a minted ID.
		// An explicit negative result must still stop before confirmation.
		return Err(CliError::TransactionFailed(format!("NFT {method} returned false")));
	}
	let gas = super::format_gas_consumed(&simulation.gas_consumed)?;
	let signer = sender.to_address();
	if action.dry_run && state.json_output {
		let mut result = serde_json::json!({
			"contract": contract_hash, "method": method, "sender": signer, "parameters": params,
			"dry_run": true, "vmstate": "HALT", "gas_consumed": gas, "stack": simulation.stack,
		});
		if let Some(share) = share {
			result["amount_display"] = share.to_fixed_string().into();
			result["amount"] = share.raw().into();
			result["decimals"] = share.decimals().into();
		}
		return output_json(state, &result);
	}
	if let Some(share) = share {
		print_info(&format!("NFT share: {} ({} base units)", share.to_fixed_string(), share.raw()));
	}
	print_info(&format!("Sender: {signer}"));
	print_info(&format!("Contract: {contract_hash:#x}  Method: {method}"));
	print_info(&format!("Parameters: {}", serde_json::to_string(&params)?));
	print_info(&format!("Simulation halted. GAS consumed: {gas}"));
	if action.dry_run {
		print_success("No transaction signed or broadcast.");
		return Ok(());
	}

	if !prompt_yes_no("Submit this NFT transaction?")? {
		return Err(CliError::UserCancelled("NFT transaction cancelled by user".into()));
	}
	let wallet = wallet.ok_or(CliError::NoWallet)?;
	let prompted;
	let password = match state.wallet_password.as_deref() {
		Some(value) => value,
		None if wallet.get_account(&sender).is_some_and(|a| a.key_pair().is_some()) => "",
		None => {
			prompted = prompt_password("Enter wallet password")?;
			&prompted
		},
	};
	let account = wallet
		.account_for_signing(&sender, password)
		.map_err(|e| CliError::Wallet(e.to_string()))?;
	let signers = vec![Signer::from(AccountSigner::called_by_entry(&account)?)];
	let script = ScriptBuilder::new()
		.contract_call(&contract_hash, method, &params, None)?
		.to_bytes();
	let builder = TransactionBuilder::with_client(client)
		.nonce(rand::random::<u32>())?
		.valid_until_block(super::transaction_expiry(client, wallet).await?)?
		.set_script(Some(script))
		.set_signers(signers)?;
	let mut tx =
		if method == "transfer" { builder.sign_transfer().await? } else { builder.sign().await? };
	let tx_id = super::submit_transaction(&mut tx).await?;
	print_success(&format!("NFT transaction submitted: {tx_id:#x}"));
	Ok(())
}

/// List NFTs owned by an address
async fn handle_list_nfts(
	owner: String,
	contract: Option<String>,
	detailed: bool,
	state: &mut CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let owner_hash = owner
		.address_to_script_hash()
		.map_err(|e| CliError::InvalidInput(format!("Invalid owner address '{owner}': {e}")))?;
	let filter = contract.as_deref().map(|hash| parse_h160(hash, "contract hash")).transpose()?;

	let mut balances = rpc_client
		.get_nep11_balances(owner_hash)
		.await
		.map_err(|e| CliError::Network(format!("Failed to get NEP-11 balances: {e}")))?;

	if let Some(hash) = filter {
		balances
			.balances
			.retain(|entry| script_hash_from_uint160(&entry.asset_hash) == hash);
	}
	if detailed || state.json_output {
		// The upstream serde model exposes IDs as byte arrays and BigInt as
		// limbs. Keep IDs copyable and amounts exact for JSON clients.
		#[derive(serde::Serialize)]
		struct Token {
			token_id: String,
			amount: String,
			amount_display: String,
			last_updated_block: u32,
		}
		#[derive(serde::Serialize)]
		struct Balance {
			asset_hash: H160,
			name: String,
			symbol: String,
			decimals: u8,
			tokens: Vec<Token>,
		}
		#[derive(serde::Serialize)]
		struct List {
			address: String,
			balances: Vec<Balance>,
		}
		let mut groups = Vec::with_capacity(balances.balances.len());
		for balance in balances.balances {
			let mut tokens = Vec::with_capacity(balance.tokens.len());
			for token in balance.tokens {
				let amount = token.amount.to_string();
				tokens.push(Token {
					token_id: display_token_id(&token.token_id),
					amount_display: display_amount(&amount, balance.decimals)?,
					amount,
					last_updated_block: token.last_updated_block,
				});
			}
			groups.push(Balance {
				asset_hash: script_hash_from_uint160(&balance.asset_hash),
				name: balance.name,
				symbol: balance.symbol,
				decimals: balance.decimals,
				tokens,
			});
		}
		return output_json(state, &List { address: owner, balances: groups });
	}

	print_section_header("NFT Collection");
	let mut table = create_table();
	table.set_header(vec![
		Cell::new("Contract").fg(Color::Cyan),
		Cell::new("Symbol").fg(Color::Cyan),
		Cell::new("Token ID").fg(Color::Cyan),
		Cell::new("Amount").fg(Color::Cyan),
		Cell::new("Base units").fg(Color::Cyan),
		Cell::new("Updated").fg(Color::Cyan),
	]);

	let mut rows = 0usize;
	for balance in balances.balances {
		let contract = script_hash_from_uint160(&balance.asset_hash).to_hex_big_endian();
		for token in balance.tokens {
			rows += 1;
			let token_id_display = display_token_id(&token.token_id);
			let raw = token.amount.to_string();
			table.add_row(vec![
				Cell::new(&contract).fg(Color::Blue),
				Cell::new(&balance.symbol).fg(Color::Green),
				Cell::new(token_id_display).fg(Color::White),
				Cell::new(display_amount(&raw, balance.decimals)?).fg(Color::Yellow),
				Cell::new(raw).fg(Color::Yellow),
				Cell::new(token.last_updated_block.to_string()).fg(Color::Yellow),
			]);
		}
	}

	println!("{table}");
	print_success(&format!("Found {rows} NFT token(s)"));
	Ok(())
}

/// Get NFT information
async fn handle_nft_info(
	contract: String,
	token_id: String,
	state: &mut CliState,
) -> Result<(), CliError> {
	let hash = parse_h160(&contract, "contract hash")?;
	let id = token_id_bytes(&token_id)?;
	let properties = fetch_properties(state, hash, &id).await?;
	output_json(
		state,
		&serde_json::json!({
			"contract":hash,"token_id":display_token_id(&id),"properties":properties,
		}),
	)
}

async fn fetch_properties(
	state: &CliState,
	hash: H160,
	id: &[u8],
) -> Result<neo3::neo_protocol::Nep11Properties, CliError> {
	state
		.get_rpc_client()?
		.get_nep11_properties_bytes(hash, id)
		.await
		.map_err(|err| CliError::Rpc(format!("Failed to get NFT properties: {err}")))
}

async fn handle_nft_metadata(
	contract: String,
	token_id: String,
	download: bool,
	output: Option<PathBuf>,
	state: &CliState,
) -> Result<(), CliError> {
	let hash = parse_h160(&contract, "contract hash")?;
	let id = token_id_bytes(&token_id)?;
	let properties = fetch_properties(state, hash, &id).await?;
	if !download && output.is_none() {
		return output_json(state, &properties);
	}

	let path = output.unwrap_or_else(|| {
		PathBuf::from(format!("nft_{}_{}_metadata.json", hex::encode(hash), hex::encode(&id)))
	});
	let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
	let mut staged = tempfile::NamedTempFile::new_in(dir)?;
	serde_json::to_writer_pretty(&mut staged, &properties)?;
	staged.persist_noclobber(&path).map_err(|err| CliError::Io(err.error))?;
	if state.json_output {
		output_json(state, &serde_json::json!({"path":path}))
	} else {
		print_success(&format!("Metadata saved to {}", path.display()));
		Ok(())
	}
}

async fn handle_collection_info(contract: String, state: &mut CliState) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let contract_hash = parse_h160(&contract, "contract hash")?;
	let contract_state = rpc_client
		.get_contract_state(contract_hash)
		.await
		.map_err(|e| CliError::Network(format!("Failed to get NFT contract: {e}")))?;

	output_json(state, &contract_state)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn transfer_data_distinguishes_text_from_invalid_vm_input() {
		let data = |s: &str| optional_data_parameter(Some(s.to_owned()));
		assert_eq!(data("  memo  ").unwrap(), ContractParameter::string("  memo  ".into()));
		assert_eq!(data(" ").unwrap(), ContractParameter::any());
		assert!(data(r#"{"field":1.5}"#).is_err());
		assert!(data("1e200").is_err());
		let properties = r#"{"id":18446744073709551617,"name":"0x01"}"#;
		let arg = json_contract_parameter(properties, "properties").unwrap();
		assert_eq!(data(properties).unwrap(), arg);
		assert_eq!(arg.to_map().unwrap()[0].1.to_json()["value"], "18446744073709551617");
		assert!(json_contract_parameter("unquoted", "properties").is_err());
	}
}
