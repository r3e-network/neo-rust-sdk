use super::utils::{CliTest, LocalServer, assert_success};
use serde_json::{Value, json};

const OWNER: &str = "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K";
const ASSET: &str = "0102030405060708090a0b0c0d0e0f1011121314";
const NNS: &str = "6e656f2e636f6d";

fn properties() -> Value {
	json!({"name":"neo.com","expiration":"lhbLRl0B","admin":null})
}

#[test]
fn nft_metadata_preserves_nullable_properties_and_exact_id_bytes() {
	let cli = CliTest::new();
	let server = LocalServer::rpc(|method, _| {
		assert_eq!(method, "getnep11properties");
		properties()
	});
	for (input, hex) in [
		("neo.com", NNS),
		("0x6e656f2e636f6d", NNS),
		("0X00Ab", "00ab"),
		("01", "3031"),
		("猫", "e78cab"),
		("0x30784142", "30784142"),
	] {
		for command in ["info", "metadata"] {
			let output = cli.run(&[
				"--format",
				"json",
				"--network",
				&server.url,
				"nft",
				command,
				"--contract",
				&format!("0X{ASSET}"),
				"--token-id",
				input,
			]);
			assert_success(&output);
			let value: Value = serde_json::from_slice(&output.stdout).unwrap();
			if command == "info" {
				assert_eq!(value["contract"], format!("0x{ASSET}"));
				assert_eq!(value["token_id"], format!("0x{hex}"));
				assert_eq!(value["properties"], properties());
			} else {
				assert_eq!(value, properties());
			}
			let calls = server.calls();
			assert_eq!(calls.len(), 1);
			assert_eq!(calls[0]["params"], json!([ASSET, hex]));
		}
	}
}

#[test]
fn nft_list_respects_contract_in_table_and_json_and_round_trips_ids() {
	let cli = CliTest::new();
	let server = LocalServer::rpc(|method, _| match method {
		"getnep11balances" => json!({"address":OWNER,"balance":[
			{"assethash":ASSET,"name":"Name Service","symbol":"NNS","decimals":"0",
			 "tokens":[{"tokenid":NNS,"amount":"1","lastupdatedblock":14},
				{"tokenid":"30783031","amount":"9007199254740993","lastupdatedblock":23},
				{"tokenid":"00ff","amount":"5","lastupdatedblock":24}]},
			{"assethash":"ab".repeat(20),"name":"Other","symbol":"OTHER","decimals":2,
			 "tokens":[{"tokenid":"ff","amount":"2","lastupdatedblock":18}]}
		]}),
		"getnep11properties" => properties(),
		_ => panic!("unexpected RPC {method}"),
	});
	for extra in [&["--detailed"][..], &["--format", "json"]] {
		let mut args = vec!["--network", &server.url];
		if extra[0] == "--format" {
			args.extend(extra);
		}
		args.extend(["nft", "list", "--owner", OWNER, "--contract", ASSET]);
		if extra[0] == "--detailed" {
			args.extend(extra);
		}
		let output = cli.run(&args);
		assert_success(&output);
		let data: Value = serde_json::from_slice(&output.stdout).unwrap();
		assert_eq!(data["address"], OWNER);
		let groups = data["balances"].as_array().unwrap();
		assert_eq!(groups.len(), 1);
		assert_eq!(groups[0]["asset_hash"], format!("0x{ASSET}"));
		let tokens = groups[0]["tokens"].as_array().unwrap();
		assert_eq!(tokens[1]["amount"], "9007199254740993");
		assert_eq!(tokens[1]["last_updated_block"], 23);
		let query = server.calls();
		assert_eq!(query.len(), 1);
		assert_eq!(query[0]["params"], json!([OWNER]));
		for (token, id) in tokens.iter().zip([NNS, "30783031", "00ff"]) {
			let returned = token["token_id"].as_str().unwrap();
			assert_eq!(returned, format!("0x{id}"));
			let info = cli.run(&[
				"--network",
				&server.url,
				"nft",
				"info",
				"--contract",
				ASSET,
				"--token-id",
				returned,
			]);
			assert_success(&info);
			assert_eq!(server.calls()[0]["params"], json!([ASSET, id]));
		}
	}
	let output =
		cli.run(&["--network", &server.url, "nft", "list", "--owner", OWNER, "--contract", ASSET]);
	assert_success(&output);
	let table = String::from_utf8(output.stdout).unwrap();
	assert!(!table.contains("OTHER"));
	assert!(table.contains("0x30783031"));
	assert!(table.contains("0x00ff"));
}

#[test]
fn nft_list_shows_copyable_fractions_and_raw_units() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, _| {
		assert_eq!(method, "getnep11balances");
		json!({"address":OWNER,"balance":[{
			"assethash":ASSET,"symbol":"SHARE","decimals":"20",
			"tokens":[{"tokenid":"00ff","amount":"98765432109876543210","lastupdatedblock":19}]
		}]})
	});
	let args = ["--network", &node.url, "nft", "list", "--owner", OWNER];
	let table = cli.run(&args);
	assert_success(&table);
	let text = String::from_utf8(table.stdout).unwrap();
	assert!(text.contains("0.98765432109876543210"), "{text}");
	assert!(text.contains("98765432109876543210"));
	let out = cli.run(&[&["--format", "json"][..], &args].concat());
	assert_success(&out);
	let data: Value = serde_json::from_slice(&out.stdout).unwrap();
	let token = &data["balances"][0]["tokens"][0];
	assert_eq!(token["amount"], "98765432109876543210");
	assert_eq!(token["amount_display"], "0.98765432109876543210");
	assert_eq!(node.calls().len(), 2);
}

#[test]
fn nft_rejects_invalid_ids_and_hashes_before_request() {
	let cli = CliTest::new();
	let server = LocalServer::rpc(|_, _| panic!("no requests expected"));
	for (asset, id) in [(ASSET, "0x123"), (ASSET, "0Xzz"), (ASSET, "0x0x12"), ("0x01", "abc")] {
		let output = cli.run(&[
			"--format",
			"json",
			"--network",
			&server.url,
			"nft",
			"info",
			"--contract",
			asset,
			"--token-id",
			id,
		]);
		assert!(!output.status.success());
		assert!(output.stdout.is_empty());
	}
	assert!(server.calls().is_empty());
}

#[test]
fn nft_metadata_files_are_complete_and_do_not_replace_existing_files() {
	let mut cli = CliTest::new();
	cli.binary_path = cli.temp_dir.path().to_path_buf();
	let node = LocalServer::rpc(|_, _| properties());
	let run = |extra: &[&str]| {
		let mut args = vec![
			"--network",
			&node.url,
			"--format",
			"json",
			"nft",
			"metadata",
			"--contract",
			ASSET,
			"--token-id",
			"a/b",
		];
		args.extend(extra);
		cli.run(&args)
	};
	let output = run(&["--download"]);
	assert_success(&output);
	let filename = format!("nft_{ASSET}_612f62_metadata.json");
	assert_eq!(serde_json::from_slice::<Value>(&output.stdout).unwrap(), json!({"path":filename}));
	let saved = cli.binary_path.join(filename);
	assert_eq!(
		serde_json::from_slice::<Value>(&std::fs::read(&saved).unwrap()).unwrap(),
		properties()
	);
	let output = run(&["--output", "my file.json"]);
	assert_success(&output);
	let file = cli.binary_path.join("my file.json");
	assert_eq!(std::fs::read(&saved).unwrap(), std::fs::read(&file).unwrap());
	std::fs::write(&file, "keep").unwrap();
	let err = run(&["--output", "my file.json"]);
	assert!(!err.status.success());
	assert!(err.stdout.is_empty());
	assert_eq!(std::fs::read(&file).unwrap(), b"keep");
}

#[test]
fn nft_divisible_transfer_uses_exact_base_units_and_validates_before_simulation() {
	use neo3::neo_types::{ScriptHash, ScriptHashExtension};
	let cli = CliTest::new();
	let to = ScriptHash::from_low_u64_be(47).to_address();
	for (decimals, input, expected) in [
		(2, "0.05", Some("5")),
		(2, "0", Some("0")),
		(2, "1.00", Some("100")),
		(20, "0.98765432109876543210", Some("98765432109876543210")),
		(0, "1", None),
		(2, "0.001", None),
		(2, "1.01", None),
		(77, "1", None),
		(2, "NaN", None),
		(2, "1e-2", None),
	] {
		let node = LocalServer::rpc(move |method, params| {
			assert_eq!(method, "invokefunction");
			let item = match params[1].as_str().unwrap() {
				"decimals" => json!({"type":"Integer","value":decimals.to_string()}),
				"transfer" => json!({"type":"Boolean","value":true}),
				other => panic!("unexpected method {other}"),
			};
			json!({"state":"HALT","script":"EQ==","gasconsumed":"10","stack":[item]})
		});
		let output = cli.run(&[
			"--network",
			&node.url,
			"--format",
			"json",
			"nft",
			"transfer",
			"--contract",
			ASSET,
			"--token-id",
			"0x00ff",
			"--from",
			OWNER,
			"--to",
			&to,
			"--amount",
			input,
			"--data",
			"memo",
			"--dry-run",
		]);
		let calls = node.calls();
		let Some(units) = expected else {
			assert!(!output.status.success(), "{input} unexpectedly succeeded: {output:?}");
			assert!(output.stdout.is_empty());
			assert!(calls.iter().all(|c| c["params"][1] == "decimals"));
			continue;
		};
		assert_success(&output);
		assert_eq!(calls.len(), 2);
		assert_eq!(calls[0]["params"][1], "decimals");
		let params = &calls[1]["params"];
		assert_eq!(params[1], "transfer");
		let args = &params[2];
		assert_eq!(args.as_array().unwrap().len(), 5);
		for (i, address) in [OWNER, to.as_str()].iter().enumerate() {
			assert_eq!(args[i]["type"], "Hash160");
			assert_eq!(
				args[i]["value"].as_str().unwrap().trim_start_matches("0x"),
				format!("{:x}", ScriptHash::from_address(address).unwrap())
			);
		}
		assert_eq!(args[2], json!({"type":"Integer","value":units}));
		assert_eq!(args[3], json!({"type":"ByteArray","value":"AP8="}));
		assert_eq!(args[4], json!({"type":"String","value":"memo"}));
		let report: Value = serde_json::from_slice(&output.stdout).unwrap();
		assert_eq!(report["parameters"], *args);
		assert_eq!(report["amount"], units);
		let exact = neo3::sdk::DecimalAmount::try_from_raw(units, decimals).unwrap();
		assert_eq!(report["amount_display"], exact.to_fixed_string());
		assert_eq!(report["decimals"], decimals);
	}
}

#[test]
fn nft_transfer_dry_run_requires_exact_success_and_never_submits() {
	use neo3::neo_types::{ScriptHash, ScriptHashExtension};
	let cli = CliTest::new();
	let to = ScriptHash::from_low_u64_be(47).to_address();
	for (vm, stack, valid) in [
		("HALT", json!([{"type":"Boolean","value":true}]), true),
		("HALT", json!([{"type":"Boolean","value":false}]), false),
		("FAULT", json!([{"type":"Boolean","value":true}]), false),
		("HALT", json!([{"type":"Integer","value":"1"}]), false),
		("HALT", json!([]), false),
	] {
		let node = LocalServer::rpc(move |method, _| {
			assert_eq!(method, "invokefunction");
			json!({"state":vm,"script":"EQ==","gasconsumed":"10","stack":stack})
		});
		let output = cli.run(&[
			"--network",
			&node.url,
			"--format",
			"json",
			"nft",
			"transfer",
			"--contract",
			ASSET,
			"--token-id",
			"0x00ff",
			"--from",
			OWNER,
			"--to",
			&to,
			"--dry-run",
		]);
		if valid {
			assert_success(&output);
			let result: Value = serde_json::from_slice(&output.stdout).unwrap();
			assert_eq!(result["dry_run"], true);
			assert_eq!(result["sender"], OWNER);
			assert_eq!(result["gas_consumed"], "0.0000001");
			assert_eq!(result["stack"], json!([{"type":"Boolean","value":true}]));
		} else {
			assert!(!output.status.success(), "{output:?}");
			assert!(output.stdout.is_empty());
		}
		let calls = node.calls();
		assert_eq!(calls.len(), 1);
		let params = &calls[0]["params"];
		assert_eq!(params[0], ASSET);
		assert_eq!(params[1], "transfer");
		assert_eq!(params[2][0]["type"], "Hash160");
		assert_eq!(params[2][1], json!({"type":"ByteArray","value":"AP8="}));
		assert_eq!(params[2][2]["type"], "Any");
		assert_eq!(
			params[3][0]["account"].as_str().unwrap().trim_start_matches("0x"),
			format!("{:x}", ScriptHash::from_address(OWNER).unwrap())
		);
		assert_eq!(params[4], true);
	}
}

#[test]
fn nft_actions_allow_watch_only_simulation_but_reject_unavailable_signers() {
	let cli = CliTest::new();
	let file = cli.create_temp_file(
		&json!({
			"name":"Simulation","version":"1.0","scrypt":{"n":16384,"r":8,"p":8},
			"accounts":[{"address":OWNER,"isDefault":true,"lock":false}]
		})
		.to_string(),
	);
	let original = std::fs::read(&file).unwrap();
	let node = LocalServer::rpc(|method, _| {
		assert_eq!(method, "invokefunction");
		json!({"state":"HALT","gasconsumed":"1","script":"EQ==","stack":[]})
	});
	for (command, args, method) in [
		("mint", &["--to", OWNER][..], "mint"),
		("burn", &["--owner", OWNER], "burn"),
		("set-properties", &["--properties", r#"{"level":7}"#], "setProperties"),
	] {
		let mut argv = vec![
			"--network",
			&node.url,
			"nft",
			command,
			"--contract",
			ASSET,
			"--token-id",
			"neo.com",
		];
		argv.extend(args);
		assert!(!cli.run(&argv).status.success());
		argv.extend(["--wallet", file.to_str().unwrap()]);
		assert!(!cli.run(&argv).status.success());
		assert!(node.calls().is_empty());
		argv.push("--dry-run");
		let output = cli.run(&argv);
		assert_success(&output);
		let calls = node.calls();
		assert_eq!(calls.len(), 1);
		let params = &calls[0]["params"];
		assert_eq!(params[1], method);
		let token_index = usize::from(method == "mint");
		assert_eq!(params[2][token_index], json!({"type":"ByteArray","value":"bmVvLmNvbQ=="}));
	}
	assert_eq!(std::fs::read(file).unwrap(), original);
}

#[test]
fn nft_custom_methods_distinguish_false_from_a_minted_id_or_void() {
	let cli = CliTest::new();
	for (stack, success) in [
		(json!([{"type":"Boolean","value":false}]), false),
		(json!([{"type":"ByteString","value":"AA=="}]), true),
		(json!([]), true),
	] {
		let node = LocalServer::rpc(move |method, _| {
			assert_eq!(method, "invokefunction");
			json!({"state":"HALT","gasconsumed":"0","script":"EQ==","stack":stack})
		});
		let output = cli.run(&[
			"--network",
			&node.url,
			"--format",
			"json",
			"nft",
			"mint",
			"--contract",
			ASSET,
			"--token-id",
			"0x00",
			"--to",
			OWNER,
			"--account",
			OWNER,
			"--dry-run",
		]);
		assert_eq!(output.status.success(), success, "{output:?}");
		if !success {
			assert!(String::from_utf8_lossy(&output.stderr).contains("returned false"));
		} else {
			let report: Value = serde_json::from_slice(&output.stdout).unwrap();
			assert_eq!(report["gas_consumed"], "0");
		}
		assert_eq!(node.calls().len(), 1);
	}
}

#[test]
fn nft_network_mismatch_aborts_before_simulating() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, _| {
		assert_eq!(method, "getversion");
		let mut v = neo3::neo_clients::node_version_json();
		v["protocol"]["network"] = json!(4567);
		v
	});
	let cfg=cli.create_temp_file(&json!({
        "default_network":"Local","networks":[{"name":"Local","network_type":"custom","rpc_url":node.url,"chain_id":42}]
    }).to_string());
	let output = cli.run(&[
		"--config",
		cfg.to_str().unwrap(),
		"nft",
		"transfer",
		"--from",
		OWNER,
		"--to",
		OWNER,
		"--token-id",
		"neo.com",
		"--contract",
		ASSET,
		"--dry-run",
	]);
	assert!(!output.status.success());
	assert!(String::from_utf8_lossy(&output.stderr).contains("4567"), "{output:?}");
	assert_eq!(node.calls().len(), 1);
}
