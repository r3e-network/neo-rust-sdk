mod native;
mod nns;
mod notary;
#[cfg(test)]
mod tests;

use crate::commands::{parse_account_hash as account_hash, parse_h160};
use crate::{errors::CliError, print_info, print_success, prompt_password};
use clap::{Args, Subcommand};
use native::{
	contract_read_error, designated, list_blocked_accounts, list_candidates, list_contracts,
	list_native_contracts, list_whitelist_fees, neo_account, show_policy,
};
use neo3::{
	builder::{AccountSigner, ScriptBuilder, Transaction, TransactionBuilder},
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_contract::{
		ContractManagement, OracleContract, Role, SmartContractTrait, simulate_contract_verify,
	},
	neo_types::{ContractManifest, NefFile},
	neo_wallets::{Wallet, WalletTrait},
	prelude::*,
};
use primitive_types::H160;
use std::path::PathBuf;

#[derive(Args, Debug)]
pub struct ContractArgs {
	#[command(flatten)]
	pub command: ContractCommands,
}

// Construct this large command tree only when clap enters "contract".
// Eagerly nesting the generated builders can exhaust the default 1 MiB
// Windows stack in unoptimized builds, even for "version".
impl Args for ContractCommands {
	fn augment_args(cmd: clap::Command) -> clap::Command {
		cmd.defer(|cmd| {
			Self::augment_subcommands(cmd)
				.subcommand_required(true)
				.arg_required_else_help(true)
		})
	}

	fn augment_args_for_update(cmd: clap::Command) -> clap::Command {
		cmd.defer(Self::augment_subcommands_for_update)
	}
}

#[derive(Args, Debug, Default)]
pub struct ContractExecution {
	/// NEP-6 wallet file. Signing prompts for the password
	#[arg(short, long)]
	wallet: Option<PathBuf>,

	/// Payer address, or an address to simulate without opening a wallet
	#[arg(short, long)]
	account: Option<String>,

	/// Simulate the method without signing or submitting a transaction
	#[arg(short, long, visible_alias = "dry-run")]
	pub test_invoke: bool,
}

#[derive(Args, Debug)]
pub struct IteratorOptions {
	/// Maximum number of entries to return
	#[arg(long,default_value_t=100,value_parser=clap::value_parser!(i32).range(1..))]
	limit: i32,

	/// Maximum entries requested per iterator traversal
	#[arg(long,default_value_t=100,value_parser=clap::value_parser!(i32).range(1..))]
	batch_size: i32,

	/// Read the prefix in one VM script without an iterator session
	#[arg(long, conflicts_with = "batch_size")]
	expand: bool,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NodeRole {
	StateValidator,
	Oracle,
	NeofsAlphabet,
	Notary,
}

impl From<NodeRole> for Role {
	fn from(value: NodeRole) -> Self {
		match value {
			NodeRole::StateValidator => Self::StateValidator,
			NodeRole::Oracle => Self::Oracle,
			NodeRole::NeofsAlphabet => Self::NeoFSAlphabetNode,
			NodeRole::Notary => Self::P2PNotary,
		}
	}
}

#[derive(Subcommand, Debug)]
pub enum ContractCommands {
	/// Get deployed contract metadata and manifest
	Get {
		/// Contract script hash
		#[arg(short, long, required_unless_present = "id", conflicts_with = "id")]
		script_hash: Option<String>,

		/// Signed contract ID, including negative IDs for native contracts
		#[arg(long, allow_negative_numbers = true)]
		id: Option<i32>,
	},

	/// Get a native contract by name
	Native {
		/// Native contract name (for example NeoToken, GasToken, PolicyContract)
		#[arg(short, long)]
		name: String,
	},

	/// Deploy a smart contract
	Deploy {
		/// Path to the contract file (.nef)
		#[arg(short, long)]
		nef: PathBuf,

		/// Path to the contract manifest file (.json)
		#[arg(short, long)]
		manifest: PathBuf,

		#[command(flatten)]
		execution: ContractExecution,
	},

	/// Update an existing contract
	Update {
		/// Contract script hash
		#[arg(short, long)]
		script_hash: String,

		/// Path to the new contract file (.nef)
		#[arg(short, long)]
		nef: PathBuf,

		/// Path to the new contract manifest file (.json)
		#[arg(short, long)]
		manifest: PathBuf,

		#[command(flatten)]
		execution: ContractExecution,
	},

	/// Invoke a contract method
	Invoke {
		/// Contract script hash
		#[arg(short, long)]
		script_hash: String,

		/// Method name
		#[arg(short, long)]
		method: String,

		/// JSON array of N3 typed parameters or shorthand values
		///
		/// Use 0x for bytes and @ for an N3 address or Hash160. Use a
		/// typed String object to keep either prefix as literal text.
		#[arg(short, long)]
		params: Option<String>,

		#[command(flatten)]
		execution: ContractExecution,
	},

	/// Call a contract method without submitting a transaction
	Call {
		/// Contract script hash
		#[arg(short, long)]
		script_hash: String,

		/// Method name
		#[arg(short, long)]
		method: String,

		/// JSON array of N3 typed parameters or shorthand values
		///
		/// Use 0x for bytes and @ for an N3 address or Hash160. Use a
		/// typed String object to keep either prefix as literal text.
		#[arg(short, long)]
		params: Option<String>,
	},

	/// Simulate the verification trigger without authenticating signatures
	PreviewVerify {
		/// Contract script hash
		#[arg(short, long)]
		script_hash: String,
		/// JSON array of verification arguments, using the same syntax as call
		#[arg(short, long)]
		params: Option<String>,
		/// Simulated CalledByEntry signer address or hash. Repeat in transaction order
		#[arg(short, long)]
		account: Vec<String>,
	},

	/// Read contract storage
	Storage {
		/// Contract script hash
		#[arg(short, long)]
		script_hash: String,

		/// Storage key as hex string
		#[arg(short, long)]
		key: String,
	},

	/// Find contract storage by key prefix
	FindStorage {
		/// Contract script hash
		#[arg(short, long)]
		script_hash: String,

		/// Storage key prefix as hex string
		#[arg(short, long)]
		prefix: String,

		#[command(flatten)]
		paging: super::storage::Paging,
	},

	/// List deployed non-native contracts by ID and script hash
	List(IteratorOptions),

	/// List eligible NEO voting candidates and their vote totals
	Candidates(IteratorOptions),

	/// Show NEO balance, voting target and accumulated GAS per vote
	NeoAccount {
		/// N3 address or 20-byte script hash
		#[arg(long, short)]
		account: String,
	},

	/// Query Neo Name Service and simulate changes
	Nns(nns::NnsArgs),

	/// Show designated node public keys at a block height
	Designated {
		#[arg(long, value_enum)]
		role: NodeRole,
		/// Block index, defaults to the most recently persisted block
		#[arg(long)]
		height: Option<u32>,
	},

	/// Read the Notary deposit, expiration and current minimum for an account
	Notary {
		/// N3 address or script hash of the deposit owner
		#[arg(long, short)]
		account: String,
	},

	/// Simulate a Notary GAS deposit without signing or broadcasting
	PreviewNotaryDeposit {
		/// Payer address or script hash, used as the first signer
		#[arg(long, short)]
		account: String,
		/// Deposit owner address or script hash. Defaults to the payer
		#[arg(long)]
		beneficiary: Option<String>,
		/// Decimal GAS amount with up to eight fractional digits
		#[arg(long)]
		amount: String,
		/// Absolute expiration block, subject to the owner's current lock
		#[arg(long, value_parser=clap::value_parser!(u32).range(2..))]
		till: u32,
	},

	/// Simulate extending the owner's Notary deposit lock
	PreviewNotaryLock {
		/// N3 address or script hash of the deposit owner
		#[arg(long, short)]
		account: String,
		/// Absolute expiration block
		#[arg(long,value_parser=clap::value_parser!(u32).range(2..))]
		till: u32,
	},

	/// Simulate withdrawing an unlocked Notary deposit
	PreviewNotaryWithdraw {
		/// N3 address or script hash of the deposit owner
		#[arg(long, short)]
		account: String,
		/// Destination address or script hash. Defaults to the owner
		#[arg(long)]
		to: Option<String>,
	},

	/// List native contracts
	ListNativeContracts,

	/// Show the native oracle request fee, excluding response execution
	OraclePrice,

	/// List script hashes blocked by network policy
	BlockedAccounts(IteratorOptions),

	/// List contract methods with a fixed execution fee
	WhitelistFees(IteratorOptions),

	/// Show current network policy values
	Policy,
}

/// CLI state is defined in wallet.rs
pub async fn handle_contract_command(
	args: ContractArgs,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	match args.command {
		ContractCommands::Get { script_hash, id } => get_contract(script_hash, id, state).await,
		ContractCommands::Native { name } => get_native_contract(name, state).await,
		ContractCommands::Deploy { nef, manifest, execution } => {
			publish_contract(None, nef, manifest, execution, state).await
		},
		ContractCommands::Update { script_hash, nef, manifest, execution } => {
			publish_contract(Some(script_hash), nef, manifest, execution, state).await
		},
		ContractCommands::Invoke { script_hash, method, params, execution } => {
			invoke_contract(script_hash, method, params, execution, state).await
		},
		ContractCommands::Call { script_hash, method, params } => {
			let execution = ContractExecution { test_invoke: true, ..Default::default() };
			invoke_contract(script_hash, method, params, execution, state).await
		},
		ContractCommands::PreviewVerify { script_hash, params, account } => {
			preview_verify(state, &script_hash, params.as_deref(), &account).await
		},
		ContractCommands::Storage { script_hash, key } => {
			super::storage::read(state, parse_h160(&script_hash, "contract hash")?, &key).await
		},
		ContractCommands::FindStorage { script_hash, prefix, paging } => {
			super::storage::find(state, parse_h160(&script_hash, "contract hash")?, &prefix, paging)
				.await
		},
		ContractCommands::List(opts) => list_contracts(state, opts).await,
		ContractCommands::Candidates(opts) => list_candidates(state, opts).await,
		ContractCommands::NeoAccount { account } => neo_account(state, &account).await,
		ContractCommands::Nns(args) => nns::run(state, args).await,
		ContractCommands::Designated { role, height } => designated(state, role, height).await,
		ContractCommands::Notary { account } => notary::status(state, &account).await,
		ContractCommands::PreviewNotaryDeposit { account, beneficiary, amount, till } => {
			notary::preview(state, &account, beneficiary.as_deref(), &amount, till).await
		},
		ContractCommands::PreviewNotaryLock { account, till } => {
			notary::preview_lock(state, &account, till).await
		},
		ContractCommands::PreviewNotaryWithdraw { account, to } => {
			notary::preview_withdraw(state, &account, to.as_deref()).await
		},
		ContractCommands::ListNativeContracts => list_native_contracts(state).await,
		ContractCommands::OraclePrice => {
			let price = OracleContract::new(Some(state.checked_rpc_client().await?))
				.get_price()
				.await
				.map_err(contract_read_error)?;
			let gas = super::format_gas_units(price)?;
			if state.json_output {
				return super::output_json(
					state,
					&serde_json::json!({"base_units":price.to_string(),"gas":gas}),
				);
			}
			println!("Oracle request price: {gas} GAS");
			Ok(())
		},
		ContractCommands::BlockedAccounts(opts) => list_blocked_accounts(state, opts).await,
		ContractCommands::WhitelistFees(opts) => list_whitelist_fees(state, opts).await,
		ContractCommands::Policy => show_policy(state).await,
	}
}

async fn get_contract(
	script_hash: Option<String>,
	id: Option<i32>,
	state: &crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let contract = match (script_hash, id) {
		(Some(hash), None) => {
			let hash = parse_h160(&hash, "contract hash")?;
			state.checked_rpc_client().await?.get_contract_state(hash).await
		},
		(None, Some(id)) => {
			state.checked_rpc_client().await?.get_contract_state_by_id(i64::from(id)).await
		},
		_ => return Err(CliError::Input("Specify exactly one of --script-hash and --id".into())),
	}
	.map_err(|e| CliError::Network(format!("Failed to get contract: {e}")))?;
	super::output_json(state, &contract)
}

async fn get_native_contract(
	name: String,
	state: &crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let contract = state
		.checked_rpc_client()
		.await?
		.get_native_contract_state(&name)
		.await
		.map_err(|e| CliError::Network(format!("Failed to get native contract '{name}': {e}")))?;
	super::output_json(state, &contract)
}

// A read-only preview may name a public address without a wallet.
fn contract_payer(
	wallet: Option<&Wallet>,
	address: Option<&str>,
) -> Result<Option<H160>, CliError> {
	if let Some(address) = address {
		let hash = H160::from_address(address)
			.map_err(|err| CliError::Input(format!("Invalid account address: {err}")))?;
		if wallet.is_some_and(|w| w.get_account(&hash).is_none()) {
			return Err(CliError::Wallet(format!("Account not found: {address}")));
		}
		return Ok(Some(hash));
	}
	wallet
		.map(|w| {
			w.default_account()
				.map(|a| a.get_script_hash())
				.ok_or_else(|| CliError::Wallet("No default account in wallet".into()))
		})
		.transpose()
}

async fn sign_contract_call<'a, P: JsonRpcProvider + 'static>(
	client: &'a RpcClient<P>,
	wallet: &Wallet,
	address: Option<&str>,
	script: Vec<u8>,
	password: impl FnOnce() -> std::io::Result<String>,
) -> Result<Transaction<'a, P>, CliError> {
	let payer = contract_payer(Some(wallet), address)?.ok_or(CliError::NoWallet)?;
	super::check_local_signer(wallet.get_account(&payer).ok_or(CliError::NoAccount)?)?;
	let signer = AccountSigner::called_by_entry_hash160(payer)?;
	let expiry = super::transaction_expiry(client, wallet).await?;
	// Price the exact script once. A failed execution must stop before broadcast.
	let builder = TransactionBuilder::with_client(client)
		.nonce(rand::random::<u32>())?
		.valid_until_block(expiry)?
		.set_script(Some(script))
		.set_signers(vec![signer.into()])?
		.disallow_transmission_on_fault();
	wallet
		.sign_transaction(builder, &payer.to_address(), &password()?)
		.await
		.map_err(|e| CliError::Transaction(e.to_string()))
}

async fn submit_contract_call(
	state: &super::wallet::CliState,
	wallet: &Wallet,
	account: Option<&str>,
	hash: &H160,
	method: &str,
	params: &[ContractParameter],
) -> Result<H256, CliError> {
	let script = ScriptBuilder::new().contract_call(hash, method, params, None)?.to_bytes();
	let mut tx = sign_contract_call(state.get_rpc_client()?, wallet, account, script, || {
		prompt_password("Enter wallet password")
	})
	.await?;
	print_info(&format!(
		"Estimated system fee: {} GAS",
		super::format_gas_consumed(&tx.sys_fee.to_string())?
	));
	print_info(&format!(
		"Network fee: {} GAS",
		super::format_gas_consumed(&tx.net_fee.to_string())?
	));
	super::submit_transaction(&mut tx).await
}

async fn publish_contract(
	target: Option<String>,
	nef_path: PathBuf,
	manifest_path: PathBuf,
	execution: ContractExecution,
	state: &super::wallet::CliState,
) -> Result<(), CliError> {
	if !execution.test_invoke && execution.wallet.is_none() && state.wallet.is_none() {
		return Err(CliError::NoWallet);
	}
	let (hash, method) = match target {
		Some(target) => (parse_h160(&target, "contract hash")?, "update"),
		None => (ContractManagement::new(Some(state.get_rpc_client()?)).script_hash(), "deploy"),
	};
	let nef_bytes = std::fs::read(&nef_path)
		.map_err(|e| CliError::Input(format!("Cannot read NEF {}: {e}", nef_path.display())))?;
	NefFile::from_bytes(&nef_bytes)
		.map_err(|e| CliError::Input(format!("Failed to parse NEF file: {e}")))?;
	let manifest = std::fs::read(&manifest_path).map_err(|e| {
		CliError::Input(format!("Cannot read manifest {}: {e}", manifest_path.display()))
	})?;
	serde_json::from_slice::<ContractManifest>(&manifest)
		.map_err(|e| CliError::Input(format!("Failed to parse manifest: {e}")))?;
	// The deployed contract is the call target for update. Like the SDK
	// builder, pass only the NEF and manifest to the two-argument method.
	let params =
		vec![ContractParameter::byte_array(nef_bytes), ContractParameter::byte_array(manifest)];
	execute_contract(state, execution, hash, method, params).await
}

fn contract_parameters(params: Option<&str>) -> Result<Vec<ContractParameter>, CliError> {
	Ok(params
		.map(parse_contract_arguments)
		.transpose()
		.map_err(|e| CliError::Input(format!("Invalid JSON parameters: {e}")))?
		.unwrap_or_default())
}

async fn preview_verify(
	state: &super::wallet::CliState,
	script_hash: &str,
	params: Option<&str>,
	accounts: &[String],
) -> Result<(), CliError> {
	let hash = parse_h160(script_hash, "contract hash")?;
	let params = contract_parameters(params)?;
	let mut signers = Vec::with_capacity(accounts.len());
	for account in accounts {
		signers.push(AccountSigner::called_by_entry_hash160(account_hash(account)?)?.into());
	}
	let accepted =
		simulate_contract_verify(state.checked_rpc_client().await?, hash, params, signers)
			.await
			.map_err(contract_read_error)?;
	if state.json_output {
		return super::output_json(
			state,
			&serde_json::json!({
				"script_hash":hash,"simulated":true,"accepted":accepted
			}),
		);
	}
	println!("Verification simulation accepted: {accepted}");
	println!("Signer accounts are simulated. No transaction was signed or submitted.");
	Ok(())
}

async fn invoke_contract(
	script_hash: String,
	method: String,
	params: Option<String>,
	execution: ContractExecution,
	state: &super::wallet::CliState,
) -> Result<(), CliError> {
	let parameters = contract_parameters(params.as_deref())?;
	let hash = parse_h160(&script_hash, "contract hash")?;
	execute_contract(state, execution, hash, &method, parameters).await
}

async fn execute_contract(
	state: &super::wallet::CliState,
	execution: ContractExecution,
	contract_hash: H160,
	method: &str,
	parameters: Vec<ContractParameter>,
) -> Result<(), CliError> {
	let loaded = execution
		.wallet
		.as_deref()
		.map(Wallet::load_from_file)
		.transpose()
		.map_err(|e| CliError::Wallet(format!("Failed to read wallet: {e}")))?;
	let account = execution.account.as_deref();
	if execution.test_invoke {
		// An anonymous call must not expose the wizard's current account.
		let payer = contract_payer(loaded.as_ref(), account)?;
		let rpc_client = state.checked_rpc_client().await?;
		if let Some(wallet) = &loaded {
			wallet
				.signing_network(rpc_client)
				.await
				.map_err(|err| CliError::Wallet(err.to_string()))?;
		}
		let signers = payer
			.map(AccountSigner::called_by_entry_hash160)
			.transpose()?
			.map(|signer| vec![signer.into()]);
		if !state.json_output {
			print_info(&format!("Test invoking method '{method}' on contract {contract_hash:#x}"));
		}
		let mut result = rpc_client
			.invoke_function(&contract_hash, method.into(), parameters, signers)
			.await
			.map_err(|e| CliError::Network(format!("Failed to invoke function: {e}")))?;

		// A CLI preview cannot continue a live iterator after the process exits.
		let cleanup = rpc_client.close_invocation_session(&mut result).await;
		if result.has_state_fault() {
			return Err(CliError::Contract(format!(
				"Method '{method}' failed: {}",
				result.exception.as_deref().unwrap_or("unknown VM error")
			)));
		}
		cleanup?;
		let gas = result.gas_consumed_units()?.map(super::format_gas_units).transpose()?;
		if state.json_output {
			return super::output_json(state, &result);
		}
		println!("Invocation result:");
		println!("  State: {:?}", result.state);
		if let Some(gas) = gas {
			println!("  Gas consumed: {gas} GAS");
		} else {
			println!("  Gas consumed: not reported");
		}
		println!("  Stack:");
		for (i, item) in result.stack.iter().enumerate() {
			println!("    {}: {:?}", i, item);
		}
	} else {
		let wallet = loaded.as_ref().or(state.wallet.as_ref()).ok_or(CliError::NoWallet)?;
		print_info(&format!("Invoking method '{method}' on contract {contract_hash:#x}"));
		let tx_id =
			submit_contract_call(state, wallet, account, &contract_hash, method, &parameters)
				.await?;
		print_success("Contract invocation transaction submitted");
		println!("Transaction hash: {tx_id:#x}");
	}

	Ok(())
}
