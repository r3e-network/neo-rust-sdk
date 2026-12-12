use super::utils::{CliTest, LocalServer, assert_output_contains, assert_success};
use serde_json::{Value, json};

const HASH: &str = "0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5";
fn state() -> Value {
	json!({"hash":HASH,"id":-5,"updatecounter":2,"nef":{"script":"EQ=="},"manifest":{
		"name":"NeoToken","supportedstandards":["NEP-17"],"abi":{"methods":[{"name":"symbol","parameters":[],"returntype":"String","offset":0,"safe":true}],"events":[]}
	}})
}

#[test]
fn contract_get_native_and_list_report_rpc_metadata() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, _| match method {
		"getcontractstate" => state(),
		"getnativecontracts" => json!([state()]),
		_ => panic!("unexpected {method}"),
	});
	for (args, expected) in [
		(vec!["get", "--script-hash", HASH], "symbol"),
		(vec!["native", "--name", "NeoToken"], "NEP-17"),
		(vec!["list-native-contracts"], "NEP-17"),
	] {
		let mut command = vec!["--network", node.url.as_str(), "contract"];
		command.extend(args);
		let output = cli.run(&command);
		assert_success(&output);
		assert_output_contains(&output, "NeoToken");
		assert_output_contains(&output, expected);
		assert_output_contains(&output, &HASH[2..]);
	}
	let calls = node.calls();
	assert_eq!(calls.len(), 3);
	assert_eq!(calls[0]["params"], json!([&HASH[2..]]));
	assert_eq!(calls[1]["params"], json!(["NeoToken"]));
	assert_eq!(calls[2]["params"], json!([]));
}

#[test]
fn json_contract_queries_check_id_name_and_list_identity() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, _| match method {
		"getcontractstate" => state(),
		"getnativecontracts" => json!([state()]),
		_ => panic!("unexpected {method}"),
	});
	let query = |args: &[&str]| {
		let mut command = vec!["--network", node.url.as_str(), "--format", "json", "contract"];
		command.extend_from_slice(args);
		cli.run(&command)
	};
	for args in [
		vec!["get", "--id", "-5"],
		vec!["get", "--script-hash", HASH],
		vec!["native", "--name", "neoTOKEN"],
		vec!["list-native-contracts"],
	] {
		let output = query(&args);
		assert_success(&output);
		let json: Value = serde_json::from_slice(&output.stdout).unwrap();
		let item = if args.len() == 1 { &json[0] } else { &json };
		assert_eq!(item["hash"], HASH);
		assert_eq!(item["id"], -5);
		assert_eq!(item["manifest"]["name"], "NeoToken");
	}
	let calls = node.calls();
	assert_eq!(calls.len(), 4);
	assert_eq!(calls[0]["params"], json!([-5]));
	for invalid in [
		vec!["get"],
		vec!["get", "--id", "-2147483649"],
		vec!["get", "--id", "2147483648"],
		vec!["get", "--script-hash", HASH, "--id", "-5"],
	] {
		assert_eq!(query(&invalid).status.code(), Some(2));
	}
	assert!(node.calls().is_empty());
	for mismatch in [["get", "--id", "5"], ["native", "--name", "GasToken"]] {
		let out = query(&mismatch);
		assert_eq!(out.status.code(), Some(1));
		assert!(out.stdout.is_empty());
		assert!(String::from_utf8_lossy(&out.stderr).contains("contract"));
	}
}

#[test]
fn neo_account_and_candidate_queries_preserve_typed_results_and_exact_rewards() {
	let cli = CliTest::new();
	let key = "036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296";
	let reward = "1844674407370955161700000000000";
	let node = LocalServer::rpc(move |method, args| {
		use base64::{Engine, engine::general_purpose::STANDARD};
		assert_eq!(method, "invokefunction");
		assert_eq!(args[0], &HASH[2..]);
		let pk = json!({"type":"ByteString","value":STANDARD.encode(hex::decode(key).unwrap())});
		let amount = json!({"type":"Integer","value":"1234"});
		match args[1].as_str().unwrap() {
			"getAccountState" => {
				assert_eq!(args[2], json!([{"type":"Hash160","value":HASH}]));
				json!({"state":"HALT","stack":[{"type":"Struct","value":[amount,{"type":"Integer","value":42},pk,{"type":"Integer","value":reward}]}]})
			},
			"getAllCandidates" => {
				json!({"state":"HALT","stack":[{"type":"InteropInterface","iterator":[{"type":"Struct","value":[pk,amount]}]}]})
			},
			_ => unreachable!(),
		}
	});
	for (args, expected) in [
		(
			vec!["neo-account", "--account", HASH],
			json!({"balance":1234,"balance_height":42,"public_key":key,"last_gas_per_vote":reward}),
		),
		(vec!["candidates", "--limit", "1"], json!([{"public_key":key,"votes":1234}])),
	] {
		let mut cmd = vec!["--network", &node.url, "--format", "json", "contract"];
		cmd.extend(args);
		let output = cli.run(&cmd);
		assert_success(&output);
		assert_eq!(serde_json::from_slice::<Value>(&output.stdout).unwrap(), expected);
	}
	assert_eq!(node.calls().len(), 2);
}

fn deposit_reply(amount: &str, till: u32) -> Value {
	let stack = [amount.to_owned(), till.to_string(), "50".into(), "10000000".into(), "140".into()]
		.map(|n| json!({"type":"Integer","value":n}));
	json!({"state":"HALT","stack":stack,"gasconsumed":"123"})
}

#[test]
fn verification_preview_preserves_params_and_signer_order_and_reports_rejection() {
	let cli = CliTest::new();
	let other = "0x1111111111111111111111111111111111111111";
	let node = LocalServer::rpc(|method, _| {
		assert_eq!(method, "invokecontractverify");
		json!({"state":"HALT","stack":[{"type":"Boolean","value":false}],"gasconsumed":"30"})
	});
	let base = [
		"--network",
		&node.url,
		"--format",
		"json",
		"contract",
		"preview-verify",
		"--script-hash",
		HASH,
	];
	let mut args = base.to_vec();
	args.extend(["--params", r#"[42,"0x0102"]"#, "--account", other, "--account", HASH]);
	let output = cli.run(&args);
	assert_success(&output);
	assert_eq!(
		serde_json::from_slice::<Value>(&output.stdout).unwrap(),
		json!({
			"script_hash":HASH,"simulated":true,"accepted":false
		})
	);
	let calls = node.calls();
	assert_eq!(calls.len(), 1);
	let params = &calls[0]["params"];
	assert_eq!(params[0], &HASH[2..]);
	assert_eq!(
		params[1],
		json!([{"type":"Integer","value":"42"},{"type":"ByteArray","value":"AQI="}])
	);
	for (i, account) in [other, HASH].iter().enumerate() {
		assert_eq!(
			params[2][i]["account"].as_str().unwrap().trim_start_matches("0x"),
			&account[2..]
		);
		assert_eq!(params[2][i]["scopes"], "CalledByEntry");
	}
	for invalid in
		[vec!["--params", "{"], vec!["--account", "?"], vec!["--account", HASH, "--account", HASH]]
	{
		let mut args = base.to_vec();
		args.extend(invalid);
		let output = cli.run(&args);
		assert!(!output.status.success());
		assert!(output.stdout.is_empty());
		assert!(node.calls().is_empty());
	}
}

#[test]
fn version_and_nested_contract_help_work_on_the_default_process_stack() {
	let cli = CliTest::new();
	let version = cli.run(&["version"]);
	assert_success(&version);
	assert_output_contains(&version, env!("CARGO_PKG_VERSION"));
	assert_output_contains(&version, env!("CARGO_PKG_REPOSITORY"));
	let json_version = cli.run(&["--format", "json", "version"]);
	assert_success(&json_version);
	assert_eq!(
		serde_json::from_slice::<Value>(&json_version.stdout).unwrap()["version"],
		env!("CARGO_PKG_VERSION")
	);
	for (args, expected) in [
		(vec!["--help"], "contract"),
		(vec!["contract", "--help"], "nns"),
		(vec!["help", "contract", "nns"], "preview"),
		(vec!["contract", "nns", "--resolver", HASH, "preview", "--help"], "set-price"),
	] {
		let output = cli.run(&args);
		assert_success(&output);
		assert_output_contains(&output, expected);
	}
	let missing = cli.run(&["contract"]);
	assert!(!missing.status.success());
	assert!(String::from_utf8_lossy(&missing.stderr).contains("Usage"));
}

fn run_nns(cli: &CliTest, node: &LocalServer, args: &[&str]) -> std::process::Output {
	let mut cmd =
		vec!["--network", &node.url, "--format", "json", "contract", "nns", "--resolver", HASH];
	cmd.extend_from_slice(args);
	cli.run(&cmd)
}

#[test]
fn nns_preview_checks_signers_fee_and_renewal_result_without_a_wallet() {
	use neo3::StackItem;
	let cli = CliTest::new();
	let other = "0x1111111111111111111111111111111111111111";
	let node = LocalServer::rpc(|method, _| {
		assert_eq!(method, "invokescript");
		json!({"gasconsumed":"100000001","state":"HALT","stack":[StackItem::Integer(1822053833652)]})
	});
	let out = run_nns(
		&cli,
		&node,
		&["preview", "--account", HASH, "--account", other, "renew", "alice.neo", "--years", "2"],
	);
	assert_success(&out);
	let result: Value = serde_json::from_slice(&out.stdout).unwrap();
	assert_eq!(result["simulated"], true);
	assert_eq!(result["resolver"], HASH);
	assert_eq!(result["gas_consumed"], "1.00000001");
	assert_eq!(result["expiration"], 1822053833652i64);
	let calls = node.calls();
	assert_eq!(calls.len(), 1);
	let args = &calls[0]["params"];
	use base64::{Engine, engine::general_purpose::STANDARD};
	assert_eq!(
		result["script_hex"],
		hex::encode(STANDARD.decode(args[0].as_str().unwrap()).unwrap())
	);
	for (i, account) in [HASH, other].iter().enumerate() {
		assert_eq!(args[1][i]["account"], *account);
		assert_eq!(args[1][i]["scopes"], "CalledByEntry");
	}
}

#[test]
fn nns_preview_rejects_false_registration_and_invalid_inputs() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, _| {
		assert_eq!(method, "invokescript");
		json!({"gasconsumed":"1","state":"HALT","stack":[{"type":"Boolean","value":false}]})
	});
	let run = |operation: &[&str]| {
		let mut args = vec!["preview", "--account", HASH];
		args.extend_from_slice(operation);
		run_nns(&cli, &node, &args)
	};
	let failure = run(&["register", "alice.neo", "--owner", HASH]);
	assert!(!failure.status.success());
	assert!(failure.stdout.is_empty());
	assert!(String::from_utf8_lossy(&failure.stderr).contains("not available"));
	assert_eq!(node.calls().len(), 1);
	for args in [
		vec!["register", "sub.alice.neo", "--owner", HASH],
		vec!["renew", "alice.neo", "--years", "0"],
		vec!["set-price", "--prices", "restricted,1"],
		vec!["set-price", "--prices", "1,10000.00000001"],
		vec!["set-price", "--prices", "1,0.000000001"],
		vec!["set-price", "--prices", "1,,0"],
		vec!["set-record", "alice.neo", "--type", "A", "--data", "not-an-ip"],
		vec!["set-admin", "alice.neo", "--admin", "bad"],
		vec!["--account", HASH, "clear-admin", "alice.neo"],
	] {
		let out = run(&args);
		assert!(!out.status.success(), "{args:?}");
		assert!(out.stdout.is_empty());
		assert!(node.calls().is_empty(), "{args:?}");
	}
}

#[test]
fn nns_availability_and_registration_use_one_script_and_keep_owner_separate() {
	use base64::{Engine, engine::general_purpose::STANDARD};
	use neo3::StackItem;
	let cli = CliTest::new();
	for (price, available, gas) in
		[(-1, false, None), (0, true, Some("0")), (123456789, false, Some("1.23456789"))]
	{
		let node = LocalServer::rpc(move |method, params| {
			assert_eq!(method, "invokescript");
			let script = STANDARD.decode(params[0].as_str().unwrap()).unwrap();
			assert_eq!(script[0], 0x15); // the label 'alice' has five bytes
			let mut hash = hex::decode(&HASH[2..]).unwrap();
			hash.reverse();
			assert_eq!(script.windows(20).filter(|bytes| *bytes == hash.as_slice()).count(), 2);
			json!({"gasconsumed":"30","state":"HALT","stack":[StackItem::Integer(price),StackItem::Boolean(available)]})
		});
		let output = run_nns(&cli, &node, &["quote", "alice.neo"]);
		assert_success(&output);
		assert_eq!(
			serde_json::from_slice::<Value>(&output.stdout).unwrap(),
			json!({
				"name":"alice.neo","available":available,"requires_committee":price<0,
				"annual_gas":gas,"annual_base_units":gas.map(|_|price.to_string())
			})
		);
		assert_eq!(node.calls().len(), 1);
	}
	let node = LocalServer::rpc(|method, _| {
		assert_eq!(method, "invokescript");
		let bytes = |value: &str| StackItem::ByteString(value.as_bytes().to_vec());
		let props = StackItem::Map(vec![
			(bytes("name"), bytes("alice.neo")),
			(bytes("expiration"), StackItem::Integer(1822053833652)),
			(bytes("admin"), StackItem::Null),
		]);
		json!({"gasconsumed":"30","state":"HALT","stack":[StackItem::ByteString((0..20).collect()),props]})
	});
	let output = run_nns(&cli, &node, &["registration", "alice.neo"]);
	assert_success(&output);
	let result: Value = serde_json::from_slice(&output.stdout).unwrap();
	assert_eq!(result["owner"], "0x131211100f0e0d0c0b0a09080706050403020100");
	assert_eq!(result["expiration"], 1822053833652i64);
	assert!(result["admin"].is_null());
	assert!(result["owner_address"].as_str().unwrap().starts_with('N'));
	assert_eq!(node.calls().len(), 1);
}

#[test]
fn nns_resolve_preserves_null_empty_text_and_faults() {
	use neo3::StackItem;
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, params| {
		assert_eq!(method, "invokefunction");
		assert_eq!(params[0], &HASH[2..]);
		assert_eq!(params[2][0]["value"], "sub.alice.neo");
		let item = match params[2][1]["value"].as_str().unwrap() {
			"1" => return json!({"state":"FAULT","exception":"expired target","stack":[]}),
			"28" => StackItem::Null,
			"5" => StackItem::ByteString(b"alias.neo".to_vec()),
			"16" if params[1] == "getRecord" => StackItem::Buffer(vec![]),
			"16" => StackItem::ByteString(b"NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r".to_vec()),
			_ => unreachable!(),
		};
		json!({"state":"HALT","stack":[item]})
	});
	for (kind, data, direct) in [
		("txt", json!(""), true),
		("AAAA", Value::Null, false),
		("cname", json!("alias.neo"), false),
	] {
		let mut args = vec![
			"resolve",
			if direct { "sub.alice.neo" } else { "sub.alice.neo." },
			"--type",
			kind,
		];
		if direct {
			args.push("--direct");
		}
		let output = run_nns(&cli, &node, &args);
		assert_success(&output);
		let row: Value = serde_json::from_slice(&output.stdout).unwrap();
		assert_eq!(row["direct"], direct);
		assert_eq!(row["record_type"], kind.to_ascii_uppercase());
		assert_eq!(row.get("data"), Some(&data));
	}
	let output = run_nns(&cli, &node, &["address", "sub.alice.neo"]);
	assert_success(&output);
	let row: Value = serde_json::from_slice(&output.stdout).unwrap();
	assert_eq!(row["address"], "NTXJgQrqxnSFFqKe3oBejnnzjms61Yzb8r");
	let fault = run_nns(&cli, &node, &["resolve", "sub.alice.neo", "--type", "A"]);
	assert!(!fault.status.success());
	assert!(fault.stdout.is_empty());
	assert!(String::from_utf8_lossy(&fault.stderr).contains("expired target"));
	assert_eq!(node.calls().len(), 5);
}

#[test]
fn nns_record_paging_terminates_the_session_and_validates_before_rpc() {
	use neo3::StackItem;
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, params| match method {
		"invokefunction" => {
			assert_eq!(params[1], "getAllRecords");
			json!({"state":"HALT","session":"s","stack":[{"type":"InteropInterface","id":"i"}]})
		},
		"traverseiterator" => {
			assert_eq!(params, &json!(["s", "i", 1]));
			json!([StackItem::Struct(vec![
				StackItem::ByteString(b"sub.alice.neo".to_vec()),
				StackItem::Integer(16),
				StackItem::ByteString(b"test".to_vec())
			])])
		},
		"terminatesession" => json!(true),
		"invokescript" => {
			json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Array(vec![StackItem::ByteString(b"neo".to_vec())])]})
		},
		_ => unreachable!(),
	});
	let output = run_nns(&cli, &node, &["records", "alice.neo", "--limit", "1"]);
	assert_success(&output);
	assert_eq!(
		serde_json::from_slice::<Value>(&output.stdout).unwrap(),
		json!([{"name":"sub.alice.neo","record_type":"TXT","data":"test"}])
	);
	let calls = node.calls();
	assert_eq!(calls.len(), 3);
	assert_eq!(calls[2]["method"], "terminatesession");
	let roots = run_nns(&cli, &node, &["roots", "--expand"]);
	assert_success(&roots);
	assert_eq!(serde_json::from_slice::<Value>(&roots.stdout).unwrap(), json!(["neo"]));
	assert_eq!(node.calls().len(), 1);
	for args in [
		vec!["records", "sub.alice.neo"],
		vec!["quote", "Alice.neo"],
		vec!["resolve", "alice.neo", "--type", "MX"],
		vec!["address", "alice.neo.."],
		vec!["roots", "--limit", "0"],
		vec!["roots", "--expand", "--batch-size", "2"],
	] {
		let output = run_nns(&cli, &node, &args);
		assert!(!output.status.success(), "{args:?}");
		assert!(output.stdout.is_empty());
	}
	assert!(node.calls().is_empty());
}

#[test]
fn designated_role_names_use_native_codes_and_an_explicit_next_block_index() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, _| match method {
		"getblockcount" => json!(3000000000u32),
		"invokefunction" => json!({"state":"HALT","stack":[{"type":"Array","value":[]}]}),
		_ => unreachable!(),
	});
	for (role, code) in
		[("oracle", "8"), ("state-validator", "4"), ("neofs-alphabet", "16"), ("notary", "32")]
	{
		let output = cli.run(&[
			"--network",
			&node.url,
			"--format",
			"json",
			"contract",
			"designated",
			"--role",
			role,
			"--height",
			"3000000000",
		]);
		assert_success(&output);
		let result: Value = serde_json::from_slice(&output.stdout).unwrap();
		assert_eq!(result, json!({"role":role,"block_index":3000000000u32,"public_keys":[]}));
		let calls = node.calls();
		assert_eq!(calls.len(), 2);
		assert_eq!(calls[1]["params"][2][0]["value"], code);
		assert_eq!(calls[1]["params"][2][1]["value"], "3000000000");
	}
}

#[test]
fn notary_owner_previews_require_an_active_deposit_and_a_true_vm_result() {
	let cli = CliTest::new();
	for till in [0, 49, 51] {
		let node = LocalServer::rpc(move |method, args| {
			assert_eq!(method, "invokescript");
			if args[1] == json!([]) {
				return deposit_reply(if till == 0 { "0" } else { "1" }, till);
			}
			json!({"state":"HALT","gasconsumed":"10","stack":[{"type":"Boolean","value":false}]})
		});
		for (action, extra, simulate) in [
			("preview-notary-lock", vec!["--till", "52"], till > 0),
			("preview-notary-withdraw", vec![], till == 49),
		] {
			let mut args = vec![
				"--network",
				&node.url,
				"--format",
				"json",
				"contract",
				action,
				"--account",
				HASH,
			];
			args.extend(extra);
			let out = cli.run(&args);
			assert!(!out.status.success());
			assert!(out.stdout.is_empty());
			let err = String::from_utf8_lossy(&out.stderr);
			assert_eq!(node.calls().len(), if simulate { 2 } else { 1 }, "{err}");
			if simulate {
				assert!(err.contains("returned false"), "{err}");
			}
		}
	}
}

#[test]
fn notary_deposit_query_keeps_exact_amounts_and_lock_state() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, args| {
		assert_eq!(method, "invokescript");
		assert_eq!(args[1], json!([]));
		deposit_reply("18446744073709551617", 50)
	});
	let out = cli.run(&[
		"--network",
		&node.url,
		"--format",
		"json",
		"contract",
		"notary",
		"--account",
		HASH,
	]);
	assert_success(&out);
	let value: Value = serde_json::from_slice(&out.stdout).unwrap();
	assert_eq!(
		value,
		json!({"account":HASH,"block_height":50,"base_units":"18446744073709551617",
			"gas":"184467440737.09551617","till":50,"exists":true,"unlocked":true,
			"minimum_till":52,"minimum_base_units":"0","minimum_gas":"0",
			"fee_per_key":10000000,"max_not_valid_before_delta":140
		})
	);
	assert_eq!(node.calls().len(), 1);
}

#[test]
fn notary_preview_validates_exact_amount_before_simulating_and_checks_the_transfer_result() {
	use base64::{Engine, engine::general_purpose::STANDARD};
	let cli = CliTest::new();
	for ok in [true, false] {
		let node = LocalServer::rpc(move |method, args| {
			assert_eq!(method, "invokescript");
			if args[1] == json!([]) {
				return deposit_reply("0", 0);
			}
			assert_eq!(
				args[1][0]["account"].as_str().unwrap().trim_start_matches("0x"),
				&HASH[2..]
			);
			assert_eq!(args[1][0]["scopes"], "CalledByEntry");
			json!({"state":"HALT","gasconsumed":"501","stack":[{"type":"Boolean","value":ok}]})
		});
		let run = |amount: &str, till: &str| {
			cli.run(&[
				"--network",
				&node.url,
				"--format",
				"json",
				"contract",
				"preview-notary-deposit",
				"--account",
				HASH,
				"--amount",
				amount,
				"--till",
				till,
			])
		};
		for (amount, till, count) in
			[("0.000000001", "52", 0), ("0.2", "1", 0), ("0.19999999", "52", 1), ("0.2", "51", 1)]
		{
			let out = run(amount, till);
			assert!(!out.status.success());
			assert!(out.stdout.is_empty());
			assert_eq!(node.calls().len(), count);
		}
		let out = run("0.20000001", "52");
		let requests = node.calls();
		assert_eq!(requests.len(), 2);
		if ok {
			assert_success(&out);
			let value: Value = serde_json::from_slice(&out.stdout).unwrap();
			assert_eq!(value["base_units"], "20000001");
			assert_eq!(value["gas_consumed"], "0.00000501");
			assert_eq!(value["estimated_till"], 52);
			assert_eq!(value["simulated"], true);
			let bytes = STANDARD.decode(requests[1]["params"][0].as_str().unwrap()).unwrap();
			assert_eq!(value["script_hex"], hex::encode(bytes));
		} else {
			assert!(!out.status.success());
			assert!(out.stdout.is_empty());
			assert!(String::from_utf8_lossy(&out.stderr).contains("returned false"));
		}
	}
}

#[test]
fn policy_lists_preserve_large_fees_and_reject_invalid_records() {
	use base64::{Engine, engine::general_purpose::STANDARD};
	let cli = CliTest::new();
	for value in ["9007199254740993", "-1"] {
		let node = LocalServer::rpc(move |method, args| {
			assert_eq!(method, "invokefunction");
			let mut raw = hex::decode(&HASH[2..]).unwrap();
			raw.reverse();
			let hash = json!({"type":"ByteString","value":STANDARD.encode(raw)});
			let item = match args[1].as_str().unwrap() {
				"getBlockedAccounts" => hash,
				"getWhitelistFeeContracts" => json!({"type":"Struct","value":[hash,
					{"type":"ByteString","value":STANDARD.encode(b"balanceOf")},
					{"type":"Integer","value":"1"},{"type":"Integer","value":value}
				]}),
				_ => panic!("unexpected getter"),
			};
			json!({"state":"HALT","stack":[{"type":"InteropInterface","iterator":[item]}]})
		});
		let run = |cmd: &str| {
			cli.run(&["--network", &node.url, "--format", "json", "contract", cmd, "--limit", "1"])
		};
		let output = run("blocked-accounts");
		assert_success(&output);
		assert_eq!(serde_json::from_slice::<Value>(&output.stdout).unwrap(), json!([HASH]));
		let output = run("whitelist-fees");
		if value == "-1" {
			assert!(!output.status.success());
			assert!(output.stdout.is_empty());
		} else {
			assert_success(&output);
			assert_eq!(
				serde_json::from_slice::<Value>(&output.stdout).unwrap(),
				json!([{
					"contract_hash":HASH,"method":"balanceOf","arg_count":1,"fixed_fee":value
				}])
			);
		}
	}
}

#[test]
fn policy_is_a_single_vm_read_and_only_missing_methods_are_optional() {
	let cli = CliTest::new();
	for fault in [true, false] {
		let node = LocalServer::rpc(move |method, _| {
			assert_eq!(method, "invokescript");
			if fault {
				return json!({"state":"FAULT","gasconsumed":"1","exception":"policy query failed","stack":[]});
			}
			let absent = json!({"type":"Boolean","value":false});
			let integer = |n: i64| json!({"type":"Integer","value":n.to_string()});
			json!({"state":"HALT","gasconsumed":"1","stack":[integer(1000),integer(0),integer(100000),
				{"type":"Boolean","value":true},integer(1234),absent,absent,absent,absent]})
		});
		let output = cli.run(&["--network", &node.url, "--format", "json", "contract", "policy"]);
		assert_eq!(node.calls().len(), 1);
		if fault {
			assert!(!output.status.success());
			assert!(output.stdout.is_empty());
			assert!(String::from_utf8_lossy(&output.stderr).contains("policy query failed"));
			continue;
		}
		assert_success(&output);
		assert_eq!(
			serde_json::from_slice::<Value>(&output.stdout).unwrap(),
			json!({
				"fee_per_byte":1000,"storage_price":100000,"exec_fee_factor":0,"exec_pico_fee_factor":1234,
				"milliseconds_per_block":null,"max_valid_until_block_increment":null,
				"max_traceable_blocks":null,"temporary_storage_max_ttl":null
			})
		);
		let text = cli.run(&["--network", &node.url, "contract", "policy"]);
		assert_success(&text);
		assert_output_contains(&text, "1234 picoGAS");
		assert_output_contains(&text, "Block interval: Not supported");
	}
}

#[test]
fn oracle_price_displays_exact_units_and_rejects_malformed_replies() {
	let cli = CliTest::new();
	for price in ["9007199254740993", "0", "-1"] {
		let node = LocalServer::rpc(move |method, args| {
			assert_eq!(method, "invokefunction");
			assert_eq!(args[0], "fe924b7cfe89ddd271abaf7210a80a7e11178758");
			assert_eq!(args[1], "getPrice");
			json!({"state":"HALT","stack":[{"type":"Integer","value":price}]})
		});
		let output =
			cli.run(&["--network", &node.url, "--format", "json", "contract", "oracle-price"]);
		if price == "9007199254740993" {
			assert_success(&output);
			assert_eq!(
				serde_json::from_slice::<Value>(&output.stdout).unwrap(),
				json!({"base_units":price,"gas":"90071992.54740993"})
			);
		} else {
			assert!(!output.status.success());
			assert!(output.stdout.is_empty());
		}
	}
}

#[test]
fn list_contracts_closes_sessions_before_returning_json_or_errors() {
	let cli = CliTest::new();
	for valid in [true, false] {
		let node = LocalServer::rpc(move |method, args| match method {
			"invokefunction" => {
				assert_eq!(args[1], "getContractHashes");
				json!({"state":"HALT","session":"s","stack":[{"type":"InteropInterface","id":"i"}]})
			},
			"traverseiterator" => {
				assert_eq!(args, &json!(["s", "i", 1]));
				let id = if valid { "AAABAg==" } else { "AQ==" };
				json!([{"type":"Struct","value":[{"type":"ByteString","value":id},{"type":"ByteString","value":"AAECAwQFBgcICQoLDA0ODxAREhM="}]}])
			},
			"terminatesession" => {
				assert_eq!(args, &json!(["s"]));
				json!(true)
			},
			_ => unreachable!(),
		});
		let output = cli.run(&[
			"--network",
			&node.url,
			"--format",
			"json",
			"contract",
			"list",
			"--limit",
			"1",
		]);
		assert_eq!(node.calls().len(), 3);
		if valid {
			assert_success(&output);
			let rows: Value = serde_json::from_slice(&output.stdout).unwrap();
			assert_eq!(
				rows,
				json!([{"id":258,"hash":"0x131211100f0e0d0c0b0a09080706050403020100"}])
			);
		} else {
			assert!(!output.status.success());
			assert!(output.stdout.is_empty());
			assert!(String::from_utf8_lossy(&output.stderr).contains("four bytes"));
		}
	}
}

#[test]
fn contract_previews_discard_closed_handles_and_preserve_inline_prefixes() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, args| match method {
		"invokefunction" => {
			json!({"state":args[1],"session":"s","stack":[{"type":"InteropInterface","id":"i","iterator":[{"type":"Integer","value":"42"}]}]})
		},
		"terminatesession" => json!(true),
		_ => unreachable!(),
	});
	for method in ["HALT", "FAULT"] {
		let output = cli.run(&[
			"--network",
			&node.url,
			"--format",
			"json",
			"contract",
			"call",
			"--script-hash",
			HASH,
			"--method",
			method,
		]);
		let requests = node.calls();
		assert_eq!(requests.len(), 2);
		assert_eq!(requests[1]["method"], "terminatesession");
		if method == "FAULT" {
			assert!(!output.status.success());
			assert!(output.stdout.is_empty());
			continue;
		}
		assert_success(&output);
		let result: Value = serde_json::from_slice(&output.stdout).unwrap();
		assert!(result["session"].is_null());
		assert!(result["stack"][0]["id"].is_null());
		assert_eq!(result["stack"][0]["truncated"], true);
		assert_eq!(result["stack"][0]["iterator"][0]["value"], "42");
	}
}

#[test]
fn invalid_contract_list_options_are_rejected_locally() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|_, _| json!(null));
	for options in
		[vec!["--limit", "0"], vec!["--batch-size", "0"], vec!["--expand", "--batch-size", "3"]]
	{
		let mut args = vec!["--network", &node.url, "contract", "list"];
		args.extend(options);
		assert!(!cli.run(&args).status.success());
	}
	assert!(node.calls().is_empty());
}

#[test]
fn wrong_contract_hash_is_an_error() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|_, _| state());
	let result = cli.run(&[
		"--network",
		&node.url,
		"contract",
		"get",
		"--script-hash",
		"1111111111111111111111111111111111111111",
	]);
	assert!(!result.status.success());
	assert!(String::from_utf8_lossy(&result.stderr).contains("Requested contract hash"));
	assert!(!String::from_utf8_lossy(&result.stdout).contains("NeoToken"));
}

#[test]
fn storage_keys_use_base64_and_preserve_page_offset() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, _| match method {
		"getstorage" => json!("AQID"),
		"findstorage" => {
			json!({"truncated":true,"next":99,"results":[{"key":"AQID","value":"AA=="}]})
		},
		_ => panic!("unexpected {method}"),
	});
	for args in [
		vec!["storage", "--script-hash", HASH, "--key", "0X00ff"],
		vec!["find-storage", "--script-hash", HASH, "--prefix", "0x00ff", "--start", "15"],
	] {
		let mut command = vec!["--network", node.url.as_str(), "contract"];
		command.extend(args);
		let output = cli.run(&command);
		assert_success(&output);
		assert_output_contains(&output, "AQID");
	}
	let calls = node.calls();
	assert_eq!(calls[0]["params"], json!([&HASH[2..], "AP8="]));
	assert_eq!(calls[1]["params"], json!([&HASH[2..], "AP8=", 15]));
}

#[test]
fn storage_pages_follow_node_continuations_and_keep_the_default_shape() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, args| {
		assert_eq!(method, "findstorage");
		assert_eq!(args[0], HASH[2..]);
		assert_eq!(args[1], "AP8=");
		match args[2].as_u64().unwrap() {
			15 => json!({"truncated":true,"next":99,"results":[{"key":"AP8=","value":"AA=="}]}),
			99 => json!({"truncated":false,"next":100,"results":[{"key":"AP8B","value":""}]}),
			pos => panic!("unexpected start {pos}"),
		}
	});
	for (group, flag) in [("contract", "--script-hash"), ("blockchain", "--contract")] {
		for extra in [vec![], vec!["--pages", "1"], vec!["--pages", "5"], vec!["--all"]] {
			let mut args = vec![
				"--format",
				"json",
				"--network",
				&node.url,
				group,
				"find-storage",
				flag,
				HASH,
				"--prefix",
				"0X00ff",
				"--start",
				"15",
			];
			args.extend_from_slice(&extra);
			let output = cli.run(&args);
			assert_success(&output);
			let parsed: Value = serde_json::from_slice(&output.stdout).unwrap();
			let calls = node.calls();
			let expected = if extra.is_empty() || extra.last() == Some(&"1") { 1 } else { 2 };
			assert_eq!(calls.len(), expected);
			if extra.is_empty() {
				assert_eq!(parsed["next"], 99);
			} else {
				assert_eq!(parsed.as_array().unwrap().len(), expected);
				assert_eq!(parsed[0]["next"], 99);
				if expected == 2 {
					assert_eq!(parsed[1]["truncated"], false);
					assert_eq!(parsed[1]["results"][0]["value"], "");
				}
			}
		}
	}
}

#[test]
fn storage_scan_failure_keeps_verified_pages_and_reports_resume_position() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, args| {
		assert_eq!(method, "findstorage");
		match args[2].as_u64().unwrap() {
			0 => json!({"truncated":true,"next":17,"results":[{"key":"AA==","value":"AQ=="}]}),
			17 => json!({"truncated":true,"next":17,"results":[]}),
			_ => unreachable!(),
		}
	});
	let args = [
		"--network",
		&node.url,
		"contract",
		"find-storage",
		"--script-hash",
		HASH,
		"--prefix",
		"00",
	];
	for flags in [vec!["--pages", "0"], vec!["--all", "--pages", "2"]] {
		let mut invalid = args.to_vec();
		invalid.extend(flags);
		assert_eq!(cli.run(&invalid).status.code(), Some(2));
	}
	assert!(node.calls().is_empty());
	let mut full = args.to_vec();
	full.push("--all");
	let result = cli.run(&full);
	assert!(!result.status.success());
	assert!(String::from_utf8_lossy(&result.stderr).contains("--start 17"), "{result:?}");
	let pages: Vec<Value> = serde_json::from_slice(&result.stdout).unwrap();
	assert_eq!(pages.len(), 1);
	assert_eq!(pages[0]["next"], 17);
	assert_eq!(node.calls().len(), 2);
}

#[test]
fn single_storage_values_support_json_and_reject_malformed_encodings() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, args| {
		assert_eq!(method, "getstorage");
		if args[1] == "AQ==" { json!("AA==") } else { json!("bad!") }
	});
	for (group, verb, flag) in
		[("contract", "storage", "--script-hash"), ("blockchain", "get-storage", "--contract")]
	{
		let read = |key: &str| {
			cli.run(&[
				"--network",
				&node.url,
				"--format",
				"json",
				group,
				verb,
				flag,
				HASH,
				"--key",
				key,
			])
		};
		let output = read("0x01");
		assert_success(&output);
		assert_eq!(serde_json::from_slice::<String>(&output.stdout).unwrap(), "AA==");
		for invalid in ["0x0x01", "02"] {
			let output = read(invalid);
			assert!(!output.status.success());
			assert!(output.stdout.is_empty());
		}
		assert_eq!(node.calls().len(), 2);
	}
}

#[test]
fn test_invocation_and_call_propagate_faults_without_submitting() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, args| {
		assert_eq!(method, "invokefunction");
		if args[1] == "fail" {
			json!({"script":"EQ==","state":"FAULT","gasconsumed":"100","exception":"mock VM fault","stack":[{"type":"Integer","value":"123"}]})
		} else {
			json!({"script":"EQ==","state":"HALT","gasconsumed":"100","stack":[{"type":"Integer","value":"42"}]})
		}
	});
	for subcommand in ["invoke", "call"] {
		for method in ["fail", "read"] {
			let mut command = vec![
				"--network",
				&node.url,
				"contract",
				subcommand,
				"--script-hash",
				HASH,
				"--method",
				method,
				"--params",
				r#"[true,42,"text","0x00ff"]"#,
			];
			if subcommand == "invoke" {
				command.push("--test-invoke");
			}
			let result = cli.run(&command);
			if method == "fail" {
				assert!(!result.status.success());
				assert!(String::from_utf8_lossy(&result.stderr).contains("mock VM fault"));
				assert!(!String::from_utf8_lossy(&result.stdout).contains("Integer(123)"));
			} else {
				assert_success(&result);
				assert_output_contains(&result, "Integer(42)");
			}
		}
	}
	let calls = node.calls();
	assert_eq!(calls.len(), 4);
	for call in calls {
		let args = &call["params"];
		assert_eq!(args[0], &HASH[2..]);
		assert_eq!(args[2][0]["type"], "Boolean");
		assert_eq!(args[2][1]["type"], "Integer");
		assert_eq!(args[2][2]["type"], "String");
		assert_eq!(args[2][3], json!({"type":"ByteArray","value":"AP8="}));
		assert_eq!(args[3], json!([]));
	}
}

#[test]
fn test_invocation_displays_exact_gas_or_an_explicit_missing_amount() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, args| {
		assert_eq!(method, "invokefunction");
		let mut response = json!({"state":"HALT","stack":[]});
		match args[1].as_str().unwrap() {
			"integer" => response["gasconsumed"] = json!(9007199254740993_u64),
			"decimal" => response["gasconsumed"] = json!("0.01000000"),
			"missing" => {},
			"float" => response["gasconsumed"] = json!(1.0),
			"fraction" => response["stack"] = json!([{"type":"Integer","value":0.75}]),
			"empty" => response["gasconsumed"] = json!(""),
			"invalid" => response["gasconsumed"] = json!("0.000000001"),
			_ => unreachable!(),
		}
		response
	});
	let invoke = |method: &str| {
		cli.run(&[
			"--network",
			&node.url,
			"contract",
			"invoke",
			"--script-hash",
			HASH,
			"--method",
			method,
			"--params",
			"[]",
			"--test-invoke",
		])
	};
	for (name, expected) in
		[("integer", "90071992.54740993 GAS"), ("decimal", "0.01 GAS"), ("missing", "not reported")]
	{
		let result = invoke(name);
		assert_success(&result);
		assert_output_contains(&result, &format!("Gas consumed: {expected}"));
	}
	for bad in ["invalid", "float", "fraction", "empty"] {
		assert!(!invoke(bad).status.success(), "{bad}");
	}
	assert_eq!(node.calls().len(), 7);
}

#[test]
fn json_invocations_round_trip_exact_arguments_and_stack_values() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|method, _| {
		assert_eq!(method, "invokefunction");
		json!({"state":"HALT","gasconsumed":"9007199254740993","stack":[{"type":"Integer","value":"18446744073709551617"}]})
	});
	let params = format!(
		r#"[18446744073709551617,"@{HASH}","0X00ff",{{"type":"String","value":"0x00ff"}}]"#
	);
	for verb in ["call", "invoke"] {
		let mut args = vec![
			"--network",
			&node.url,
			"--format",
			"json",
			"contract",
			verb,
			"--script-hash",
			HASH,
			"--method",
			"test",
			"--params",
			&params,
		];
		if verb == "invoke" {
			args.push("--test-invoke");
		}
		let result = cli.run(&args);
		assert_success(&result);
		let parsed: Value = serde_json::from_slice(&result.stdout).unwrap();
		assert_eq!(parsed["state"], "HALT");
		assert_eq!(parsed["gasconsumed"], "9007199254740993");
		assert_eq!(parsed["stack"][0], json!({"type":"Integer","value":"18446744073709551617"}));
	}
	let calls = node.calls();
	assert_eq!(calls.len(), 2);
	for request in calls {
		assert_eq!(
			request["params"][2],
			json!([
				{"type":"Integer","value":"18446744073709551617"},
				{"type":"Hash160","value":HASH},
				{"type":"ByteArray","value":"AP8="},
				{"type":"String","value":"0x00ff"}
			])
		);
	}
}

#[test]
fn malformed_arguments_report_the_index_without_contacting_the_node() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|_, _| json!(null));
	for value in [r#""0xzz""#, r#""@bad""#, "1.5", "1e50", r#"{"type":"Integer","value":"0.1"}"#] {
		let result = cli.run(&[
			"--network",
			&node.url,
			"contract",
			"call",
			"--script-hash",
			HASH,
			"--method",
			"test",
			"--params",
			&format!("[true,[{value}]]"),
		]);
		assert!(!result.status.success());
		let err = String::from_utf8_lossy(&result.stderr);
		assert!(err.contains("[1] [0]"), "{err}");
	}
	assert!(node.calls().is_empty());
}

#[test]
fn contract_simulation_uses_the_requested_payer_and_does_not_unlock_or_send() {
	use neo3::neo_types::{ScriptHash, ScriptHashExtension};
	use neo3::neo_wallets::{Wallet, WalletTrait};
	let cli = CliTest::new();
	let path = cli.temp_dir.path().join("payer.json");
	let mut wallet = Wallet::try_new().unwrap().with_network(42);
	let default = wallet.default_account().unwrap().get_script_hash();
	let other = wallet.create_account().unwrap().get_script_hash();
	wallet.set_scrypt_params(neo3::ScryptParamsDef { log_n: 10, r: 8, p: 1 });
	wallet.encrypt_accounts("fixture").unwrap();
	wallet.save_to_file(path.clone()).unwrap();
	let original = std::fs::read(&path).unwrap();
	let file = path.to_str().unwrap();
	let node = LocalServer::rpc(|method, _| match method {
		"getversion" => {
			let mut response = neo3::neo_clients::node_version_json();
			response["protocol"]["network"] = json!(42);
			response
		},
		"invokefunction" => json!({"state":"HALT","gasconsumed":"1","stack":[]}),
		_ => panic!("unexpected {method}"),
	});
	let run = |args: &[&str]| {
		let mut argv = vec![
			"--network",
			&node.url,
			"--format",
			"json",
			"contract",
			"invoke",
			"--method",
			"read",
			"--script-hash",
			HASH,
			"--test-invoke",
		];
		argv.extend_from_slice(args);
		cli.run(&argv)
	};
	for (args, expected) in [
		(vec!["--account", &other.to_address()], other),
		(vec!["--wallet", file], default),
		(vec!["--wallet", file, "--account", &other.to_address()], other),
	] {
		let result = run(&args);
		assert_success(&result);
		let json: Value = serde_json::from_slice(&result.stdout).unwrap();
		assert_eq!(json["state"], "HALT");
		let calls = node.calls();
		let expected_methods = if args.contains(&"--wallet") {
			vec!["getversion", "invokefunction"]
		} else {
			vec!["invokefunction"]
		};
		assert_eq!(
			calls.iter().map(|v| v["method"].as_str().unwrap()).collect::<Vec<_>>(),
			expected_methods
		);
		let last = calls.last().unwrap();
		let signer = &last["params"][3][0];
		assert_eq!(
			signer["account"].as_str().unwrap().trim_start_matches("0x"),
			format!("{expected:x}")
		);
		assert_eq!(signer["scopes"], "CalledByEntry");
	}
	assert!(
		!run(&["--wallet", file, "--account", &ScriptHash::zero().to_address()])
			.status
			.success()
	);
	assert!(!run(&["--account", "invalid"]).status.success());
	assert!(node.calls().is_empty());
	assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn contract_artifact_previews_match_the_sdk_method_and_payload() {
	use base64::{Engine, engine::general_purpose::STANDARD};
	use neo3::neo_types::{NefFile, NefFileExt};
	let cli = CliTest::new();
	let nef_path = cli.temp_dir.path().join("fixture.nef");
	let bytes = NefFileExt::to_array(&NefFile::new("fixture".to_owned(), vec![0x11, 0x40]));
	std::fs::write(&nef_path, &bytes).unwrap();
	let manifest = state()["manifest"].to_string();
	let manifest_path = cli.create_temp_file(&manifest);
	let node = LocalServer::rpc(|method, _| {
		assert_eq!(method, "invokefunction");
		json!({"state":"HALT","gasconsumed":"1","stack":[]})
	});
	for (verb, hash) in
		[("deploy", "fffdc93764dbaddd97c48f252a53ea4643faa3fd"), ("update", &HASH[2..])]
	{
		let mut args = vec![
			"--network",
			&node.url,
			"--format",
			"json",
			"contract",
			verb,
			"--nef",
			nef_path.to_str().unwrap(),
			"--manifest",
			manifest_path.to_str().unwrap(),
			"--dry-run",
		];
		if verb == "update" {
			args.extend(["--script-hash", HASH]);
		}
		let output = cli.run(&args);
		assert_success(&output);
		let value: Value = serde_json::from_slice(&output.stdout).unwrap();
		assert_eq!(value["state"], "HALT");
		let calls = node.calls();
		assert_eq!(calls.len(), 1);
		assert_eq!(
			calls[0]["params"],
			json!([hash,verb,[
			{"type":"ByteArray","value":STANDARD.encode(&bytes)},
			{"type":"ByteArray","value":STANDARD.encode(&manifest)}
		],[]])
		);
	}
	let mut malformed = bytes;
	malformed.push(0);
	std::fs::write(&nef_path, malformed).unwrap();
	let result = cli.run(&[
		"--network",
		&node.url,
		"contract",
		"deploy",
		"--nef",
		nef_path.to_str().unwrap(),
		"--manifest",
		manifest_path.to_str().unwrap(),
		"--dry-run",
	]);
	assert!(!result.status.success());
	assert!(node.calls().is_empty());
}

#[test]
fn saved_chain_id_protects_contract_previews_and_prepared_transactions() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|_, _| {
		let mut version = neo3::neo_clients::node_version_json();
		version["protocol"]["network"] = json!(4567);
		version
	});
	let cfg = cli.create_temp_file(&json!({
		"default_network":"Office","networks":[{"name":"Office","rpc_url":node.url,"chain_id":42,"network_type":"custom"}]
	}).to_string());
	let tx = concat!(
		"00000000000000000000000000000000000000000032000000",
		"01010000000000000000000000000000000000000000000140010000"
	);
	for command in [
		vec!["contract", "call", "--script-hash", HASH, "--method", "test"],
		vec!["contract", "preview-verify", "--script-hash", HASH],
		vec!["contract", "list"],
		vec!["contract", "list", "--expand"],
		vec!["contract", "candidates"],
		vec!["contract", "blocked-accounts"],
		vec!["contract", "whitelist-fees"],
		vec!["contract", "preview-notary-lock", "--account", HASH, "--till", "150"],
		vec!["contract", "preview-notary-withdraw", "--account", HASH],
		vec!["contract", "nns", "--resolver", HASH, "roots"],
		vec!["contract", "designated", "--role", "notary"],
		vec!["contract", "notary", "--account", HASH],
		vec![
			"contract",
			"preview-notary-deposit",
			"--account",
			HASH,
			"--amount",
			"1",
			"--till",
			"150",
		],
		vec!["contract", "policy"],
		vec!["contract", "oracle-price"],
		vec!["contract", "neo-account", "--account", HASH],
		vec!["blockchain", "send-raw", "--hex", tx],
	] {
		let mut args = vec!["--config", cfg.to_str().unwrap()];
		args.extend(command);
		let output = cli.run(&args);
		assert!(!output.status.success());
		let requests = node.calls();
		assert_eq!(requests.len(), 1);
		assert_eq!(requests[0]["method"], "getversion");
		let message = String::from_utf8_lossy(&output.stderr);
		assert!(message.contains("42") && message.contains("4567"), "{message}");
		assert!(output.stdout.is_empty());
	}
}

#[test]
fn watch_only_contract_wallet_cannot_sign_or_send() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|_, _| json!(null));
	let file = cli.create_temp_file(
		&json!({
			"name":"Preview","version":"1.0","scrypt":{"n":16384,"r":8,"p":8},
			"accounts":[{"address":"NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K","isDefault":true,"lock":false}]
		})
		.to_string(),
	);
	let output = cli.run(&[
		"--network",
		&node.url,
		"contract",
		"invoke",
		"--script-hash",
		HASH,
		"--method",
		"read",
		"--wallet",
		file.to_str().unwrap(),
	]);
	assert!(!output.status.success());
	assert!(node.calls().is_empty());
	let message = String::from_utf8_lossy(&output.stderr);
	assert!(message.contains("cannot sign"), "{message}");
}

#[test]
fn invalid_inputs_and_unsigned_deploy_never_contact_node() {
	let cli = CliTest::new();
	let node = LocalServer::rpc(|_, _| json!(null));
	for (args, expected) in [
		(vec!["get", "--script-hash", "00"], "20 bytes"),
		(vec!["neo-account", "--account", "invalid"], "Invalid N3 account address"),
		(vec!["call", "--script-hash", HASH, "--method", "test", "--params", "{}"], "Invalid JSON"),
		(
			vec![
				"call",
				"--script-hash",
				HASH,
				"--method",
				"test",
				"--params",
				r#"[{"type":"Map","value":[{"key":"A","value":1},{"key":"0x41","value":2}]}]"#,
			],
			"Duplicate VM map key",
		),
		(vec!["storage", "--script-hash", HASH, "--key", "abc"], "storage key"),
		(vec!["deploy", "--nef", "demo.nef", "--manifest", "demo.json"], "No wallet loaded"),
		(vec!["invoke", "--script-hash", HASH, "--method", "test"], "No wallet loaded"),
	] {
		let mut command = vec!["--network", node.url.as_str(), "contract"];
		command.extend(args);
		let result = cli.run(&command);
		assert!(!result.status.success());
		let err = String::from_utf8_lossy(&result.stderr);
		assert!(err.contains(expected), "{err}");
	}
	assert!(node.calls().is_empty());
}
