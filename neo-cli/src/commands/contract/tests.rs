use crate::commands::format_gas_consumed;

#[tokio::test]
async fn contract_call_prices_the_signed_script_once_and_stops_on_fault() {
	use super::*;
	use neo3::neo_clients::{MockProvider, node_version_json};
	use serde_json::json;
	let mut wallet = Wallet::try_new().unwrap();
	let alternate = wallet.create_account().unwrap().get_address();
	for (state, address) in [("HALT", None), ("HALT", Some(alternate.as_str())), ("FAULT", None)] {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_result("getversion", node_version_json());
		provider.push_result("getblockcount", json!(10));
		provider.push_result(
			"invokescript",
			json!({"state":state,"gasconsumed":"0.00000012","stack":[]}),
		);
		provider.push_result("calculatenetworkfee", json!({"networkfee":23}));
		let result =
			sign_contract_call(&client, &wallet, address, vec![0x40], || Ok(String::new())).await;
		let methods = provider.take_requests().into_iter().map(|r| r.0).collect::<Vec<_>>();
		if state == "FAULT" {
			assert!(result.is_err());
			assert_eq!(methods, ["getversion", "getblockcount", "invokescript"]);
		} else {
			let tx = result.unwrap();
			let payer = address
				.map(str::to_owned)
				.unwrap_or_else(|| wallet.default_account().unwrap().get_address());
			assert_eq!(
				tx.signers[0].as_account_signer().unwrap().get_script_hash(),
				H160::from_address(&payer).unwrap()
			);
			assert_eq!((tx.sys_fee, tx.net_fee, tx.valid_until_block), (12, 23, 109));
			assert_eq!(tx.witnesses.len(), 1);
			assert_eq!(
				methods,
				["getversion", "getblockcount", "invokescript", "calculatenetworkfee"]
			);
		}
	}
}

#[test]
fn call_parameters_preserve_large_integer_input() {
	let raw = "18446744073709551617";
	let value = super::parse_contract_arguments(&format!("[{raw}]")).unwrap().remove(0);
	assert_eq!(value, super::ContractParameter::integer(raw.parse().unwrap()));
}

#[test]
fn gas_display_agrees_with_the_transaction_builder() {
	for malformed in ["", "-1", "not.gas", "0.000000001", "9223372036854775808"] {
		assert!(format_gas_consumed(malformed).is_err());
	}
	assert_eq!(format_gas_consumed("9007199254740993").unwrap(), "90071992.54740993");
	assert_eq!(format_gas_consumed("9999995").unwrap(), "0.09999995");
	assert_eq!(format_gas_consumed("100000000").unwrap(), "1");
	assert_eq!(format_gas_consumed("150000000").unwrap(), "1.5");
	assert_eq!(format_gas_consumed("0").unwrap(), "0");
	assert_eq!(format_gas_consumed("0.25").unwrap(), "0.25");
}
