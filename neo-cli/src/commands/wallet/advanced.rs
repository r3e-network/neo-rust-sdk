use super::CliState;
use crate::{
	errors::CliError,
	utils_core::{create_table, print_info, print_section_header, print_success, print_warning},
};
use bip39::Language;
use comfy_table::{Cell, Color};
use neo3::NeoVMStateType;
use neo3::sdk::transaction_simulator::{StateChanges, TransactionSimulator};
use std::path::PathBuf;

pub(super) async fn handle_hd_wallet(
	create: bool,
	mnemonic: Option<String>,
	accounts: u32,
	derivation_path: Option<String>,
	save_path: Option<PathBuf>,
	_state: &mut CliState,
) -> Result<(), CliError> {
	print_section_header("HD Wallet Management");

	// Import HD wallet functionality from the SDK
	use neo3::sdk::hd_wallet::HDWallet;

	let mut hd_wallet = if create {
		print_info("🔑 Creating new HD wallet with BIP-39 mnemonic...");

		// Create new HD wallet
		let wallet = HDWallet::generate(24, None)
			.map_err(|e| CliError::WalletOperation(format!("Failed to create HD wallet: {}", e)))?;

		print_success(&format!("✅ HD Wallet created successfully!"));
		print_warning("⚠️ IMPORTANT: Save your mnemonic phrase securely!");
		println!();
		println!("Mnemonic phrase (24 words):");
		println!("{}", "━".repeat(60));
		println!("{}", wallet.mnemonic_phrase());
		println!("{}", "━".repeat(60));
		println!();

		wallet
	} else if let Some(phrase) = mnemonic {
		print_info("📥 Restoring HD wallet from mnemonic phrase...");

		HDWallet::from_phrase(&phrase, None, Language::English)
			.map_err(|e| CliError::WalletOperation(format!("Failed to restore HD wallet: {}", e)))?
	} else {
		return Err(CliError::WalletOperation(
			"Please specify --create or provide --mnemonic phrase".to_string(),
		));
	};

	// Derive accounts
	print_info(&format!("🔄 Deriving {} account(s)...", accounts));
	let mut table = create_table();

	for i in 0..accounts {
		let path = derivation_path.clone().unwrap_or_else(|| format!("m/44'/888'/0'/0/{}", i));
		match hd_wallet.derive_account(&path) {
			Ok(account) => {
				let pk_str = account
					.get_public_key()
					.map(|pk| pk.to_string())
					.unwrap_or_else(|| "n/a".to_string());
				table.add_row(vec![
					Cell::new(i),
					Cell::new(account.get_address()),
					Cell::new(format!("{}...", &pk_str[..pk_str.len().min(8)])),
				]);
			},
			Err(e) => {
				print_warning(&format!("Failed to derive account {}: {}", i, e));
			},
		}
	}

	println!("{}", table);

	// Save if requested
	if let Some(save_path) = save_path {
		print_info(&format!("💾 Saving HD wallet to {}...", save_path.display()));

		let wallet_data = serde_json::json!({
			"type": "HD",
			"mnemonic": hd_wallet.mnemonic_phrase(),
			"accounts": accounts,
			"derivation_path": derivation_path.unwrap_or_else(|| "m/44'/888'/0'/0/0".to_string()),
		});

		std::fs::write(&save_path, serde_json::to_string_pretty(&wallet_data)?)
			.map_err(|e| CliError::FileSystem(format!("Failed to save wallet: {}", e)))?;

		print_success(&format!("✅ HD wallet saved to {}", save_path.display()));
	}

	Ok(())
}

// WebSocket subscription implementation
pub(super) async fn handle_websocket_subscribe(
	url: Option<String>,
	events: Vec<String>,
	contract: Option<String>,
	state: &mut CliState,
) -> Result<(), CliError> {
	print_section_header("WebSocket Event Subscription");

	use neo3::sdk::websocket::{SubscriptionType, WebSocketClient};

	let ws_url = match url {
		Some(url) => url,
		None => {
			let network = state.current_network.as_ref().ok_or(CliError::NoRpcClient)?;
			crate::commands::events::ws_endpoint(&network.rpc_url, false)?
		},
	};
	let contract = contract
		.as_deref()
		.map(|value| crate::commands::parse_h160(value, "contract hash"))
		.transpose()?;
	print_info("Connecting to the WebSocket gateway");

	let mut client = WebSocketClient::new(&ws_url)
		.await
		.map_err(|e| CliError::Network(format!("Failed to connect to WebSocket: {}", e)))?;
	client
		.connect()
		.await
		.map_err(|e| CliError::Network(format!("WS connect error: {}", e)))?;

	// Subscribe to requested events
	if events.is_empty() || events.iter().any(|event| event == "block") {
		client
			.subscribe(SubscriptionType::NewBlocks)
			.await
			.map_err(|e| CliError::Network(format!("Failed to subscribe to blocks: {}", e)))?;
		print_success("Requested block events");
	}

	if events.iter().any(|event| event == "transaction") {
		client.subscribe(SubscriptionType::NewTransactions).await.map_err(|e| {
			CliError::Network(format!("Failed to subscribe to transactions: {}", e))
		})?;
		print_success("Requested transaction events");
	}

	if contract.is_some() || events.iter().any(|event| event == "notification") {
		client
			.subscribe(SubscriptionType::Notifications { contract, name: None })
			.await
			.map_err(|e| CliError::Network(format!("Failed to subscribe to notifications: {e}")))?;
		print_success("Requested execution notifications");
	}

	print_info("📡 Listening for events (press Ctrl+C to stop)...");
	println!();

	// Listen for events
	if let Some(mut rx) = client.take_event_receiver() {
		while let Some((event_type, data)) = rx.recv().await {
			if let neo3::sdk::websocket::EventData::Disconnected { reason } = data {
				return Err(CliError::Network(reason));
			}
			println!("📨 Event {:?}: {}", event_type, serde_json::to_string(&data)?);
		}
	}

	Ok(())
}

// Transaction simulation implementation
pub(super) async fn handle_transaction_simulation(
	script: String,
	signers: Vec<String>,
	detailed: bool,
	state: &mut CliState,
) -> Result<(), CliError> {
	print_section_header("Transaction Simulation");

	use neo3::neo_builder::{Signer, TransactionSigner, WitnessScope};
	use neo3::neo_types::{AddressExtension, ScriptHashExtension};

	if signers.is_empty() {
		return Err(CliError::InvalidInput(
			"At least one --signers <address> is required: the fee is the one the node quotes for the given signers".to_string(),
		));
	}

	// Each signer is an account that witnesses the transaction with a
	// CalledByEntry scope, the scope a wallet uses for a plain transfer.
	let signers = signers
		.iter()
		.map(|address| {
			let hash = address.address_to_script_hash().map_err(|e| {
				CliError::InvalidInput(format!("Invalid signer address {address}: {e}"))
			})?;
			TransactionSigner::new(hash, WitnessScope::CALLED_BY_ENTRY)
				.map(Signer::TransactionSigner)
				.map_err(|e| CliError::InvalidInput(format!("Invalid signer scope: {e}")))
		})
		.collect::<Result<Vec<_>, _>>()?;

	let rpc_client = state.get_rpc_client()?;

	// Create simulator
	let mut simulator = TransactionSimulator::new(std::sync::Arc::new(rpc_client.clone()));

	/// Format a GAS amount in base units (1e-8 GAS) as a decimal string.
	fn gas(base_units: u64) -> String {
		neo3::sdk::DecimalAmount::try_from_raw(base_units.to_string(), 8)
			.map(|amount| amount.to_fixed_string())
			.unwrap_or_else(|_| base_units.to_string())
	}

	/// Print the transfers, balance changes and storage entries the execution
	/// would cause.
	fn print_state_changes(changes: &StateChanges) {
		println!("\n  Token transfers");
		if changes.transfers.is_empty() {
			println!("    none");
		}
		for transfer in &changes.transfers {
			println!(
				"    {} {} {} -> {}",
				transfer.symbol, transfer.amount, transfer.from, transfer.to
			);
		}

		println!("  Balance changes (base units)");
		if changes.balances.is_empty() {
			println!("    none");
		}
		for (address, balances) in &changes.balances {
			for (token, delta) in balances {
				println!("    {}: {} {}", address, delta, token.to_hex());
			}
		}

		println!("  Storage changes: {}", changes.storage.len());
		for (contract, calls) in &changes.invoked_contracts {
			println!("  Contract {} entered {} time(s)", contract.to_hex(), calls);
		}
	}

	// Parse script (hex or base64)
	let script_bytes = if script.starts_with("0x") {
		hex::decode(&script[2..])
			.map_err(|e| CliError::InvalidInput(format!("Invalid hex script: {}", e)))?
	} else {
		use base64::{Engine as _, engine::general_purpose::STANDARD};
		STANDARD
			.decode(script.as_bytes())
			.map_err(|e| CliError::InvalidInput(format!("Invalid base64 script: {}", e)))?
	};

	print_info("🔍 Simulating transaction...");

	// Run simulation
	match simulator.simulate_transaction(&script_bytes, signers).await {
		Ok(result) => {
			print_success("✅ Simulation completed successfully!");
			println!();

			// Display results
			let mut table = create_table();

			table.add_row(vec![
				Cell::new("Execution State"),
				Cell::new(if result.vm_state == NeoVMStateType::Halt {
					"SUCCESS"
				} else {
					"FAILED"
				})
				.fg(if result.vm_state == NeoVMStateType::Halt {
					Color::Green
				} else {
					Color::Red
				}),
			]);

			table.add_row(vec![
				Cell::new("GAS Consumed"),
				Cell::new(format!("{} GAS", gas(result.gas_consumed))),
			]);

			table.add_row(vec![
				Cell::new("System Fee"),
				Cell::new(format!("{} GAS", gas(result.system_fee))),
			]);

			// A faulted script has no quotable network fee: the transaction
			// cannot be sent, so nothing is printed in its place.
			if let Some(network_fee) = result.network_fee {
				table.add_row(vec![
					Cell::new("Network Fee"),
					Cell::new(format!("{} GAS", gas(network_fee))),
				]);
				table.add_row(vec![
					Cell::new("Total Fee"),
					Cell::new(format!("{} GAS", gas(network_fee + result.system_fee))),
				]);
			} else {
				table.add_row(vec![
					Cell::new("Network Fee"),
					Cell::new("not quotable: the script faulted"),
				]);
			}

			if !result.notifications.is_empty() {
				table.add_row(vec![
					Cell::new("Notifications"),
					Cell::new(format!("{} events", result.notifications.len())),
				]);
			}

			println!("{}", table);

			if let Some(exception) = &result.exception {
				println!("  Exception: {}", exception);
			}
			for warning in &result.warnings {
				println!("  [{:?}] {}", warning.level, warning.message);
				if let Some(suggestion) = &warning.suggestion {
					println!("    -> {}", suggestion);
				}
			}

			if detailed {
				print_state_changes(&result.state_changes);
			}
			// Detailed notifications are already printed above
		},
		Err(e) => {
			print_warning(&format!("❌ Simulation failed: {}", e));
			return Err(CliError::WalletOperation(format!("Transaction simulation failed: {}", e)));
		},
	}

	Ok(())
}
