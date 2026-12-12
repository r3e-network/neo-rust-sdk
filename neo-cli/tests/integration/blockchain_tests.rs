use super::utils::{CliTest, LocalServer, assert_output_contains, assert_success};
use serde_json::json;

#[test]
fn chain_status_distinguishes_unavailable_counters_and_checks_the_network() {
	let cli = CliTest::new();
	for unavailable in [true, false] {
		let server = LocalServer::rpc(move |method, _| match method {
			"getversion" => {
				let mut version = neo3::neo_clients::node_version_json();
				version["protocol"]["network"] = json!(4567);
				if !unavailable {
					version["application"] =
						json!({"saveinvocations":true,"keeponlylateststate":false});
				}
				version
			},
			"getblockcount" => json!(99),
			"getblockheadercount" => json!(101),
			"getbestblockhash" => json!(format!("0x{}", "12".repeat(32))),
			"getconnectioncount" | "getrawmempool" if unavailable => json!(null),
			"getconnectioncount" => json!(0),
			"getrawmempool" => json!([]),
			_ => panic!("unexpected RPC {method}"),
		});
		let output = cli.run(&["--network", &server.url, "blockchain", "status"]);
		assert_success(&output);
		for label in ["Mempool Transactions", "Connections"] {
			assert_output_contains(
				&output,
				&format!("{label}: {}", if unavailable { "Unavailable" } else { "0" }),
			);
		}
		assert_output_contains(&output, "Block Count: 99");
		assert_output_contains(&output, "Header Count: 101");
		assert_eq!(server.calls().len(), 6);
		assert_output_contains(
			&output,
			if unavailable { "Save Invocations: Not reported" } else { "Save Invocations: Yes" },
		);
		let status =
			cli.run(&["--network", &server.url, "--format", "json", "blockchain", "status"]);
		assert_success(&status);
		let value: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
		assert_eq!(value["network_magic"], 4567);
		assert_eq!(value["block_count"], 99);
		assert_eq!(value["header_count"], 101);
		assert_eq!(value["best_block_hash"], format!("0x{}", "12".repeat(32)));
		let counter = if unavailable { json!(null) } else { json!(0) };
		assert_eq!(value["connections"], counter);
		assert_eq!(value["mempool_transactions"], counter);
		assert_eq!(
			value["application"],
			if unavailable {
				json!(null)
			} else {
				json!({"save_invocations":true,"keep_only_latest_state":false,"remove_untraceable_blocks":null})
			}
		);
		assert_eq!(server.calls().len(), 6);
		let config = cli.create_temp_file(&json!({
			"default_network":"Local", "networks":[{"name":"Local","network_type":"custom","rpc_url":server.url,"chain_id":42}]
		}).to_string());
		let output = cli.run(&["--config", config.to_str().unwrap(), "blockchain", "status"]);
		assert!(!output.status.success());
		assert!(String::from_utf8_lossy(&output.stderr).contains("reported 4567"), "{output:?}");
		assert!(!String::from_utf8_lossy(&output.stdout).contains("Best Block Hash:"));
	}
}

#[test]
fn export_checks_the_saved_network_before_creating_a_directory() {
	let cli = CliTest::new();
	let dir = tempfile::tempdir().unwrap();
	let dest = dir.path().join("export");
	let server = LocalServer::rpc(|_, _| {
		let mut version = neo3::neo_clients::node_version_json();
		version["protocol"]["network"] = json!(4567);
		version
	});
	let config = cli.create_temp_file(&json!({
		"default_network":"Local", "networks":[{"name":"Local","network_type":"custom","rpc_url":server.url,"chain_id":42}]
	}).to_string());
	for size in ["1", "2"] {
		let out = cli.run(&[
			"--config",
			config.to_str().unwrap(),
			"blockchain",
			"export",
			"--path",
			dest.to_str().unwrap(),
			"--batch-size",
			size,
		]);
		assert!(!out.status.success());
		assert!(String::from_utf8_lossy(&out.stderr).contains("reported 4567"), "{out:?}");
		assert!(!dest.exists());
		assert_eq!(
			server.calls().iter().map(|v| v["method"].clone()).collect::<Vec<_>>(),
			[json!("getversion")]
		);
	}
}

#[test]
fn export_batches_in_order_and_stops_at_the_first_unverified_block() {
	let cli = CliTest::new();
	for (mode, written) in
		[("valid", 5), ("duplicate", 0), ("rpc", 1), ("parent", 2), ("merkle", 3)]
	{
		let dir = tempfile::tempdir().unwrap();
		let dest = dir.path();
		let next = dest.join(format!("block_{}.json", written + 1));
		std::fs::write(&next, b"previous").unwrap();
		let server = LocalServer::new(move |_, body| {
			let req: serde_json::Value = serde_json::from_slice(body).unwrap();
			if req["method"] == "getblockcount" {
				return json!({"jsonrpc":"2.0","id":req["id"],"result":6}).to_string();
			}
			let calls = req.as_array().unwrap();
			let replies: Vec<_> = calls
				.iter()
				.rev()
				.map(|call| {
					let i = call["params"][0].as_u64().unwrap();
					assert_eq!(call["method"], "getblock");
					assert_eq!(call["params"], json!([i, 1]));
					let id = if mode == "duplicate" { &calls[0]["id"] } else { &call["id"] };
					if mode == "rpc" && i == 2 {
						return json!({"id":id,"jsonrpc":"2.0","error":{"code":-100,"message":"unknown block"}});
					}
					let parent = if mode == "parent" && i == 3 { 0 } else { i - 1 };
					let root = u64::from(mode == "merkle" && i == 4);
					json!({"id":id,"jsonrpc":"2.0","result":{
						"index":i,"hash":format!("0x{i:064x}"), "previousblockhash":format!("0x{parent:064x}"),
						"merkleroot":format!("0x{root:064x}"), "tx":[], "size":123, "version":0,
						"time":1000, "nonce":"0", "nextconsensus":"test", "confirmations":1
					}})
				})
				.collect();
			json!(replies).to_string()
		});
		let mut args = vec![
			"--format",
			"json",
			"--network",
			&server.url,
			"blockchain",
			"export",
			"--path",
			dest.to_str().unwrap(),
			"--start",
			"1",
			"--batch-size",
			"2",
		];
		let out = cli.run(&args);
		assert_eq!(out.status.success(), mode == "valid", "{mode} {out:?}");
		if mode == "valid" {
			let summary: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
			assert_eq!(
				summary,
				json!({"path":dest, "start":1,"end":5,"exported":5,"batch_size":2})
			);
		} else {
			assert!(out.stdout.is_empty(), "{out:?}");
		}
		let calls = server.calls();
		assert_eq!(calls.len(), 2 + written / 2, "{mode} {out:?}");
		assert_eq!(calls[1][0]["id"], 2);
		for index in 1..=written {
			let bytes = std::fs::read(dest.join(format!("block_{index}.json"))).unwrap();
			let block: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
			assert_eq!(block["index"], index);
		}
		assert_eq!(std::fs::read(&next).unwrap(), b"previous");
		assert_eq!(std::fs::read_dir(dest).unwrap().count(), written + 1);
		if mode == "valid" {
			assert_eq!(calls[3].as_array().unwrap().len(), 1);
			for size in ["0", "101"] {
				*args.last_mut().unwrap() = size;
				assert_eq!(cli.run(&args).status.code(), Some(2));
				assert!(server.calls().is_empty());
			}
		}
	}
}

#[test]
fn transaction_height_can_wait_for_verified_inclusion_and_print_only_the_index() {
	let cli = CliTest::new();
	let hash = format!("0x{}", "ab".repeat(32));
	let expected = hash.clone();
	let server = LocalServer::rpc(move |method, params| match method {
		"gettransactionheight" => {
			assert_eq!(params, &json!([&expected[2..]]));
			json!(42)
		},
		"getblock" => {
			assert_eq!(params, &json!([42, 1]));
			json!({"index":42,"merkleroot":expected,"tx":[{"hash":expected}]})
		},
		_ => panic!("unexpected RPC {method}"),
	});
	let mut args = vec!["--network", &server.url, "blockchain", "tx-height", "--hash", &hash];
	let output = cli.run(&args);
	assert_success(&output);
	assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
	assert_eq!(server.calls().len(), 1);
	args.extend(["--wait", "3"]);
	let output = cli.run(&args);
	assert_success(&output);
	assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
	let calls = server.calls();
	assert_eq!(calls.len(), 2);
	assert_eq!(calls[0]["method"], "gettransactionheight");
	assert_eq!(calls[1]["method"], "getblock");
	*args.last_mut().unwrap() = "0";
	assert_eq!(cli.run(&args).status.code(), Some(2));
	assert!(server.calls().is_empty());
}

#[test]
fn transaction_height_wait_rejects_inconsistent_blocks() {
	let cli = CliTest::new();
	let hash = format!("0x{}", "ab".repeat(32));
	let server = LocalServer::rpc(|method, _| match method {
		"gettransactionheight" => json!(42),
		"getblock" => json!({"index":42,"merkleroot":"00".repeat(32),"tx":[]}),
		_ => panic!("unexpected RPC {method}"),
	});
	let output =
		cli.run(&["--network", &server.url, "blockchain", "tx-height", "-x", &hash, "--wait", "3"]);
	assert!(!output.status.success());
	assert!(output.stdout.is_empty());
	assert!(String::from_utf8_lossy(&output.stderr).contains(&hash), "{output:?}");
}

#[test]
fn transaction_height_wait_rejects_a_list_with_the_right_id_but_wrong_root() {
	let cli = CliTest::new();
	let hash = format!("0x{}", "ab".repeat(32));
	let expected = hash.clone();
	let server = LocalServer::rpc(move |method, _| match method {
		"gettransactionheight" => json!(42),
		"getblock" => json!({"index":42,"merkleroot":"00".repeat(32),"tx":[{"hash":expected}]}),
		_ => panic!("unexpected RPC {method}"),
	});
	let output =
		cli.run(&["--network", &server.url, "blockchain", "tx-height", "-x", &hash, "--wait", "3"]);
	assert!(!output.status.success());
	assert!(output.stdout.is_empty());
	assert!(String::from_utf8_lossy(&output.stderr).contains("Merkle root"), "{output:?}");
	assert_eq!(server.calls().len(), 2);
}

#[test]
fn raw_block_outputs_only_verified_base64_or_hex() {
	use base64::{Engine as _, engine::general_purpose::STANDARD};
	const GENESIS: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACI6hnvVQEAAB2sK3wAAAAAAAAAAABrEj3YvscYZIhSu8eFleNTagWPnwEAAREA";
	const HASH: &str = "0x1f4d1defa46faa5e7b9b8d3f79a06bec777d7c26c4aa5f6f5899a291daa87c15";
	let cli = CliTest::new();
	let bytes = STANDARD.decode(GENESIS).unwrap();
	let header = &bytes[..bytes.len() - 1]; // Exclude the empty transaction count.
	let encoded_header = STANDARD.encode(header);
	let server = LocalServer::rpc(move |method, params| match method {
		"getblock" => {
			assert_eq!(params, &json!([0, 0]));
			json!(GENESIS)
		},
		"getblockheader" => {
			assert_eq!(params, &json!([&HASH[2..], 0]));
			json!(encoded_header)
		},
		_ => panic!("unexpected method {method}"),
	});
	let base = ["--network", &server.url, "blockchain", "raw-block", "--identifier"];
	for (flags, expected) in [
		(vec!["0"], GENESIS.to_owned()),
		(vec!["0", "--hex"], hex::encode(&bytes)),
		(vec![HASH, "--header-only"], STANDARD.encode(header)),
		(vec![HASH, "--header-only", "--hex"], hex::encode(header)),
	] {
		let mut args = base.to_vec();
		args.extend(flags);
		let result = cli.run(&args);
		assert_success(&result);
		assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), expected);
	}
	let result = cli.run(&[
		"--network",
		&server.url,
		"--format",
		"json",
		"blockchain",
		"raw-block",
		"-i",
		"0",
	]);
	assert_success(&result);
	assert_eq!(serde_json::from_slice::<String>(&result.stdout).unwrap(), GENESIS);
	assert_eq!(server.calls().len(), 5);
	for invalid in ["0xff", "-1", "4294967296"] {
		let mut args = base.to_vec();
		args.push(invalid);
		let result = cli.run(&args);
		assert_eq!(result.status.code(), Some(2));
		assert!(result.stdout.is_empty());
	}
	assert!(server.calls().is_empty());
}

#[test]
fn calculate_fee_accepts_one_hex_prefix_and_rejects_invalid_input_locally() {
	let cli = CliTest::new();
	let server = LocalServer::rpc(|method, params| {
		assert_eq!(method, "calculatenetworkfee");
		assert_eq!(params, &json!(["AP8B"]));
		json!({"networkfee":"12345"})
	});
	let run = |hex: &str| {
		cli.run(&["--network", &server.url, "blockchain", "calculate-fee", "--hex", hex])
	};
	for input in ["00ff01", "0x00ff01", "0X00FF01"] {
		let output = run(input);
		assert_success(&output);
		assert_output_contains(&output, "12345");
	}
	assert_eq!(server.calls().len(), 3);
	for input in ["0x0x00ff01", "0X0x00ff01", "0X", "", "123", "zz"] {
		let output = run(input);
		assert!(!output.status.success(), "{input}");
		assert!(output.stdout.is_empty());
		assert!(server.calls().is_empty(), "{input}");
	}
}

#[test]
fn raw_block_does_not_print_an_invalid_payload() {
	let cli = CliTest::new();
	let server = LocalServer::rpc(|_, _| json!("AQID"));
	let output = cli.run(&["--network", &server.url, "blockchain", "raw-block", "-i", "0"]);
	assert!(!output.status.success());
	assert!(output.stdout.is_empty());
	assert!(String::from_utf8_lossy(&output.stderr).contains("getblock"));
}

#[test]
fn event_query_preserves_log_positions_applies_filters_and_stops_at_the_limit() {
	use neo3::neo_types::{ScriptHash, ScriptHashExtension, StackItem};
	let cli = CliTest::new();
	let contract = "0x1122334455667788990011223344556677889900";
	let account = ScriptHash::from_low_u64_be(77);
	let address = account.to_address();
	let account_hex = format!("{account:#x}");
	let tx = "ab".repeat(32);
	let expected = tx.clone();
	let server = LocalServer::rpc(move |method, params| match method {
		"getblock" => {
			assert_eq!(params, &json!([42, 1]));
			json!({"index":42,"merkleroot":expected,"tx":[{"hash":expected}]})
		},
		"getapplicationlog" => {
			assert_eq!(params, &json!([expected]));
			let notification = |who: ScriptHash, name: &str, emitter: &str| {
				json!({
					"contract":emitter,"eventname":name,
					"state":StackItem::Array(vec![StackItem::ByteString(who.to_le_vec()),StackItem::Integer(123)])
				})
			};
			let execution = json!({"trigger":"Application","vmstate":"HALT","gasconsumed":"1",
				"notifications":[notification(account,"Vote",contract),
				notification(account,"Transfer",contract),
				notification(ScriptHash::zero(),"Transfer",contract),
				notification(account,"Transfer",&"aa".repeat(20))]});
			json!({"txid":expected,"executions":[execution,execution]})
		},
		_ => panic!("unexpected RPC {method}"),
	});
	for who in [&address, &account_hex] {
		let output = cli.run(&[
			"--network",
			&server.url,
			"--format",
			"json",
			"blockchain",
			"events",
			"--from",
			"42",
			"--to",
			"45",
			"--account",
			who,
			"--contract",
			contract,
			"--event",
			"Transfer",
			"--offset",
			"1",
			"--limit",
			"1",
			"--successful-only",
		]);
		assert_success(&output);
		let events: Vec<neo3::neo_contract::EventRecord> =
			serde_json::from_slice(&output.stdout).unwrap();
		assert_eq!(events.len(), 1);
		let record = &events[0];
		assert_eq!(record.position(), (tx.parse().unwrap(), 1, 1));
		assert!(record.log_successful);
		assert_eq!(record.event.block_index, 42);
		assert_eq!(record.event.event_name, "Transfer");
		assert_eq!(format!("{:#x}", record.event.contract), contract);
		assert_eq!(server.calls().len(), 2);
	}
	let output = cli.run(&[
		"--network",
		&server.url,
		"blockchain",
		"events",
		"--from",
		"42",
		"--account",
		&address,
	]);
	assert_success(&output);
	let records: Vec<neo3::neo_contract::EventRecord> =
		serde_json::from_slice(&output.stdout).unwrap();
	assert_eq!(records.len(), 6);
	assert_eq!(server.calls().len(), 2);
}

#[test]
fn event_query_handles_faults_and_never_publishes_a_partial_range() {
	let cli = CliTest::new();
	let contract = "0x1122334455667788990011223344556677889900";
	let server = LocalServer::rpc(move |method, params| match method {
		"getblock" => {
			json!({"index":params[0],"merkleroot":"ab".repeat(32),"tx":[{"hash":if params[0]==42 {"ab".repeat(32)} else {"cd".repeat(32)}}]})
		},
		"getapplicationlog" => {
			json!({"txid":params[0],"executions":[{"trigger":"Application","vmstate":"FAULT","gasconsumed":"1",
			"notifications":[{"contract":contract,"eventname":"Transfer","state":{"type":"Any"}}]}]})
		},
		_ => panic!("unexpected RPC {method}"),
	});
	let run = |extra: &[&str]| {
		let mut args = vec![
			"--network",
			&server.url,
			"blockchain",
			"events",
			"--contract",
			contract,
			"--from",
			"42",
		];
		args.extend(extra);
		cli.run(&args)
	};
	let output = run(&[]);
	assert_success(&output);
	let records: Vec<neo3::neo_contract::EventRecord> =
		serde_json::from_slice(&output.stdout).unwrap();
	assert_eq!(records.len(), 1);
	assert!(!records[0].log_successful);
	let output = run(&["--successful-only"]);
	assert_success(&output);
	assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[]");
	assert_eq!(server.calls().len(), 4);
	let output = run(&["--to", "43"]);
	assert!(!output.status.success());
	assert!(output.stdout.is_empty());
	assert!(String::from_utf8_lossy(&output.stderr).contains("Merkle root"));
	assert_eq!(server.calls().len(), 3);
}

#[test]
fn event_query_validates_bounds_and_filters_before_rpc() {
	let cli = CliTest::new();
	let server = LocalServer::rpc(|_, _| panic!("unexpected request"));
	let contract = "12".repeat(20);
	let run = |extra: &[&str]| {
		let mut args = vec!["--network", &server.url, "blockchain", "events", "--from", "7"];
		args.extend(extra);
		cli.run(&args)
	};
	for invalid in [
		&[][..],
		&["--contract", "0x12"],
		&["--account", "broken"],
		&["--contract", &contract, "--to", "6"],
		&["--contract", &contract, "--event", ""],
	] {
		let output = run(invalid);
		assert!(!output.status.success(), "{invalid:?}");
		assert!(output.stdout.is_empty());
	}
	let output = run(&["--contract", &contract, "--limit", "0"]);
	assert_success(&output);
	assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[]");
	assert!(server.calls().is_empty());
}

#[test]
fn execution_replay_filters_preserve_indexes_and_recorded_arguments() {
	let cli = CliTest::new();
	let block = "ab".repeat(32);
	let tx = "12".repeat(32);
	let id = format!("0x{tx}");
	let server = LocalServer::rpc(move |method, params| match method {
		"getblock" => json!({"index":7,"hash":block,"tx":[{"hash":tx}],"merkleroot":tx}),
		"getapplicationlog" if params == &json!([block]) => json!({"blockhash":block,"executions":[
			{"trigger":"OnPersist","vmstate":"HALT","gasconsumed":"0"},
			{"trigger":"PostPersist","vmstate":"HALT","gasconsumed":"0"}
		]}),
		"getapplicationlog" if params == &json!([tx]) => json!({"txid":tx,"executions":[
			{"trigger":"Application","vmstate":"HALT","gasconsumed":"1"},
			{"trigger":"Application","vmstate":"FAULT","gasconsumed":"2","exception":"failed",
				"invocations":[{"hash":"34".repeat(20),"method":"transfer","truncated":true,"argumentscount":4}]}
		]}),
		_ => panic!("unexpected RPC {method}"),
	});
	let run = |state: &str, container: &str| {
		cli.run(&[
			"--network",
			&server.url,
			"blockchain",
			"executions",
			"--identifier",
			"7",
			"--state",
			state,
			"--container",
			container,
		])
	};
	for (state, container) in [("break", id.as_str()), ("halt", "0x01")] {
		let invalid = run(state, container);
		assert!(!invalid.status.success());
		assert!(invalid.stdout.is_empty());
	}
	assert!(server.calls().is_empty());
	let output = run("fault", &id);
	assert_success(&output);
	let rows: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
	assert_eq!(rows.len(), 1);
	assert_eq!(rows[0]["execution_index"], 1);
	assert_eq!(rows[0]["container"], id);
	let exec = &rows[0]["execution"];
	assert_eq!(exec["exception"], "failed");
	assert_eq!(exec["vmstate"], "FAULT");
	assert_eq!(exec["invocations"][0]["argumentscount"], 4);
	assert_eq!(exec["invocations"][0]["truncated"], true);
	assert!(exec["invocations"][0].get("arguments").is_none());
	assert_eq!(server.calls().len(), 3);
}

#[test]
fn execution_replay_does_not_publish_partial_logs() {
	let cli = CliTest::new();
	let block = "ab".repeat(32);
	let tx = "12".repeat(32);
	let server = LocalServer::rpc(move |method, params| match method {
		"getblock" => json!({"index":7,"hash":block,"tx":[{"hash":tx}],"merkleroot":tx}),
		"getapplicationlog" if params == &json!([block]) => json!({"blockhash":block,"executions":[
			{"trigger":"OnPersist","vmstate":"HALT","gasconsumed":"0"},
			{"trigger":"PostPersist","vmstate":"HALT","gasconsumed":"0"}
		]}),
		"getapplicationlog" => json!({"txid":tx,"executions":[]}),
		_ => panic!("unexpected RPC {method}"),
	});
	let output =
		cli.run(&["--network", &server.url, "blockchain", "executions", "--identifier", "7"]);
	assert!(!output.status.success());
	assert!(output.stdout.is_empty());
	assert!(String::from_utf8_lossy(&output.stderr).contains("No executions"));
}

#[test]
fn block_notifications_match_native_and_application_logs() {
	let cli = CliTest::new();
	let block = format!("0x{}", "ab".repeat(32));
	let contract = format!("0x{}", "12".repeat(20));
	let expected = json!({"onpersist":[{"contract":contract,"eventname":"Transfer","container":block,"state":{"type":"Array","value":[]}}]});
	let response = expected.clone();
	let server = LocalServer::rpc(move |method, params| match method {
		"getblocknotifications" => {
			assert_eq!(params, &json!([42,{"contract":contract,"name":"Transfer"}]));
			response.clone()
		},
		"getblock" => {
			assert_eq!(params, &json!([42, 1]));
			json!({"index":42,"hash":block,"tx":[],"merkleroot":"00".repeat(32)})
		},
		"getapplicationlog" => {
			assert_eq!(params, &json!([&block[2..]]));
			json!({"blockhash":block,"executions":[
				{"trigger":"OnPersist","vmstate":"HALT","gasconsumed":"0","notifications":[
					{"contract":contract,"eventname":"Transfer","state":{"type":"Array","value":[]}}]},
				{"trigger":"PostPersist","vmstate":"HALT","gasconsumed":"0","notifications":[]}
			]})
		},
		_ => panic!("unexpected RPC {method}"),
	});
	let contract = "12".repeat(20);
	let mut args = vec![
		"--network",
		&server.url,
		"blockchain",
		"block-notifications",
		"--identifier",
		"42",
		"--contract",
		&contract,
		"--event",
		"Transfer",
	];
	for from_logs in [false, true] {
		if from_logs {
			args.push("--from-logs");
		}
		let output = cli.run(&args);
		assert_success(&output);
		assert_eq!(serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(), expected);
	}
	assert_eq!(server.calls().len(), 3);
}

#[test]
fn block_notifications_http_fallback_and_block_log_identity() {
	let cli = CliTest::new();
	let hash = "ab".repeat(32);
	let server = LocalServer::new(move |_, body| {
		let req: serde_json::Value = serde_json::from_slice(body).unwrap();
		let id = &req["id"];
		let result = match req["method"].as_str().unwrap() {
			"getblocknotifications" => {
				let code = if req["params"][0] == 7 { -32601 } else { -32602 };
				return json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":"Unsupported request"}}).to_string();
			},
			"getblock" => {
				assert_eq!(req["params"], json!([7, 1]));
				json!({"index":7,"hash":hash,"tx":[],"merkleroot":"00".repeat(32)})
			},
			"getapplicationlog" => {
				assert_eq!(req["params"], json!([hash]));
				json!({"blockhash":hash,"executions":[
					{"trigger":"OnPersist","vmstate":"HALT","gasconsumed":"0","notifications":null},
					{"trigger":"PostPersist","vmstate":"HALT","gasconsumed":"0","notifications":[]}
				]})
			},
			other => panic!("unexpected method {other}"),
		};
		json!({"jsonrpc":"2.0","id":id,"result":result}).to_string()
	});
	let query = |id: &str| {
		cli.run(&[
			"--network",
			&server.url,
			"blockchain",
			"block-notifications",
			"--identifier",
			id,
		])
	};
	let output = query("7");
	assert_success(&output);
	assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "{}");
	assert_eq!(server.calls().len(), 3);
	let invalid = query("8");
	assert!(!invalid.status.success());
	assert!(invalid.stdout.is_empty());
	assert_eq!(server.calls().len(), 1);
	let hash = format!("0x{}", "ab".repeat(32));
	let mut args = vec!["--network", &server.url, "blockchain", "app-log", "--hash", &hash];
	let wrong_mode = cli.run(&args);
	assert!(!wrong_mode.status.success());
	assert!(wrong_mode.stdout.is_empty());
	args.push("--block");
	let output = cli.run(&args);
	assert_success(&output);
	let log: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
	assert_eq!(log["blockhash"], hash);
	assert_eq!(log["executions"][1]["trigger"], "PostPersist");
}

#[test]
fn block_notifications_reject_bad_inputs_before_rpc() {
	let cli = CliTest::new();
	let server = LocalServer::rpc(|_, _| panic!("unexpected request"));
	for (id, name) in
		[("0x01", "Transfer"), ("42", ""), ("42", "123456789012345678901234567890123")]
	{
		let output = cli.run(&[
			"--network",
			&server.url,
			"blockchain",
			"block-notifications",
			"--identifier",
			id,
			"--event",
			name,
		]);
		assert!(!output.status.success());
		assert!(output.stdout.is_empty());
	}
	assert!(server.calls().is_empty());
}

#[test]
fn native_subscription_waits_for_confirmation_streams_json_and_unsubscribes() {
	use std::{net::TcpListener, time::Duration};
	use tungstenite::Message;

	let cli = CliTest::new();
	let invalid_config = cli.create_temp_file("{ invalid config");
	let contract = "0x1122334455667788990011223344556677889900";
	let hash = format!("0x{}", "12".repeat(32));
	for missed in [false, true] {
		let listener = TcpListener::bind("127.0.0.1:0").unwrap();
		let url = format!("ws://{}/ws", listener.local_addr().unwrap());
		let container = hash.clone();
		let server = std::thread::spawn(move || {
			let (stream, _) = listener.accept().unwrap();
			stream.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
			let mut socket = tungstenite::accept(stream).unwrap();
			let received = |msg: Message| {
				serde_json::from_str::<serde_json::Value>(msg.to_text().unwrap()).unwrap()
			};
			let text = |value: serde_json::Value| Message::Text(value.to_string().into());
			assert_eq!(
				received(socket.read().unwrap()),
				json!({"jsonrpc":"2.0","id":1,"method":"subscribe",
				"params":["notification_from_execution",{"contract":contract,"name":"Transfer"}]})
			);
			socket.send(text(json!({"jsonrpc":"2.0","id":1,"result":"node-id"}))).unwrap();
			if missed {
				socket
					.send(text(json!({"jsonrpc":"2.0","method":"event_missed","params":[]})))
					.unwrap();
				return;
			}
			socket.send(text(json!({"jsonrpc":"2.0","method":"notification_from_execution","params":[{
				"contract":contract,"container":container,"eventname":"Transfer","state":{"type":"Array","value":[]}
			}]}))).unwrap();
			assert_eq!(
				received(socket.read().unwrap()),
				json!({"jsonrpc":"2.0","id":2,"method":"unsubscribe","params":["node-id"]})
			);
			socket.send(text(json!({"jsonrpc":"2.0","id":2,"result":true}))).unwrap();
			assert!(matches!(socket.read().unwrap(), Message::Close(_)));
		});
		let output = cli.run(&[
			"--config",
			invalid_config.to_str().unwrap(),
			"blockchain",
			"subscribe",
			"--url",
			&url,
			"--contract",
			contract,
			"--event",
			"Transfer",
			"--count",
			"1",
			"--duration",
			"4",
		]);
		if missed {
			assert!(!output.status.success());
			assert!(output.stdout.is_empty());
			assert!(
				String::from_utf8_lossy(&output.stderr).contains("missed events"),
				"{output:?}"
			);
		} else {
			assert_success(&output);
			let line = String::from_utf8(output.stdout).unwrap();
			assert_eq!(line.lines().count(), 1);
			let event: serde_json::Value = serde_json::from_str(&line).unwrap();
			assert_eq!(
				event,
				json!({"type":"notification","container":hash,"contract":contract,
				"event_name":"Transfer","state":{"type":"Array","value":[]}})
			);
		}
		server.join().unwrap();
	}
}

// Help is handled by clap before configuring a wallet or making RPC calls.
#[test]
fn blockchain_subcommands_are_recognized_offline() {
	let cli = CliTest::new();
	for (args, expected) in [
		(vec!["network", "status", "--help"], "network status"),
		(vec!["network", "block", "--help"], "--height"),
		(vec!["network", "block", "--index", "0", "--help"], "--index"),
		(
			vec![
				"blockchain",
				"show-block",
				"--identifier",
				"0x0000000000000000000000000000000000000000000000000000000000000000",
				"--help",
			],
			"--identifier",
		),
		(vec!["de-fi", "token", "NEO", "--help"], "CONTRACT"),
	] {
		let output = cli.run(&args);
		assert_success(&output);
		assert_output_contains(&output, expected);
	}
}

#[test]
fn invalid_block_index_fails_argument_parsing() {
	let cli = CliTest::new();
	let output = cli.run(&["network", "block", "--index", "not-a-height"]);
	assert_eq!(output.status.code(), Some(2));
	assert!(String::from_utf8_lossy(&output.stderr).contains("not-a-height"));
}
