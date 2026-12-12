use super::{test_rpc::Request, unified::EcosystemClient};
use crate::{
	neo_clients::HttpProvider,
	neo_error::unified::NeoError,
	neo_x::{NeoXProvider, NeoXWallet},
};
use alloy::primitives::{Address, B256, keccak256};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::net::TcpListener;

const RECIPIENT: Address = Address::repeat_byte(0x22);

#[derive(Clone, Copy, Debug)]
enum Outcome {
	Success,
	Reverted,
	WrongReceipt,
	WrongSender,
	WrongRecipient,
	Unmined,
	LegacyRoot,
	WrongBroadcast,
	Pending,
	NoPrice,
	FeeCap,
}

async fn mock_evm(listener: TcpListener, sender: Address, outcome: Outcome) {
	let mut hash = None;
	loop {
		let request = Request::read(&listener).await;
		let result = match request.body["method"].as_str().unwrap() {
			"eth_chainId" => json!("0xba93"),
			"eth_gasPrice" if matches!(outcome, Outcome::NoPrice) => Value::Null,
			"eth_gasPrice" => json!("0x3b9aca00"),
			"eth_getTransactionCount" => json!("0x1"),
			"eth_estimateGas" => json!("0x5208"),
			"eth_feeHistory" => json!({
				"oldestBlock":"0x1","baseFeePerGas":["0x1","0x1"],
				"gasUsedRatio":[0.3],"reward":[["0x1"]]
			}),
			"eth_blockNumber" => json!("0x9"),
			"eth_sendRawTransaction" => {
				assert!(hash.is_none(), "unexpected repeat broadcast");
				let raw = request.body["params"][0].as_str().unwrap().strip_prefix("0x").unwrap();
				let bytes = hex::decode(raw).unwrap();
				if matches!(outcome, Outcome::FeeCap) {
					use alloy::{
						consensus::{Transaction, TxEnvelope},
						eips::eip2718::Decodable2718,
					};
					let tx = TxEnvelope::decode_2718(&mut bytes.as_slice()).unwrap();
					assert_eq!(tx.max_fee_per_gas(), 123_456_789);
					assert_eq!(tx.gas_limit(), 21_000);
				}
				let local = keccak256(bytes);
				hash = Some(if matches!(outcome, Outcome::WrongBroadcast) {
					B256::ZERO
				} else {
					local
				});
				json!(hash)
			},
			"eth_getTransactionReceipt" if matches!(outcome, Outcome::Pending) => {
				std::future::pending::<()>().await;
				unreachable!()
			},
			"eth_getTransactionReceipt" => {
				assert_eq!(request.body["params"][0], json!(hash.unwrap()));
				let id = if matches!(outcome, Outcome::WrongReceipt) {
					B256::repeat_byte(1)
				} else {
					hash.unwrap()
				};
				let mut receipt = json!({
					"transactionHash":id,"transactionIndex":"0x0","blockHash":B256::repeat_byte(2),
					"blockNumber":"0x9","from":sender,"to":RECIPIENT,
					"status":if matches!(outcome,Outcome::Reverted) {"0x0"} else {"0x1"},
					"cumulativeGasUsed":"0x5208","gasUsed":"0x5208","effectiveGasPrice":"0x1",
					"logs":[],"logsBloom":format!("0x{}", "00".repeat(256))
				});
				match outcome {
					Outcome::WrongSender => receipt["from"] = json!(Address::ZERO),
					Outcome::WrongRecipient => receipt["to"] = json!(Address::ZERO),
					Outcome::Unmined => receipt["blockNumber"] = Value::Null,
					Outcome::LegacyRoot => {
						receipt.as_object_mut().unwrap().remove("status");
						receipt["root"] = json!(B256::repeat_byte(3));
					},
					_ => {},
				}
				receipt
			},
			method => panic!("Unexpected Neo X method {method}"),
		};
		request.respond(result).await;
	}
}

async fn transfer(outcome: Outcome) -> Result<primitive_types::H256, NeoError> {
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let provider = NeoXProvider::new(&format!("http://{}", listener.local_addr().unwrap()), None);
	let wallet = NeoXWallet::create_random();
	let sender = wallet.address();
	let client = EcosystemClient::new_neox(wallet, provider);
	let to = format!("{RECIPIENT:#x}");
	tokio::select! {
		_ = mock_evm(listener,sender,outcome) => panic!("mock stopped"),
		result = client.transfer(&to,"1.5") => result,
		_ = tokio::time::sleep(Duration::from_secs(8))=>panic!("transfer hung"),
	}
}

#[tokio::test]
async fn neox_accepts_matching_successful_transfer() {
	assert!(!transfer(Outcome::Success).await.unwrap().is_zero());
}

#[tokio::test]
async fn neox_reports_reverted_transfer() {
	let err = transfer(Outcome::Reverted).await.unwrap_err();
	assert!(
		matches!(&err,NeoError::Transaction{tx_hash:Some(_),message,..} if message.contains("execution failed")),
		"{err:?}"
	);
}

#[tokio::test]
async fn neox_checks_broadcast_and_receipt_hashes() {
	for outcome in [Outcome::WrongReceipt, Outcome::WrongBroadcast] {
		let err = transfer(outcome).await.unwrap_err();
		assert!(
			matches!(&err,NeoError::Transaction{tx_hash:Some(_),message,..} if message.contains("hash")),
			"{err:?}"
		);
	}
}

#[tokio::test]
async fn neox_requires_matching_parties_inclusion_and_explicit_status() {
	for outcome in
		[Outcome::WrongSender, Outcome::WrongRecipient, Outcome::Unmined, Outcome::LegacyRoot]
	{
		let err = transfer(outcome).await.unwrap_err();
		assert!(
			matches!(&err, NeoError::Transaction { tx_hash: Some(_), .. }),
			"{outcome:?}: {err:?}"
		);
	}
}

#[tokio::test]
async fn neox_fill_keeps_explicit_fee_cap_and_raw_api_retains_reverted_receipts() {
	for outcome in [Outcome::FeeCap, Outcome::Reverted] {
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let provider = NeoXProvider::<HttpProvider>::new(
			&format!("http://{}", listener.local_addr().unwrap()),
			None,
		);
		let client = crate::neo_x::NeoXClient::new(NeoXWallet::create_random(), provider);
		let mut request = crate::neo_x::NeoXTransaction::new(
			Some(RECIPIENT.into_array().into()),
			Vec::new(),
			1,
			21000,
			123_456_789,
		)
		.into_alloy_request();
		request.gas = None;
		tokio::select! {
			_ = mock_evm(listener,client.wallet.address(),outcome) => panic!("mock stopped"),
			result = client.send_transaction_request(request) => {
				assert_eq!(result.unwrap().status(),matches!(outcome,Outcome::FeeCap));
			},
			_ = tokio::time::sleep(Duration::from_secs(8))=>panic!("fee estimate hung"),
		}
	}
}

#[tokio::test]
async fn neox_refuses_mismatched_chain_before_broadcast() {
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let provider = NeoXProvider::<HttpProvider>::new(
		&format!("http://{}", listener.local_addr().unwrap()),
		None,
	);
	let client = crate::neo_x::NeoXClient::new(NeoXWallet::create_random(), provider);
	let request =
		alloy::rpc::types::eth::TransactionRequest { chain_id: Some(1), ..Default::default() };
	tokio::select! {
		_ = mock_evm(listener,client.wallet.address(),Outcome::Success) => panic!("mock stopped"),
		result = client.send_transaction_request_checked(request,Duration::from_secs(1)) => {
			assert!(matches!(result,Err(NeoError::Validation{field,..}) if field=="chain_id"));
		},
		_ = tokio::time::sleep(Duration::from_secs(8))=>panic!("chain check hung"),
	}
}

#[tokio::test]
async fn neox_provider_roundtrip_restores_transport() {
	let provider = NeoXProvider::<HttpProvider>::new("http://127.0.0.1:8545", None);
	let json = serde_json::to_value(provider).unwrap();
	let restored: NeoXProvider<'_, HttpProvider> = serde_json::from_value(json).unwrap();
	assert!(restored.evm_provider().is_some());
	for url in ["file:///tmp/node", "invalid://url", ""] {
		assert!(
			serde_json::from_value::<NeoXProvider<'_, HttpProvider>>(json!({"rpc_url":url}))
				.is_err()
		);
	}
}

#[tokio::test]
async fn neox_gas_price_rejects_overflow() {
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let provider = NeoXProvider::<HttpProvider>::new(
		&format!("http://{}", listener.local_addr().unwrap()),
		None,
	);
	let (_, price) = tokio::join!(
		async {
			let request = Request::read(&listener).await;
			assert_eq!(request.body["method"], "eth_gasPrice");
			request.respond(Value::from("0x10000000000000000")).await;
		},
		provider.get_gas_price()
	);
	assert!(price.is_err(), "{price:?}");
	let (_, exact) = tokio::join!(
		async {
			Request::read(&listener).await.respond(json!("0x10000000000000000")).await;
		},
		provider.get_gas_price_exact()
	);
	assert_eq!(exact.unwrap(), u128::from(u64::MAX) + 1);
}

#[tokio::test]
async fn neox_failed_gas_quote_stops_before_signing() {
	assert!(matches!(transfer(Outcome::NoPrice).await, Err(NeoError::Network { .. })));
}

#[tokio::test]
async fn neox_timeout_preserves_the_submitted_hash() {
	use crate::neo_x::{NeoXClient, NeoXTransaction};
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let provider = NeoXProvider::<HttpProvider>::new(
		&format!("http://{}", listener.local_addr().unwrap()),
		None,
	);
	let client = NeoXClient::new(NeoXWallet::create_random(), provider);
	let mut request = NeoXTransaction::build_legacy_request(
		Some(RECIPIENT.into_array().into()),
		vec![],
		alloy::primitives::U256::from(1u8),
		21000,
		100,
	);
	assert!(matches!(
		client.send_transaction_request_checked(request.clone(), Duration::ZERO).await,
		Err(NeoError::Validation { .. })
	));
	request.from = Some(Address::ZERO);
	assert!(matches!(
		client
			.send_transaction_request_checked(request.clone(), Duration::from_secs(1))
			.await,
		Err(NeoError::Validation { .. })
	));
	request.from = None;
	tokio::select! {
		_ = mock_evm(listener,client.wallet.address(),Outcome::Pending) => panic!("mock stopped"),
		result = client.send_transaction_request_checked(request,Duration::from_millis(100)) => {
			let err=result.unwrap_err();
			assert!(matches!(&err,NeoError::Transaction{tx_hash:Some(hash), message,..} if hash.len()==66 && message.contains("timed out")),"{err:?}");
			assert!(!err.is_retryable());
		},
		_ = tokio::time::sleep(Duration::from_secs(8))=>panic!("transfer hung"),
	}
}

#[tokio::test]
async fn neox_decodes_native_bridge_state() {
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let provider = NeoXProvider::<HttpProvider>::new(
		&format!("http://{}", listener.local_addr().unwrap()),
		None,
	);
	let bridge =
		crate::neo_x::NeoXBridgeContractEVM::new(RECIPIENT, provider.evm_provider().unwrap());
	for paused in [false, true] {
		let (_, config) = tokio::join!(
			async {
				let request = Request::read(&listener).await;
				assert_eq!(request.body["method"], "eth_call");
				let words = [paused as u64, 1, 0, 2, 0, 500, 200, 800, 100, 10];
				let encoded: String = words.iter().map(|word| format!("{word:064x}")).collect();
				request.respond(json!(format!("0x{encoded}"))).await;
			},
			bridge.native_config()
		);
		if paused {
			assert!(config.is_err());
		} else {
			let config = config.unwrap();
			assert_eq!(config.fee, alloy::primitives::U256::from(500));
			assert_eq!(config.decimalScalingFactor, alloy::primitives::U256::from(10));
		}
	}
}
