// Token operations for Neo CLI
//
// This module provides commands for interacting with NEP-17 tokens on the Neo N3 blockchain.
// It supports token information retrieval, balance checking, and token transfers.

use super::utils::{
	NetworkTypeCli, get_token_decimals, parse_amount_with_decimals,
	resolve_token_to_scripthash_with_network,
};
use crate::commands::{
	display_amount, submit_transaction, transaction_expiry, validate_transfer_result,
};
use crate::utils_core::{prompt_password, prompt_yes_no};
use crate::{commands::wallet::CliState, errors::CliError};
use colored::*;
use neo3::{
	builder::{AccountSigner, CallFlags, ScriptBuilder, Signer},
	neo_clients::{APITrait, HttpProvider, JsonRpcProvider, RpcClient},
	neo_contract::{FungibleTokenContract, FungibleTokenTrait, TokenTrait},
	neo_protocol::AccountTrait,
	neo_types::AddressExtension,
	neo_wallets::WalletTrait,
	prelude::*,
};
use primitive_types::{H160, H256};
use rand;
use std::str::FromStr;

// Local helper functions
fn print_success(message: &str) {
	println!("{}", message.green());
}

fn print_info(message: &str) {
	println!("{}", message.blue());
}

async fn optional_name(client: &RpcClient<HttpProvider>, hash: H160) -> Option<String> {
	let result = client.invoke_function(&hash, "name".into(), vec![], None).await.ok()?;
	if result.has_state_fault() {
		return None;
	}
	let [StackItem::ByteString(bytes) | StackItem::Buffer(bytes)] = result.stack.as_slice() else {
		return None;
	};
	std::str::from_utf8(bytes)
		.ok()
		.filter(|text| !text.trim().is_empty() && !text.chars().any(char::is_control))
		.map(str::to_owned)
}

async fn token_symbol(client: &RpcClient<HttpProvider>, hash: H160) -> Result<String, CliError> {
	FungibleTokenContract::new(&hash, Some(client))
		.get_symbol()
		.await
		.map_err(|err| CliError::Rpc(format!("symbol failed: {err}")))
}

/// Request independent fields together and reuse the decimal scale for formatting.
pub async fn get_token_info(contract: &str, state: &CliState) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	let network = NetworkTypeCli::from_network_string(&state.get_network_type_string());
	let hash = resolve_token_to_scripthash_with_network(contract, client, network).await?;
	let token = FungibleTokenContract::new(&hash, Some(client));
	let (symbol, decimals, supply, name) = tokio::join!(
		token_symbol(client, hash),
		get_token_decimals(&hash, client, network),
		token.get_total_supply_exact(),
		optional_name(client, hash)
	);
	let symbol = symbol?;
	let decimals = decimals?;
	let supply = display_amount(
		supply.map_err(|err| CliError::Rpc(format!("totalSupply failed: {err}")))?,
		decimals,
	)?;
	if let Some(name) = name {
		print_info(&format!("Token Name: {name}"));
	}
	print_info(&format!("Token Symbol: {symbol}"));
	print_info(&format!("Token Decimals: {decimals}"));
	print_info(&format!("Total Supply: {supply}"));
	Ok(())
}

/// Query an address without requiring a wallet.
pub async fn get_token_balance(
	contract: &str,
	target_address: &str,
	state: &CliState,
) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	let network = NetworkTypeCli::from_network_string(&state.get_network_type_string());
	let hash = resolve_token_to_scripthash_with_network(contract, client, network).await?;
	let address = address_to_script_hash(target_address)?;
	let token = FungibleTokenContract::new(&hash, Some(client));
	let (amount, symbol, decimals) = tokio::join!(
		token.get_balance_of_exact(&address),
		token_symbol(client, hash),
		get_token_decimals(&hash, client, network),
	);
	let amount = amount.map_err(|err| CliError::Rpc(format!("balanceOf failed: {err}")))?;
	let symbol = symbol?;
	print_info(&format!("Balance: {} {symbol}", display_amount(amount, decimals?)?));
	Ok(())
}

#[derive(Default)]
pub struct TransferOptions {
	pub data: Option<String>,
	pub extra_network_fee: Option<i64>,
	pub sender: Option<H160>,
	pub dry_run: bool,
}

/// Simulate first, then request approval before signing and broadcasting.
pub async fn transfer_token(
	contract: &str,
	to_address: &str,
	amount: &str,
	options: TransferOptions,
	state: &CliState,
) -> Result<(), CliError> {
	let TransferOptions { data, extra_network_fee, sender, dry_run } = options;
	let extra = u64::try_from(extra_network_fee.unwrap_or_default())
		.map_err(|_| CliError::InvalidInput("Extra network fee cannot be negative".into()))?;
	let wallet = state.wallet.as_ref().ok_or(CliError::NoWallet)?;
	let account = match sender {
		Some(hash) => wallet
			.get_account(&hash)
			.ok_or_else(|| CliError::Wallet("Sender address not found in wallet".into()))?,
		None => wallet.default_account().ok_or_else(|| {
			CliError::Wallet(
				"No default account. Select a sender with --from or set a default".into(),
			)
		})?,
	};
	let sender = sender.unwrap_or_else(|| account.get_script_hash());
	if !dry_run {
		crate::commands::check_local_signer(account)?;
	}
	let to_script_hash = address_to_script_hash(to_address).map_err(|e| {
		CliError::Wallet(format!("Failed to convert address to script hash: {}", e))
	})?;

	let rpc_client = state.checked_rpc_client().await?;
	let network_type = NetworkTypeCli::from_network_string(&state.get_network_type_string());
	let token_hash =
		resolve_token_to_scripthash_with_network(contract, rpc_client, network_type).await?;
	let (token_symbol, decimals) = tokio::try_join!(
		token_symbol(rpc_client, token_hash),
		get_token_decimals(&token_hash, rpc_client, network_type)
	)?;

	// Parse and validate amount
	let (display, token_amount) = parse_amount_with_decimals(amount, decimals)?;

	// Confirm transfer with user
	let formatted_amount = display.to_fixed_string();
	print_info(&format!(
		"Preparing to transfer {} {} to {}",
		formatted_amount, token_symbol, to_address
	));

	print_info(&format!("Sender: {}", account.get_address()));
	print_info(&format!("Token contract: {token_hash:#x}"));
	if let Some(text) = &data {
		print_info(&format!("Transfer data: {text:?}"));
	}
	if extra > 0 {
		print_info(&format!("Additional network fee: {extra} datoshi"));
	}
	if !dry_run && !prompt_yes_no("Do you want to proceed with this transfer?")? {
		return Err(CliError::UserCancelled("Transfer cancelled by user".to_string()));
	}

	// Prepare parameters for transfer method
	let mut params = vec![
		ContractParameter::h160(&sender),
		ContractParameter::h160(&to_script_hash),
		ContractParameter::integer(token_amount),
	];

	// Add data parameter if specified
	let data_param = data.map(ContractParameter::string).unwrap_or_else(ContractParameter::any);
	params.push(data_param);

	print_info("Testing transfer transaction...");

	// Diagnostics require only the sender's public script hash.
	let simulation_signers = vec![Signer::from(AccountSigner::called_by_entry_hash160(sender)?)];
	let result = rpc_client
		.invoke_function_diagnostics(
			token_hash,
			"transfer".to_string(),
			params.clone(),
			simulation_signers,
		)
		.await?;

	validate_transfer_result(&result)?;

	if dry_run {
		print_success("Transfer simulation passed. No transaction signed or broadcast.");
		return Ok(());
	}

	if !prompt_yes_no("Ready to submit transaction. Continue?")? {
		return Err(CliError::UserCancelled("Transaction cancelled by user".into()));
	}

	let prompted;
	let password = match state.wallet_password.as_deref() {
		Some(password) => password,
		None if account.key_pair().is_none() => {
			prompted = prompt_password("Enter wallet password")?;
			&prompted
		},
		None => "",
	};
	let account = wallet
		.account_for_signing(&sender, password)
		.map_err(|err| CliError::Wallet(err.to_string()))?;

	let signers = vec![Signer::from(AccountSigner::called_by_entry(&account)?)];
	let mut script = ScriptBuilder::new();
	script.contract_call(&token_hash, "transfer", &params, Some(CallFlags::ALL))?;
	let mut tx = neo3::builder::TransactionBuilder::with_client(rpc_client)
		.nonce(rand::random::<u32>())?
		.valid_until_block(transaction_expiry(rpc_client, wallet).await?)?
		.set_script(Some(script.to_bytes()))
		.set_signers(signers)?
		.set_additional_network_fee(extra)
		.sign_transfer()
		.await?;
	let tx_id = submit_transaction(&mut tx).await?;
	print_success(&format!("Transaction submitted: {tx_id:#x}"));
	if prompt_yes_no("Wait for transaction confirmation?")? {
		let (block, confirmations) = wait_for_transaction_confirmation(rpc_client, tx_id).await?;
		print_success(&format!(
			"Transfer succeeded in block {block:#x} with {confirmations} confirmations"
		));
	}
	Ok(())
}

// Helper function to convert address to script hash
fn address_to_script_hash(address: &str) -> Result<H160, CliError> {
	Address::from_str(address)
		.map_err(|_| CliError::Wallet(format!("Invalid address format: {}", address)))?
		.address_to_script_hash()
		.map_err(|e| CliError::Wallet(format!("Failed to convert address to script hash: {}", e)))
}

/// Share one deadline across inclusion and the persisted transfer result.
async fn wait_for_transaction_confirmation<P: JsonRpcProvider>(
	rpc_client: &RpcClient<P>,
	tx_hash: H256,
) -> Result<(H256, u32), CliError> {
	use tokio::time::{Duration, Instant, sleep, timeout_at};
	let deadline = Instant::now() + Duration::from_secs(600);
	let watch = async {
		let mut delay = Duration::from_secs(1);
		loop {
			let mut wait = delay;
			match rpc_client.get_transaction(tx_hash).await {
				Ok(tx) if tx.confirmations > 0 && !tx.block_hash.is_zero() => {
					if tx.vmstate == VmState::Fault {
						return Err(CliError::TransactionFailed(format!(
							"Transfer {tx_hash:#x} was included in block {:#x} with VM state FAULT",
							tx.block_hash
						)));
					}
					return Ok((tx.block_hash, tx.confirmations as u32));
				},
				Ok(_) => {},
				Err(error) if error.is_unknown_transaction() || error.is_retryable() => {
					if let Some(retry_after) = error.retry_after() {
						wait = wait.max(retry_after);
					}
				},
				Err(error) => {
					return Err(CliError::Rpc(format!("Cannot confirm {tx_hash:#x}: {error}")));
				},
			}
			sleep(wait).await;
			delay = (delay + delay / 2).min(Duration::from_secs(30));
		}
	};
	let (block, confirmations) = timeout_at(deadline, watch).await.map_err(|_| {
		CliError::Network(format!("Timed out waiting for {tx_hash:#x}. It may still be pending."))
	})??;
	let log = rpc_client
		.wait_for_transaction_log(tx_hash, deadline.saturating_duration_since(Instant::now()))
		.await
		.map_err(|error| CliError::Rpc(format!(
			"Transaction {tx_hash:#x} is in block {block:#x}, but its transfer result is unknown. Check the application log before retrying. {error}"
		)))?;
	log.require_transfer_success().map_err(|error| {
		let message = format!("Transfer {tx_hash:#x} in block {block:#x}: {error}");
		match error {
			neo3::TypeError::Transaction(_) => CliError::TransactionFailed(message),
			_ => CliError::Rpc(message),
		}
	})?;
	Ok((block, confirmations))
}

#[cfg(test)]
mod tests {
	use super::*;
	use neo3::neo_clients::{MockProvider, RpcClient};
	use serde_json::json;

	#[test]
	fn transfer_simulation_requires_a_single_true_boolean_and_no_vm_exception() {
		let mut result = neo3::InvocationResult::default();
		for stack in [
			vec![],
			vec![StackItem::Integer(1)],
			vec![StackItem::Boolean(true), StackItem::Boolean(false)],
			vec![StackItem::Boolean(false)],
		] {
			result.stack = stack;
			assert!(validate_transfer_result(&result).is_err());
		}
		result.stack = vec![StackItem::Boolean(true)];
		validate_transfer_result(&result).unwrap();
		result.exception = Some("fixture refusal".into());
		assert!(
			validate_transfer_result(&result)
				.unwrap_err()
				.to_string()
				.contains("fixture refusal")
		);
		let fault = serde_json::from_value(json!({
			"state":"FAULT","script":"EQ==","gasconsumed":"1",
			"stack":[{"type":"Boolean","value":true}]
		}))
		.unwrap();
		assert!(validate_transfer_result(&fault).is_err());
	}

	#[tokio::test]
	async fn negative_fee_is_rejected_before_opening_a_wallet() {
		let error = transfer_token(
			"GAS",
			"",
			"1",
			TransferOptions { extra_network_fee: Some(-1), ..Default::default() },
			&CliState::default(),
		)
		.await
		.unwrap_err();
		assert!(matches!(error, CliError::InvalidInput(_)));
	}

	fn included(hash: H256, state: &str) -> serde_json::Value {
		json!({
			"hash":hash, "size":1, "version":0, "nonce":0, "sender":"test",
			"sysfee":"0", "netfee":"0", "validuntilblock":100, "script":"AQ==",
			"blockhash":H256::repeat_byte(17), "confirmations":2, "vmstate":state
		})
	}

	fn persisted(hash: H256, accepted: bool) -> serde_json::Value {
		json!({"txid":hash,"executions":[{
			"trigger":"Application", "vmstate":"HALT", "gasconsumed":"1",
			"stack":[{"type":"Boolean","value":accepted}]
		}]})
	}

	#[tokio::test]
	async fn inclusion_does_not_establish_transfer_success() {
		let hash = H256::repeat_byte(42);
		for (state, reason) in [("FAULT", "FAULT"), ("HALT", "returned false")] {
			let provider = MockProvider::new();
			let client = RpcClient::new(provider.clone());
			provider.push_result("getrawtransaction", included(hash, state));
			provider.push_result("getapplicationlog", persisted(hash, false));
			let err = wait_for_transaction_confirmation(&client, hash).await.unwrap_err();
			assert!(matches!(err, CliError::TransactionFailed(_)));
			assert!(err.to_string().contains(reason), "{err}");
			assert!(err.to_string().contains(&format!("{hash:#x}")));
			assert_eq!(provider.take_requests().len(), if state == "FAULT" { 1 } else { 2 });
		}
	}

	#[tokio::test]
	async fn missing_logs_leave_the_included_transfer_unconfirmed() {
		let hash = H256::repeat_byte(42);
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_result("getrawtransaction", included(hash, "HALT"));
		provider.push_error(
			"getapplicationlog",
			neo3::neo_clients::JsonRpcError {
				code: -32601,
				message: "Method not found".into(),
				data: None,
			},
		);
		let err = wait_for_transaction_confirmation(&client, hash).await.unwrap_err();
		assert!(matches!(err, CliError::Rpc(_)));
		let reason = err.to_string();
		assert!(reason.contains("result is unknown"), "{reason}");
		assert!(reason.contains(&format!("{hash:#x}")));
		assert!(reason.contains(&format!("{:#x}", H256::repeat_byte(17))));
		assert_eq!(provider.take_requests().len(), 2);
	}

	#[tokio::test]
	async fn confirmations_must_match_the_requested_hash() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H256::repeat_byte(42);
		let block = H256::repeat_byte(17);
		provider.push_result("getrawtransaction", included(hash, "HALT"));
		provider.push_result("getapplicationlog", persisted(hash, true));
		assert_eq!(wait_for_transaction_confirmation(&client, hash).await.unwrap(), (block, 2));
		provider.push_result("getrawtransaction", included(hash, "HALT"));
		assert!(wait_for_transaction_confirmation(&client, H256::zero()).await.is_err());

		provider.push_result("getrawtransaction", included(hash, "HALT"));
		provider.push_result("getapplicationlog", persisted(H256::zero(), true));
		let err = wait_for_transaction_confirmation(&client, hash).await.unwrap_err();
		assert!(matches!(err, CliError::Rpc(_)));
		assert!(err.to_string().contains("result is unknown"));
		assert!(err.to_string().contains(&format!("{block:#x}")));
	}
}
