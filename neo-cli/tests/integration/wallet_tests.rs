use super::utils::{CliTest, assert_output_contains, assert_success};

const TEST_WALLET_PASSWORD: &str = "password123";

#[test]
fn test_wallet_create() {
	let cli = CliTest::new();

	// Create wallet
	let wallet_path = cli.temp_dir.path().join("test-wallet.json").to_string_lossy().to_string();
	let output =
		cli.run(&["wallet", "create", "--path", &wallet_path, "--password", TEST_WALLET_PASSWORD]);

	assert_success(&output);
	assert_output_contains(&output, "Creating");

	// Verify file exists
	assert!(std::path::Path::new(&wallet_path).exists());
}

#[test]
fn test_wallet_open_and_close() {
	let cli = CliTest::new();

	// Create wallet first
	let wallet_path = cli.temp_dir.path().join("test-wallet.json").to_string_lossy().to_string();
	let create_output =
		cli.run(&["wallet", "create", "--path", &wallet_path, "--password", TEST_WALLET_PASSWORD]);
	assert_success(&create_output);

	// Test open wallet
	let open_output =
		cli.run(&["wallet", "open", "--path", &wallet_path, "--password", TEST_WALLET_PASSWORD]);
	assert_success(&open_output);
	assert_output_contains(&open_output, "Opened Successfully");

	// Test close wallet (Note: wallet state doesn't persist between CLI invocations)
	let close_output = cli.run(&["wallet", "close"]);
	assert_success(&close_output);
	// Since each CLI run is a separate process, there's no wallet to close
	assert_output_contains(&close_output, "No wallet");
}

#[test]
fn wallet_edits_persist_across_processes_and_preserve_the_default() {
	use neo3::neo_wallets::{Wallet, WalletTrait};
	let cli = CliTest::new();
	let path = cli.temp_dir.path().join("multi.json");
	let mut wallet = Wallet::try_new().unwrap();
	wallet.set_scrypt_params(neo3::ScryptParamsDef { log_n: 10, r: 8, p: 1 });
	wallet.encrypt_accounts(TEST_WALLET_PASSWORD).unwrap();
	wallet.save_to_file(path.clone()).unwrap();
	let original = std::fs::read(&path).unwrap();
	let file = path.to_str().unwrap();
	let run = |args: &[&str]| {
		let mut full = vec!["wallet", "--file", file, "--password", TEST_WALLET_PASSWORD];
		full.extend_from_slice(args);
		cli.run(&full)
	};
	assert!(!run(&["create-address", "--count", "0"]).status.success());
	assert_eq!(std::fs::read(&path).unwrap(), original);
	let output = run(&["create-address", "--count", "1", "--label", "Secondary"]);
	assert_success(&output);
	assert_output_contains(&output, "Created 1 address");
	let saved = Wallet::load_from_file(&path).unwrap();
	assert_eq!(saved.get_accounts().len(), 2);
	assert_eq!(
		saved.default_account().unwrap().get_address(),
		wallet.default_account().unwrap().get_address()
	);
	let address = saved.get_accounts()[1].get_address();
	let output = cli.run(&["wallet", "--file", file, "list"]);
	assert_success(&output);
	assert_output_contains(&output, &address);
	assert_output_contains(&output, "Secondary");
	assert_success(&run(&["set-default", "--address", &address]));
	let saved = Wallet::load_from_file(&path).unwrap();
	assert_eq!(saved.default_account().unwrap().get_address(), address);
	assert_eq!(saved.get_accounts()[0].get_address(), address);
	let output = run(&["sign-message", "--message", "temporary fixture"]);
	assert_success(&output);
	assert_output_contains(&output, &address);
	assert_output_contains(&output, "Signature");
	let signed = cli.run(&[
		"wallet",
		"--file",
		file,
		"sign-message",
		"--message",
		"another fixture",
		"--password",
		TEST_WALLET_PASSWORD,
	]);
	assert_success(&signed);
	assert_output_contains(&signed, &address);
	assert_output_contains(&signed, "Signature");
	assert!(!cli.temp_dir.path().join(".neo-cli").exists());
}

#[test]
fn test_wallet_list_address() {
	let cli = CliTest::new();

	// Create wallet
	let wallet_path = cli.temp_dir.path().join("test-wallet.json").to_string_lossy().to_string();
	cli.run(&["wallet", "create", "--path", &wallet_path, "--password", TEST_WALLET_PASSWORD]);

	// Note: Each CLI run is a separate process, so wallet state doesn't persist
	// The list command will show no wallet is open
	let output = cli.run(&["wallet", "list"]);

	// The command will fail because no wallet is open
	// This is expected behavior for a CLI where each invocation is stateless
	assert!(!output.status.success());
	// Check stderr for error message
	let stderr = String::from_utf8_lossy(&output.stderr);
	assert!(
		stderr.contains("No wallet open"),
		"Expected error message 'No wallet open', got: {stderr}"
	);
}

#[test]
fn balance_uses_the_selected_watch_only_wallet_without_a_password() {
	use super::utils::LocalServer;
	use serde_json::json;
	let cli = CliTest::new();
	let address = "NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP";
	let file = cli.create_temp_file(
		&json!({
			"name":"Monitor","version":"1.0","scrypt":{"n":16384,"r":8,"p":8},
			"accounts":[{"address":address,"label":"Monitor","isDefault":true,"lock":false}]
		})
		.to_string(),
	);
	let broken = cli.create_temp_file("invalid JSON");
	let path = file.to_str().unwrap();
	for action in ["list", "info"] {
		let result =
			cli.run(&["--config", broken.to_str().unwrap(), "wallet", "--file", path, action]);
		assert_success(&result);
		assert_output_contains(&result, if action == "list" { address } else { "Monitor" });
	}
	let result =
		cli.run(&["--config", broken.to_str().unwrap(), "wallet", "--file", path, "balance"]);
	assert!(!result.status.success());
	assert_eq!(std::fs::read_to_string(broken).unwrap(), "invalid JSON");
	let original = std::fs::read(&file).unwrap();
	let server = LocalServer::rpc(move |method, args| {
		assert_eq!(method, "getnep17balances");
		assert_eq!(args, &json!([address]));
		json!({"address":address,"balance":[{"assethash":"0xd2a4cff31913016155e38e474a2c06d08be276cf","symbol":"GAS","decimals":8,"amount":"123000001","lastupdatedblock":42}]})
	});
	let output = cli.run(&["wallet", "--file", path, "list"]);
	assert_success(&output);
	assert_output_contains(&output, "Watch-only");
	let output =
		cli.run(&["--network", &server.url, "wallet", "--file", path, "balance", "--token", "GAS"]);
	assert_success(&output);
	assert_output_contains(&output, "1.23000001");
	assert_output_contains(&output, address);
	assert_eq!(server.calls().len(), 1);
	assert_eq!(std::fs::read(&file).unwrap(), original);
}
