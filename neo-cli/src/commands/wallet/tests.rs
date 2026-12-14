use super::*;
use tokio::{
	io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
};

async fn state_returning_balances(body: String) -> (CliState, tokio::task::JoinHandle<()>) {
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let endpoint = format!("http://{}", listener.local_addr().unwrap());
	let server = tokio::spawn(async move {
		let (mut stream, _) = listener.accept().await.unwrap();
		let mut reader = BufReader::new(&mut stream);
		let mut length = None;
		loop {
			let mut line = String::new();
			assert!(reader.read_line(&mut line).await.unwrap() > 0);
			if line == "\r\n" {
				break;
			}
			if let Some((name, value)) = line.split_once(':')
				&& name.eq_ignore_ascii_case("content-length")
			{
				length = Some(value.trim().parse::<usize>().unwrap());
			}
		}
		let mut bytes = vec![0; length.unwrap()];
		reader.read_exact(&mut bytes).await.unwrap();
		let request: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
		assert_eq!(request["method"], "getnep17balances");
		let mut reply: serde_json::Value = serde_json::from_str(&body).unwrap();
		reply["id"] = request["id"].clone();
		let body = reply.to_string();

		let response = format!(
			"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
			body.len(),
			body
		);
		stream.write_all(response.as_bytes()).await.unwrap();
	});
	let provider = HttpProvider::new(endpoint.as_str()).unwrap();
	let state = CliState { rpc_client: Some(RpcClient::new(provider)), ..CliState::default() };
	(state, server)
}

#[test]
fn missing_balance_metadata_uses_native_scale_or_labels_raw_units() {
	let mut balance = RawNep17Balance {
		asset_hash: neo3::sdk::Token::GAS.contract_hash(),
		symbol: None,
		decimals: None,
		amount: "100000001".into(),
		last_updated_block: 1,
	};
	assert_eq!(balance.metadata(), ("GAS", Some("8")));
	assert_eq!(balance.formatted_amount(balance.metadata().1).unwrap(), "1.00000001");
	balance.asset_hash = neo3::sdk::Token::NEO.contract_hash();
	assert_eq!(balance.metadata(), ("NEO", Some("0")));
	balance.asset_hash = primitive_types::H160::repeat_byte(0x11);
	assert_eq!(balance.metadata(), ("<unknown>", None));
	assert_eq!(balance.formatted_amount(balance.metadata().1).unwrap(), "100000001 base units");
}

#[test]
fn wallet_balance_native_metadata_comes_from_the_asset_hash() {
	let mut row = RawNep17Balance {
		asset_hash: neo3::sdk::Token::GAS.contract_hash(),
		symbol: Some("NEO".into()),
		decimals: Some("0".into()),
		amount: "100000000".into(),
		last_updated_block: 1,
	};
	assert_eq!(row.metadata(), ("GAS", Some("8")));
	row.asset_hash = neo3::sdk::Token::NEO.contract_hash();
	row.symbol = Some("GAS".into());
	row.decimals = Some("8".into());
	assert_eq!(row.metadata(), ("NEO", Some("0")));
	row.asset_hash = primitive_types::H160::repeat_byte(4);
	assert_ne!(row.metadata().0, "GAS");
}

#[tokio::test]
async fn wallet_balance_rejects_wrong_address_missing_rows_and_duplicate_assets() {
	use serde_json::json;
	let user = "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K";
	let row = json!({"assethash":neo3::sdk::Token::GAS.contract_hash(),"amount":"1000","lastupdatedblock":42});
	for reply in [
		json!({"address":"NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP","balance":[]}),
		json!({"address":user}),
		json!({"address":user,"balance":[row,row]}),
	] {
		let (state, server) =
			state_returning_balances(json!({"jsonrpc":"2.0","result":reply}).to_string()).await;
		let result = handle_balance(Some(user.into()), None, true, &state).await;
		server.await.unwrap();
		assert!(matches!(result, Err(CliError::Rpc(_))), "{reply}");
	}
}

#[test]
fn wallet_balance_accepts_numeric_precision() {
	let row: RawNep17Balance = serde_json::from_value(serde_json::json!({
		"assethash":primitive_types::H160::repeat_byte(4), "symbol":"TKN", "decimals":3, "amount":"9007199254740993","lastupdatedblock":42
	})).unwrap();
	assert_eq!(row.formatted_amount(row.metadata().1).unwrap(), "9007199254740.993");
}

#[tokio::test]
async fn balance_filter_ignores_malformed_unrelated_token() {
	let body = r#"{"jsonrpc":"2.0","result":{"address":"NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K","balance":[{"assethash":"0x1111111111111111111111111111111111111111","symbol":"BAD","decimals":"not-a-number","amount":"also-invalid","lastupdatedblock":1},{"assethash":"0xd2a4cff31913016155e38e474a2c06d08be276cf","symbol":"GAS","decimals":"8","amount":"100000000","lastupdatedblock":2}]}}"#;
	let (state, server) = state_returning_balances(body.to_string()).await;
	let result = handle_balance(
		Some("NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K".to_string()),
		Some("GAS".to_string()),
		false,
		&state,
	)
	.await;
	server.await.unwrap();

	assert!(
		result.is_ok(),
		"filtered balance should ignore malformed unrelated tokens: {result:?}"
	);
}

#[tokio::test]
async fn selected_malformed_balance_is_an_rpc_error() {
	let body = r#"{"jsonrpc":"2.0","result":{"address":"NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K","balance":[{"assethash":"0x1111111111111111111111111111111111111111","symbol":"BAD","decimals":"not-a-number","amount":"also-invalid","lastupdatedblock":1}]}}"#;
	let (state, server) = state_returning_balances(body.to_string()).await;

	let result = handle_balance(
		Some("NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K".to_string()),
		Some("BAD".to_string()),
		false,
		&state,
	)
	.await;
	server.await.unwrap();

	assert!(matches!(result, Err(CliError::Rpc(_))));
}
