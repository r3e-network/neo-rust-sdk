use super::utils::{CliTest, LocalServer, assert_output_contains, assert_success};
use serde_json::json;

const OWNER: &str = "NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP";
const CUSTOM: &str = "0x1111111111111111111111111111111111111111";

fn token_node(fault: Option<&'static str>) -> LocalServer {
	LocalServer::rpc(move |method, args| {
		assert_eq!(method, "invokefunction");
		let name = args[1].as_str().unwrap();
		let item = match name {
			"name" => json!({"type":"ByteString","value":"U2FtcGxl"}),
			"symbol" => json!({"type":"ByteString","value":"QUJD"}),
			"decimals" => json!({"type":"Integer","value":"8"}),
			"balanceOf" | "totalSupply" => {
				json!({"type":"Integer","value":"100000000000000000001"})
			},
			_ => panic!("unexpected call {name}"),
		};
		if Some(name) == fault {
			json!({"state":"FAULT","exception":"mock failure","gasconsumed":"1","script":"EQ==","stack":[item]})
		} else {
			json!({"state":"HALT","gasconsumed":"1","script":"EQ==","stack":[item]})
		}
	})
}

#[test]
fn metadata_reads_each_method_once_and_keeps_full_vm_precision() {
	let cli = CliTest::new();
	let node = token_node(None);
	let output = cli.run(&["--network", &node.url, "de-fi", "token", CUSTOM]);
	assert_success(&output);
	for expected in [
		"Token Name: Sample",
		"Token Symbol: ABC",
		"Token Decimals: 8",
		"Total Supply: 1000000000000.00000001",
	] {
		assert_output_contains(&output, expected);
	}
	let calls = node.calls();
	assert!(calls.iter().all(|call| call["params"][0] == CUSTOM[2..]));
	let mut methods: Vec<_> = calls.iter().map(|c| c["params"][1].as_str().unwrap()).collect();
	methods.sort_unstable();
	assert_eq!(methods, ["decimals", "name", "symbol", "totalSupply"]);
}

#[test]
fn native_token_reads_do_not_query_decimals_or_require_a_wallet() {
	let cli = CliTest::new();
	let node = token_node(Some("name"));
	for (symbol, hash, amount) in [
		("GAS", "d2a4cff31913016155e38e474a2c06d08be276cf", "1000000000000.00000001"),
		("NEO", "ef4073a0f2b305a38ec4050e4d3d28bc40ea63f5", "100000000000000000001"),
	] {
		let output = cli.run(&["--network", &node.url, "de-fi", "balance", symbol, OWNER]);
		assert_success(&output);
		assert_output_contains(&output, &format!("Balance: {amount} ABC"));
		let calls = node.calls();
		assert_eq!(calls.len(), 2);
		assert!(calls.iter().all(|call| call["params"][0] == hash));
		let balance = calls.iter().find(|call| call["params"][1] == "balanceOf").unwrap();
		assert_eq!(balance["params"][2][0]["type"], "Hash160");
	}
	let output = cli.run(&["--network", &node.url, "de-fi", "token", "GAS"]);
	assert_success(&output);
	assert_output_contains(&output, "Token Symbol: ABC");
	assert!(!String::from_utf8_lossy(&output.stdout).contains("Token Name:"));
}

#[test]
fn failed_required_invocations_never_print_a_successful_amount() {
	let cli = CliTest::new();
	for method in ["symbol", "decimals", "totalSupply", "balanceOf"] {
		let node = token_node(Some(method));
		let output = if method == "balanceOf" {
			cli.run(&["--network", &node.url, "de-fi", "balance", CUSTOM, OWNER])
		} else {
			cli.run(&["--network", &node.url, "de-fi", "token", CUSTOM])
		};
		let err = String::from_utf8_lossy(&output.stderr);
		assert!(!output.status.success(), "{output:?}");
		assert!(err.contains("mock failure") && err.contains(method), "{err}");
		let stdout = String::from_utf8_lossy(&output.stdout);
		assert!(!stdout.contains("Balance:") && !stdout.contains("Total Supply:"), "{stdout}");
	}
}

#[test]
fn invalid_inputs_and_missing_wallet_fail_before_rpc() {
	let cli = CliTest::new();
	let node = token_node(None);
	for (args, expected) in [
		(vec!["token", "INVALID"], "Could not resolve token"),
		(vec!["balance", "NEO", "invalid"], "address"),
		(vec!["transfer", "GAS", OWNER, "1", "memo"], "--wallet"),
		(
			vec!["--wallet", "does-not-exist.json", "transfer", "GAS", OWNER, "1"],
			"Wallet file not found",
		),
	] {
		let mut command = vec!["--network", node.url.as_str(), "de-fi"];
		command.extend(args);
		let output = cli.run(&command);
		assert!(!output.status.success());
		let err = String::from_utf8_lossy(&output.stderr);
		assert!(err.contains(expected), "{err}");
	}
	assert!(node.calls().is_empty());
}

#[test]
fn dry_run_uses_watch_only_sender_and_never_broadcasts() {
	use neo3::neo_types::{ScriptHash, ScriptHashExtension};
	let cli = CliTest::new();
	let other = ScriptHash::repeat_byte(42).to_address();
	let file = cli.create_temp_file(
		&json!({
			"name":"Simulation","version":"1.0","scrypt":{"n":16384,"r":8,"p":8},
			"accounts":[
				{"address":OWNER,"isDefault":true,"lock":false},
				{"address":other,"isDefault":false,"lock":true}
			]
		})
		.to_string(),
	);
	let original = std::fs::read(&file).unwrap();
	let path = file.to_str().unwrap();
	for (command, sender, data) in [
		(
			vec![
				"de-fi",
				"--wallet",
				path,
				"transfer",
				"GAS",
				&other,
				"1000000000000.00000001",
				"test memo",
				"--dry-run",
			],
			OWNER,
			Some("test memo"),
		),
		(
			vec![
				"wallet",
				"--file",
				path,
				"send",
				"--asset",
				"GAS",
				"--amount",
				"0.00000001",
				"--to",
				OWNER,
				"--from",
				&other,
				"--dry-run",
			],
			other.as_str(),
			None,
		),
	] {
		for fault in [false, true] {
			let node = LocalServer::rpc(move |method, args| {
				assert_eq!(method, "invokefunction");
				match args[1].as_str().unwrap() {
					"symbol" => {
						json!({"state":"HALT","gasconsumed":"0","script":"EQ==","stack":[{"type":"ByteString","value":"R0FT"}]})
					},
					"transfer" if fault => {
						json!({"state":"FAULT","gasconsumed":"1","script":"EQ==","exception":"fixture transfer rejected","stack":[{"type":"Boolean","value":true}]})
					},
					"transfer" => {
						json!({"state":"HALT","gasconsumed":"1","script":"EQ==","stack":[{"type":"Boolean","value":true}]})
					},
					_ => panic!("unexpected RPC {args}"),
				}
			});
			let mut args = vec!["--network", node.url.as_str()];
			args.extend_from_slice(&command);
			let output = cli.run(&args);
			if fault {
				assert!(!output.status.success());
				assert!(
					String::from_utf8_lossy(&output.stderr).contains("fixture transfer rejected"),
					"{output:?}"
				);
			} else {
				assert_success(&output);
				assert_output_contains(&output, "No transaction signed or broadcast");
			}
			assert_output_contains(&output, &format!("Sender: {sender}"));
			let calls = node.calls();
			assert_eq!(calls.len(), 2);
			let params = &calls[1]["params"];
			assert_eq!(params[1], "transfer");
			let units = if data.is_some() { "100000000000000000001" } else { "1" };
			assert_eq!(params[2][2], json!({"type":"Integer","value":units}));
			assert_eq!(params[2][3]["type"], if data.is_some() { "String" } else { "Any" });
			assert_eq!(params[2][3]["value"].as_str(), data);
			let expected = format!("{:x}", ScriptHash::from_address(sender).unwrap());
			for hash in [&params[2][0]["value"], &params[3][0]["account"]] {
				assert_eq!(hash.as_str().unwrap().trim_start_matches("0x"), expected);
			}
			assert_eq!(params[4], true);
			assert_eq!(std::fs::read(&file).unwrap(), original);
		}
	}
}

#[test]
fn malformed_balance_and_unexpected_stack_items_are_errors() {
	let cli = CliTest::new();
	for stack in [
		json!([]),
		json!([{"type":"Boolean","value":true}]),
		json!([{"type":"Integer","value":"-1"}]),
		json!([{"type":"Integer","value":"3"},{"type":"Integer","value":"4"}]),
	] {
		let node = LocalServer::rpc(move |_, args| {
			let stack = if args[1] == "symbol" {
				json!([{"type":"ByteString","value":"QUJD"}])
			} else {
				stack.clone()
			};
			json!({"state":"HALT","gasconsumed":"0","script":"EQ==","stack":stack})
		});
		let output = cli.run(&["--network", &node.url, "de-fi", "balance", "GAS", OWNER]);
		assert!(!output.status.success());
		assert!(String::from_utf8_lossy(&output.stderr).contains("balanceOf"));
	}
}
