use super::utils::{CliTest, LocalServer, assert_output_contains, assert_success};
use serde_json::{Value, json};
use std::fs;

fn node(magic: u32) -> LocalServer {
	LocalServer::rpc(move |method, _| match method {
		"getversion" => {
			let mut version = neo3::neo_clients::node_version_json();
			version["protocol"]["network"] = magic.into();
			version
		},
		"getblockcount" => json!(12001),
		"getconnectioncount" => json!(8),
		method => panic!("unexpected RPC method {method}"),
	})
}

#[test]
fn network_profiles_are_verified_saved_and_reloaded() {
	let cli = CliTest::new();
	let server = node(998877);
	let url = format!("{}/Mixed/Case", server.url);
	let path = cli.temp_dir.path().join("profiles/office.json");
	let run = |args: &[&str]| {
		let mut full = vec!["--config", path.to_str().unwrap()];
		full.extend_from_slice(args);
		cli.run(&full)
	};
	let read = || {
		let output = run(&["--format", "json", "config"]);
		assert_success(&output);
		serde_json::from_slice::<Value>(&output.stdout).unwrap()
	};
	assert_eq!(read(), Value::Null);
	assert_success(&run(&["init"]));
	let original = fs::read(&path).unwrap();
	let mismatch = run(&["network", "add", "--name", "Office", "--url", &url, "--chain-id", "42"]);
	assert!(!mismatch.status.success());
	assert!(String::from_utf8_lossy(&mismatch.stderr).contains("998877"));
	assert_eq!(fs::read(&path).unwrap(), original);
	assert_success(&run(&["network", "add", "--name", "Office", "--url", &url]));
	assert_eq!(server.take().0, "/Mixed/Case");
	assert_eq!(server.take().0, "/Mixed/Case");
	assert_eq!(
		read()["networks"].as_array().unwrap().last().unwrap(),
		&json!({"name":"Office","network_type":"custom","rpc_url":url,"chain_id":998877})
	);
	assert_success(&run(&["network", "set-default", "--name", "office"]));
	assert_eq!(read()["default_network"], "Office");
	let saved = fs::read(&path).unwrap();
	for args in [
		vec!["network", "add", "--name", "OFFICE", "--url", &url, "--offline"],
		vec!["network", "add", "--name", "typo", "--url", "ftp://localhost", "--offline"],
		vec![
			"network",
			"add",
			"--name",
			"typo",
			"--url",
			&url,
			"--network-type",
			"testnet",
			"--chain-id",
			"42",
			"--offline",
		],
		vec!["--network", "local", "network", "remove", "--name", "office", "--yes"],
		vec!["network", "set-default", "--name", "Unknown"],
	] {
		assert!(!run(&args).status.success(), "{args:?}");
		assert_eq!(fs::read(&path).unwrap(), saved);
	}
	for args in [
		vec!["network", "status"],
		vec!["network", "ping"],
		vec!["network", "connect", "--network", "Office"],
	] {
		let output = run(&args);
		assert_success(&output);
		assert_output_contains(&output, "12000");
		assert_output_contains(&output, "Office");
	}
	assert_eq!(fs::read(&path).unwrap(), saved);
	assert_success(&run(&["network", "set-default", "--name", "local"]));
	assert_success(&run(&["network", "remove", "--name", "office", "--yes"]));
	assert_eq!(read()["networks"].as_array().unwrap().len(), 4);
	assert!(!cli.temp_dir.path().join(".neo-cli").exists());
}

#[test]
fn offline_profiles_can_repair_a_missing_default_and_detect_changed_nodes() {
	let cli = CliTest::new();
	let path =
		cli.create_temp_file(r#"{"networks":[],"default_network":"absent","extra":{"keep":42}}"#);
	let run = |args: &[&str]| {
		let mut full = vec!["--config", path.to_str().unwrap(), "network"];
		full.extend_from_slice(args);
		cli.run(&full)
	};
	let server = node(7777);
	assert_success(&run(&["set-default", "--name", "local"]));
	assert_success(&run(&[
		"add",
		"--name",
		"Lab",
		"--url",
		&server.url,
		"--offline",
		"--network-type",
		"testnet",
	]));
	assert!(server.requests.try_recv().is_err());
	assert_success(&run(&["set-default", "--name", "Lab"]));
	let data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
	assert_eq!(data["extra"]["keep"], 42);
	assert_eq!(
		data["networks"].as_array().unwrap().last().unwrap()["chain_id"],
		neo3::neo_config::NeoConstants::MAGIC_NUMBER_TESTNET
	);
	for args in [vec!["status"], vec!["ping"], vec!["connect", "--network", "Lab"]] {
		let output = run(&args);
		assert!(!output.status.success());
		assert!(String::from_utf8_lossy(&output.stderr).contains("reported 7777"), "{output:?}");
	}
}

#[test]
fn network_config_roundtrips_local_and_overrides_without_changing_the_file() {
	let cli = CliTest::new();
	let path = cli.temp_dir.path().join("networks.json");
	let path = path.to_str().unwrap();
	let run = |args: &[&str]| {
		let output = std::process::Command::new(env!("CARGO_BIN_EXE_neo-cli"))
			.env_remove("HOME")
			.args(["--config", path])
			.args(args)
			.output()
			.unwrap();
		assert_success(&output);
		String::from_utf8(output.stdout).unwrap()
	};
	run(&["init", "--network", "local"]);
	let persisted = std::fs::read(path).unwrap();
	for (args, expected) in [
		(vec!["network", "list"], "http://localhost:10332"),
		(vec!["--network", "testnet", "network", "list"], "https://testnet1.neo.coz.io:443"),
		(vec!["network", "list"], "http://localhost:10332"),
	] {
		let output = run(&args);
		let current: Vec<_> = output.lines().filter(|row| row.contains("Current")).collect();
		assert_eq!(current.len(), 1, "{output}");
		assert!(current[0].contains(expected), "{output}");
	}
	assert_eq!(std::fs::read(path).unwrap(), persisted);
}

#[test]
fn network_config_never_silently_falls_back_to_mainnet() {
	let cli = CliTest::new();
	let path=cli.create_temp_file(r#"{"networks":[{"name":"mainnet","rpc_url":"https://example.org"}],"default_network":"local","wallet_path":null}"#);
	let list = || cli.run(&["--config", path.to_str().unwrap(), "network", "list"]);
	let output = list();
	assert_success(&output);
	assert!(
		String::from_utf8_lossy(&output.stdout)
			.lines()
			.any(|row| row.contains("Current") && row.contains("localhost:10332"))
	);
	let data = std::fs::read_to_string(&path).unwrap().replace("local", "nonexistent");
	std::fs::write(&path, data).unwrap();
	let output = list();
	assert!(!output.status.success());
	assert!(String::from_utf8_lossy(&output.stderr).contains("Unknown network"));
}
