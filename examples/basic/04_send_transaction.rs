//! Build and sign a TestNet NEO transfer locally, without broadcasting it.
//! Run with a TestNet RPC endpoint supporting getnep17balances. The fresh
//! sender normally has no funds. A fee quote does not imply a successful transfer.

mod balances;
mod network;

use neo3::sdk::Network;

use neo3::{
	neo_builder::{AccountSigner, CallFlags, ScriptBuilder, Transaction, TransactionBuilder},
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_protocol::{Account, AccountTrait},
	prelude::*,
};
use std::{error::Error, time::Duration};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
	let neo = network::connect(Network::TestNet).await?;
	let client = neo.client();
	let sender = Account::create()?;
	let recipient = Account::create()?;
	println!(
		"TestNet preview of 1 NEO from {} to {}",
		sender.get_address(),
		recipient.get_address()
	);

	match balances::native_balances(client, sender.get_script_hash()).await {
		Ok((neo, gas)) => {
			println!("Sender holds {} NEO and {} GAS", neo.to_fixed_string(), gas.to_fixed_string())
		},
		Err(error) => eprintln!("Sender balances unavailable: {error}"),
	}

	let tx = tokio::time::timeout(
		Duration::from_secs(20),
		preview_transfer(client, &sender, recipient.get_script_hash()),
	)
	.await??;
	let system = DecimalAmount::try_from_raw(tx.sys_fee.to_string(), 8)?;
	let network = DecimalAmount::try_from_raw(tx.net_fee.to_string(), 8)?;
	println!("Estimated system fee: {} GAS", system.to_fixed_string());
	println!("Estimated network fee: {} GAS", network.to_fixed_string());
	println!("Valid until block {}", tx.valid_until_block);
	println!("Signed locally. No transaction was broadcast.");
	Ok(())
}

async fn preview_transfer<'a, P: JsonRpcProvider + 'static>(
	client: &'a RpcClient<P>,
	sender: &Account,
	recipient: ScriptHash,
) -> Result<Transaction<'a, P>, Box<dyn Error>> {
	let mut script = ScriptBuilder::new();
	script.contract_call(
		&Token::NEO.contract_hash(),
		"transfer",
		&[
			ContractParameter::h160(&sender.get_script_hash()),
			ContractParameter::h160(&recipient),
			ContractParameter::integer(1.into()),
			ContractParameter::any(),
		],
		Some(CallFlags::ALL),
	)?;

	// The builder simulates the script and prices a transaction with a witness.
	let signer = AccountSigner::called_by_entry(sender)?;
	Ok(TransactionBuilder::with_client(client)
		.extend_script(script.to_bytes())
		.set_signers(vec![signer.into()])?
		.sign()
		.await?)
}

#[cfg(test)]
mod tests {
	use super::*;
	use neo3::neo_clients::{MockProvider, node_version_json};
	use serde_json::json;

	#[tokio::test]
	async fn preview_prices_and_signs_without_broadcasting() {
		let provider = MockProvider::new();
		provider.push_result("getblockcount", json!(42));
		provider.push_result("getversion", node_version_json());
		provider.push_result(
			"invokescript",
			json!({
				"script":"AQID", "state":"HALT", "gasconsumed":"30",
				"exception":null, "stack":[{"type":"Boolean","value":false}]
			}),
		);
		provider.push_result("calculatenetworkfee", json!({"networkfee":1230610}));
		let client = RpcClient::new(provider.clone());
		let sender = Account::create().unwrap();
		let recipient = Account::create().unwrap();
		let tx = preview_transfer(&client, &sender, recipient.get_script_hash()).await.unwrap();
		assert_eq!(tx.witnesses.len(), 1);
		assert_eq!((tx.sys_fee, tx.net_fee), (30, 1230610));
		assert!(!tx.script.is_empty());
		let requests = provider.take_requests();
		assert!(!requests.iter().any(|(method, _)| method == "sendrawtransaction"));
		let (_, args) =
			requests.iter().find(|(method, _)| method == "calculatenetworkfee").unwrap();
		assert!(!args[0].as_str().unwrap().is_empty());
	}

	#[tokio::test]
	async fn preview_rejects_a_node_on_another_network() {
		let provider = MockProvider::new();
		let mut version = node_version_json();
		version["protocol"]["network"] = json!(Network::MainNet.magic().unwrap());
		provider.push_result("getversion", version);
		provider.push_result("getblockcount", json!(42));
		let client = RpcClient::new(provider.clone())
			.with_expected_network_magic(Network::TestNet.magic().unwrap());
		let sender = Account::create().unwrap();
		let result =
			preview_transfer(&client, &sender, Account::create().unwrap().get_script_hash()).await;
		assert!(result.is_err());
		let calls = provider.take_requests();
		assert!(calls.iter().any(|(method, _)| method == "getversion"));
		assert!(
			calls
				.iter()
				.all(|(method, _)| matches!(method.as_str(), "getversion" | "getblockcount"))
		);
	}

	#[test]
	fn test_address_validation() {
		// Test valid address format
		let key_pair = KeyPair::generate().unwrap();
		let script_hash = key_pair.get_script_hash();
		let address = script_hash.to_address();
		let address_str = address.to_string();

		// Should be able to parse back the address
		assert!(ScriptHash::from_address(&address_str).is_ok());

		// Invalid addresses should fail
		assert!(ScriptHash::from_address("InvalidAddress").is_err());
	}
}
