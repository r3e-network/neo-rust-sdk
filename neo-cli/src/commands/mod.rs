pub mod blockchain;
pub mod contract;
pub mod defi;
mod events;
pub mod fs;
pub mod neofs;
pub mod network;
pub mod nft;
mod storage;
pub mod tools;
pub mod wallet;

use crate::errors::CliError;
use neo3::{
	neo_builder::{
		AccountSigner, CallFlags, ScriptBuilder, ScriptBuilderExt, Signer, Transaction,
		TransactionBuilder,
	},
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_protocol::{Account, AccountTrait},
	neo_types::{ContractParameter, ScriptHashExtension},
	neo_wallets::Wallet,
};
use primitive_types::{H160, H256};

pub(crate) fn strip_hex_prefix(input: &str) -> &str {
	input.strip_prefix("0x").or_else(|| input.strip_prefix("0X")).unwrap_or(input)
}

pub(crate) fn parse_h160(input: &str, label: &str) -> Result<H160, CliError> {
	let bytes = hex::decode(strip_hex_prefix(input))
		.map_err(|e| CliError::Input(format!("Invalid {label} hex: {e}")))?;
	if bytes.len() != 20 {
		return Err(CliError::Input(format!("{label} must be 20 bytes")));
	}
	Ok(H160::from_slice(&bytes))
}

pub(crate) fn parse_h256(input: &str, label: &str) -> Result<H256, CliError> {
	let bytes = hex::decode(strip_hex_prefix(input))
		.map_err(|e| CliError::Input(format!("Invalid {label} hex: {e}")))?;
	if bytes.len() != 32 {
		return Err(CliError::Input(format!("{label} must be 32 bytes")));
	}
	Ok(H256::from_slice(&bytes))
}

pub(crate) fn parse_account_hash(account: &str) -> Result<H160, CliError> {
	if strip_hex_prefix(account).len() == 40
		|| account.starts_with("0x")
		|| account.starts_with("0X")
	{
		parse_h160(account, "account hash")
	} else {
		H160::from_address(account)
			.map_err(|e| CliError::Input(format!("Invalid N3 account address: {e}")))
	}
}

pub(crate) fn resolve_signing_account(
	wallet: &Wallet,
	cached_password: Option<&str>,
	sender: &H160,
) -> Result<Account, CliError> {
	let prompted;
	let password = match cached_password {
		Some(value) => value,
		None if wallet.get_account(sender).is_some_and(|a| a.key_pair().is_some()) => "",
		None => {
			prompted = crate::utils_core::prompt_password("Enter wallet password")?;
			&prompted
		},
	};
	wallet
		.account_for_signing(sender, password)
		.map_err(|err| CliError::Wallet(err.to_string()))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn build_and_sign_contract_call<'a, P: JsonRpcProvider + 'static>(
	client: &'a RpcClient<P>,
	wallet: &Wallet,
	account: &Account,
	contract: &H160,
	method: &str,
	params: &[ContractParameter],
	call_flags: Option<CallFlags>,
	additional_network_fee: Option<u64>,
	is_transfer: bool,
) -> Result<Transaction<'a, P>, CliError> {
	let signers = vec![Signer::from(AccountSigner::called_by_entry(account)?)];
	let mut script = ScriptBuilder::new();
	script.contract_call(contract, method, params, call_flags)?;
	let mut builder = TransactionBuilder::with_client(client)
		.nonce(rand::random::<u32>())?
		.valid_until_block(transaction_expiry(client, wallet).await?)?
		.set_script(Some(script.to_bytes()))
		.set_signers(signers)?;
	if let Some(extra) = additional_network_fee {
		builder = builder.set_additional_network_fee(extra);
	}
	let tx = if is_transfer { builder.sign_transfer().await? } else { builder.sign().await? };
	Ok(tx)
}

fn output_json(state: &wallet::CliState, result: &impl serde::Serialize) -> Result<(), CliError> {
	use std::io::{self, Write};
	let mut out = io::BufWriter::new(io::stdout().lock());
	if state.json_output {
		serde_json::to_writer(&mut out, result)?;
	} else {
		serde_json::to_writer_pretty(&mut out, result)?;
	}
	writeln!(out)?;
	out.flush()?;
	Ok(())
}

fn display_amount(raw: impl ToString, decimals: u8) -> Result<String, CliError> {
	neo3::sdk::DecimalAmount::try_from_raw(raw.to_string(), decimals)
		.map(|amount| amount.to_fixed_string())
		.map_err(|err| CliError::Rpc(format!("Invalid token amount: {err}")))
}

/// Normalize integer base units and decimal GAS responses using the same
/// parser as the transaction builder.
fn format_gas_consumed(value: &str) -> Result<String, CliError> {
	format_gas_units(neo3::neo_builder::parse_gas_consumed(value)?)
}

fn format_gas_units(units: impl ToString) -> Result<String, CliError> {
	let amount = neo3::sdk::DecimalAmount::try_from_raw(units.to_string(), 8)
		.map_err(|err| CliError::Transaction(err.to_string()))?;
	Ok(amount.to_fixed_string().trim_end_matches('0').trim_end_matches('.').to_owned())
}

fn validate_transfer_result(result: &neo3::InvocationResult) -> Result<(), CliError> {
	result.require_transfer_success().map_err(|error| match error {
		neo3::TypeError::UnexpectedReturnType(message) => CliError::Rpc(message),
		neo3::TypeError::Transaction(message) => CliError::TransactionFailed(message),
		other => CliError::TransactionFailed(other.to_string()),
	})
}

// Reject unusable signing accounts before any RPC call or password prompt.
// Simulations can still use the address of a watch-only or locked account.
fn check_local_signer(account: &neo3::neo_protocol::Account) -> Result<(), CliError> {
	use neo3::neo_protocol::AccountTrait;
	if account.is_locked || account.is_multi_sig() {
		return Err(CliError::Wallet(
			"Signing requires an unlocked single-signature account".into(),
		));
	}
	if account.key_pair().is_none() && account.encrypted_private_key().is_none() {
		return Err(CliError::Wallet(
			"Account cannot sign. Select a signing account or use --dry-run".into(),
		));
	}
	Ok(())
}

/// Give CLI transactions up to 100 blocks from the current height.
async fn transaction_expiry<P: JsonRpcProvider>(
	client: &RpcClient<P>,
	wallet: &Wallet,
) -> Result<u32, CliError> {
	wallet
		.signing_network(client)
		.await
		.map_err(|e| CliError::Wallet(e.to_string()))?;
	Ok(client.get_valid_until_block(100).await?)
}

async fn submit_transaction<P: JsonRpcProvider + 'static>(
	tx: &mut Transaction<'_, P>,
) -> Result<H256, CliError> {
	match tx.send_tx().await {
		Ok(response) => Ok(response.hash),
		Err(neo3::neo_builder::TransactionError::ProviderError(error))
			if let Some(hash) = tx.submitted_hash()
				&& tx.tx_id().ok() == Some(hash) =>
		{
			Err(submission_error(hash, error))
		},
		Err(error) => Err(error.into()),
	}
}

fn submission_error(hash: H256, error: neo3::neo_clients::ProviderError) -> CliError {
	CliError::Transaction(format!(
		"Broadcast of {hash:#x} returned an error ({error}). Before retrying, check the same network with blockchain tx-height --hash {hash:#x} --wait 60."
	))
}

#[cfg(test)]
mod tests {
	use super::*;
	use neo3::{
		neo_builder::{AccountSigner, TransactionBuilder},
		neo_clients::{MockProvider, RpcClient, node_version_json},
		neo_protocol::{Account, AccountTrait},
	};
	use serde_json::json;

	#[tokio::test]
	async fn expiry_uses_height_and_rejects_invalid_ranges() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_result("getblockcount", json!(42));
		let wallet = Wallet::try_new().unwrap();
		provider.push_result("getversion", node_version_json());
		assert_eq!(transaction_expiry(&client, &wallet).await.unwrap(), 141);
		for count in [0, u32::MAX] {
			provider.push_result("getblockcount", json!(count));
			assert!(transaction_expiry(&client, &wallet).await.is_err());
		}
	}

	#[tokio::test]
	async fn expiry_respects_the_wallet_and_first_node_version() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut version = node_version_json();
		version["protocol"]["network"] = json!(42);
		version["protocol"]["maxvaliduntilblockincrement"] = json!(12);
		provider.push_result("getversion", version);
		let wallet = Wallet::try_new().unwrap().with_network(43);
		let error = transaction_expiry(&client, &wallet).await.unwrap_err().to_string();
		assert!(error.contains("wallet network 43"), "{error}");
		provider.assert_request("getversion", json!([])).unwrap();
		assert!(provider.take_requests().is_empty());
		provider.push_result("getblockcount", json!(42));
		assert_eq!(transaction_expiry(&client, &wallet.with_network(42)).await.unwrap(), 53);
		provider.assert_request("getblockcount", json!([])).unwrap();
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn submit_checks_witnesses_and_the_returned_transaction_id() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_result("getblockcount", json!(42));
		provider.push_result("getversion", node_version_json());
		provider.push_result(
			"invokescript",
			json!({
				"script":"EQ==", "state":"HALT", "gasconsumed":"30", "exception":null, "stack":[]
			}),
		);
		provider.push_result("calculatenetworkfee", json!({"networkfee":500}));
		let account = Account::create().unwrap();
		let signer = AccountSigner::called_by_entry(&account).unwrap();
		let mut tx = TransactionBuilder::with_client(&client)
			.extend_script(vec![0x11])
			.set_signers(vec![signer.into()])
			.unwrap()
			.set_additional_network_fee(13)
			.sign()
			.await
			.unwrap();
		assert_eq!(tx.net_fee, 513);
		assert_eq!(tx.witnesses.len(), 1);
		let hash = tx.tx_id().unwrap();
		provider.push_result("sendrawtransaction", json!({"missing":"hash"}));
		let err = submit_transaction(&mut tx).await.unwrap_err().to_string();
		assert!(err.contains(&format!("tx-height --hash {hash:#x}")), "{err}");
		provider.push_result("sendrawtransaction", json!({"hash":hash}));
		assert_eq!(submit_transaction(&mut tx).await.unwrap(), hash);
		provider.push_result("sendrawtransaction", json!({"hash":H256::zero()}));
		assert!(
			matches!(submit_transaction(&mut tx).await, Err(CliError::Transaction(message)) if message.contains("Node returned"))
		);
		tx.witnesses.clear();
		provider.take_requests();
		assert!(submit_transaction(&mut tx).await.is_err());
		assert!(provider.take_requests().is_empty());
	}
}
