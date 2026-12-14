use super::CliState;
use crate::{
	errors::CliError,
	utils_core::{
		create_table, print_info, print_section_header, print_success, print_warning,
		prompt_password, prompt_yes_no, status_indicator,
	},
};
use comfy_table::{Cell, Color};
use neo3::{
	neo_clients::APITrait,
	neo_crypto::{KeyPairExt, Secp256r1PublicKey},
	neo_protocol::{Account, AccountTrait},
	neo_types::AddressExtension,
	neo_wallets::WalletTrait,
};
use std::path::PathBuf;

pub(super) async fn handle_list_addresses(state: &CliState) -> Result<(), CliError> {
	let wallet = state.wallet.as_ref().ok_or_else(|| {
		CliError::Wallet(
			"No wallet open. Use wallet --file PATH before the subcommand.".to_string(),
		)
	})?;

	print_section_header("Wallet Addresses");

	if wallet.accounts.is_empty() {
		print_warning("No addresses found in wallet");
		print_info("💡 Use 'neo-cli wallet create-address' to create an address");
		return Ok(());
	}

	let mut table = create_table();
	table.set_header(vec![
		Cell::new("#").fg(Color::Cyan),
		Cell::new("Address").fg(Color::Cyan),
		Cell::new("Label").fg(Color::Cyan),
		Cell::new("Default").fg(Color::Cyan),
		Cell::new("Status").fg(Color::Cyan),
	]);

	let accounts = wallet.get_accounts();

	for (index, account) in accounts.iter().enumerate() {
		let label = account.label.clone().unwrap_or_else(|| "-".to_string());
		let default_mark = if account.is_default { "Yes" } else { "" };
		let status = if account.encrypted_private_key().is_some() {
			format!("{} Encrypted", status_indicator("success"))
		} else {
			if account.key_pair().is_some() {
				format!("{} Unencrypted", status_indicator("warning"))
			} else {
				"Watch-only".into()
			}
		};
		table.add_row(vec![
			Cell::new((index + 1).to_string()).fg(Color::Yellow),
			Cell::new(account.get_address()).fg(Color::Green),
			Cell::new(label).fg(Color::Blue),
			Cell::new(default_mark).fg(Color::Cyan),
			Cell::new(status).fg(Color::Green),
		]);
	}

	println!("{table}");
	print_info(&format!("Total addresses: {}", wallet.accounts.len()));

	Ok(())
}

/// Show detailed wallet information
pub(super) async fn handle_wallet_info(state: &CliState) -> Result<(), CliError> {
	let wallet = state.wallet.as_ref().ok_or_else(|| {
		CliError::Wallet(
			"No wallet open. Use wallet --file PATH before the subcommand.".to_string(),
		)
	})?;

	print_section_header("Wallet Information");

	let mut table = create_table();
	table.add_row(vec![
		Cell::new("File Path").fg(Color::Cyan),
		Cell::new(
			state
				.wallet_path
				.as_ref()
				.map(|p| p.display().to_string())
				.unwrap_or_else(|| "Not saved".to_string()),
		)
		.fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Total Accounts").fg(Color::Cyan),
		Cell::new(wallet.accounts.len().to_string()).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Wallet Name").fg(Color::Cyan),
		Cell::new(wallet.name()).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Version").fg(Color::Cyan),
		Cell::new(wallet.version()).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Status").fg(Color::Cyan),
		Cell::new(format!("{} Open", status_indicator("success"))).fg(Color::Green),
	]);

	println!("{table}");

	Ok(())
}

pub(super) async fn handle_create_address(
	count: u16,
	label: Option<String>,
	state: &mut CliState,
) -> Result<(), CliError> {
	let wallet = state.wallet.as_mut().ok_or_else(|| {
		CliError::WalletNotLoaded(
			"No wallet open. Use 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;
	let wallet_path = state.wallet_path.clone().ok_or_else(|| {
		CliError::Config(
			"Wallet path unknown. Specify 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;

	let password = match state.wallet_password.clone() {
		Some(pwd) => pwd,
		None => prompt_password("Enter wallet password")?,
	};

	print_section_header("Creating Address");

	let mut created_addresses = Vec::new();
	for _ in 0..count {
		let (script_hash, address) = {
			let account = wallet
				.create_account()
				.map_err(|e| CliError::WalletOperation(format!("Failed to create account: {e}")))?;
			(account.get_script_hash(), account.get_address())
		};

		if let Some(label) = label.as_ref()
			&& let Some(acc) = wallet.accounts.get_mut(&script_hash)
		{
			acc.label = Some(label.clone());
		}

		created_addresses.push(address);
	}

	// Ensure all private keys are encrypted before saving.
	wallet
		.encrypt_accounts(&password)
		.map_err(|e| CliError::WalletOperation(format!("Failed to encrypt wallet: {e}")))?;
	wallet
		.save_to_file(wallet_path)
		.map_err(|e| CliError::WalletOperation(format!("Failed to save wallet: {e}")))?;

	state.wallet_password = Some(password);

	let mut table = create_table();
	table.set_header(vec![Cell::new("#").fg(Color::Cyan), Cell::new("Address").fg(Color::Cyan)]);
	for (i, addr) in created_addresses.iter().enumerate() {
		table.add_row(vec![Cell::new((i + 1).to_string()).fg(Color::Yellow), Cell::new(addr)]);
	}
	println!("{table}");

	print_success(&format!("✅ Created {} address(es)", created_addresses.len()));
	Ok(())
}

pub(super) async fn handle_import_key(
	wif_or_file: String,
	label: Option<String>,
	state: &mut CliState,
) -> Result<(), CliError> {
	let wallet = state.wallet.as_mut().ok_or_else(|| {
		CliError::WalletNotLoaded(
			"No wallet open. Use 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;
	let wallet_path = state.wallet_path.clone().ok_or_else(|| {
		CliError::Config(
			"Wallet path unknown. Specify 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;

	let password = match state.wallet_password.clone() {
		Some(pwd) => pwd,
		None => prompt_password("Enter wallet password")?,
	};

	print_section_header("Import Private Key");

	let candidate_path = PathBuf::from(&wif_or_file);
	let wifs: Vec<String> = if candidate_path.exists() {
		let content = std::fs::read_to_string(&candidate_path)
			.map_err(|e| CliError::FileSystem(format!("Failed to read file: {e}")))?;
		content
			.lines()
			.map(|l| l.trim())
			.filter(|l| !l.is_empty() && !l.starts_with('#'))
			.map(|l| l.to_string())
			.collect()
	} else {
		vec![wif_or_file]
	};

	if wifs.is_empty() {
		return Err(CliError::InvalidInput("No WIF keys provided".to_string()));
	}

	let mut imported = Vec::new();
	for wif in wifs {
		let mut account =
			Account::from_wif(&wif).map_err(|e| CliError::Wallet(format!("Invalid WIF: {e}")))?;
		if let Some(label) = label.as_ref() {
			account.label = Some(label.clone());
		}

		let script_hash = account.get_script_hash();
		if wallet.accounts.contains_key(&script_hash) {
			print_warning(&format!("Account already exists: {}", account.get_address()));
			continue;
		}

		let address = account.get_address();
		wallet.add_account(account);
		imported.push(address);
	}

	if imported.is_empty() {
		print_warning("No new accounts imported");
		return Ok(());
	}

	// Encrypt imported private keys and persist the wallet.
	wallet
		.encrypt_accounts(&password)
		.map_err(|e| CliError::WalletOperation(format!("Failed to encrypt wallet: {e}")))?;
	wallet
		.save_to_file(wallet_path)
		.map_err(|e| CliError::WalletOperation(format!("Failed to save wallet: {e}")))?;

	state.wallet_password = Some(password);

	let mut table = create_table();
	table.set_header(vec![Cell::new("#").fg(Color::Cyan), Cell::new("Address").fg(Color::Cyan)]);
	for (i, addr) in imported.iter().enumerate() {
		table.add_row(vec![Cell::new((i + 1).to_string()).fg(Color::Yellow), Cell::new(addr)]);
	}
	println!("{table}");
	print_success(&format!("✅ Imported {} account(s)", imported.len()));
	Ok(())
}

pub(super) async fn handle_import_address(
	address: String,
	label: Option<String>,
	state: &mut CliState,
) -> Result<(), CliError> {
	let wallet = state.wallet.as_mut().ok_or_else(|| {
		CliError::WalletNotLoaded(
			"No wallet open. Use 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;
	let wallet_path = state.wallet_path.clone().ok_or_else(|| {
		CliError::Config(
			"Wallet path unknown. Specify 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;

	address
		.address_to_script_hash()
		.map_err(|e| CliError::InvalidInput(format!("Invalid Neo address '{address}': {e}")))?;

	let mut account = Account::from_address(&address).map_err(|e| {
		CliError::WalletOperation(format!("Failed to create watch-only account: {e}"))
	})?;
	if let Some(label) = label {
		account.label = Some(label);
	}

	let script_hash = account.get_script_hash();
	if wallet.accounts.contains_key(&script_hash) {
		return Err(CliError::Wallet(format!("Address already exists in wallet: {address}")));
	}

	wallet.add_account(account);
	wallet
		.save_to_file(wallet_path)
		.map_err(|e| CliError::WalletOperation(format!("Failed to save wallet: {e}")))?;

	let mut table = create_table();
	table.add_row(vec![Cell::new("Address").fg(Color::Cyan), Cell::new(&address).fg(Color::Green)]);
	table.add_row(vec![
		Cell::new("Type").fg(Color::Cyan),
		Cell::new("Watch-only").fg(Color::Yellow),
	]);
	println!("{table}");
	print_success("✅ Watch-only address imported");
	Ok(())
}

pub(super) async fn handle_create_multisig(
	min_signatures: u32,
	pubkeys: Vec<String>,
	label: Option<String>,
	state: &mut CliState,
) -> Result<(), CliError> {
	let wallet = state.wallet.as_mut().ok_or_else(|| {
		CliError::WalletNotLoaded(
			"No wallet open. Use 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;
	let wallet_path = state.wallet_path.clone().ok_or_else(|| {
		CliError::Config(
			"Wallet path unknown. Specify 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;

	if pubkeys.is_empty() {
		return Err(CliError::InvalidInput("At least one public key is required".to_string()));
	}
	if min_signatures == 0 || min_signatures as usize > pubkeys.len() {
		return Err(CliError::InvalidInput(format!(
			"min-signatures must be between 1 and the number of public keys ({})",
			pubkeys.len()
		)));
	}

	let mut public_keys = pubkeys
		.iter()
		.map(|pubkey| {
			let bytes = hex::decode(pubkey.trim_start_matches("0x"))
				.map_err(|e| CliError::InvalidInput(format!("Invalid public key hex: {e}")))?;
			Secp256r1PublicKey::from_bytes(&bytes)
				.map_err(|e| CliError::InvalidInput(format!("Invalid public key: {e}")))
		})
		.collect::<Result<Vec<_>, _>>()?;

	let mut account = Account::multi_sig_from_public_keys(&mut public_keys, min_signatures)
		.map_err(|e| {
			CliError::WalletOperation(format!("Failed to create multi-sig account: {e}"))
		})?;
	if let Some(label) = label {
		account.label = Some(label);
	}

	let address = account.get_address();
	let script_hash = account.get_script_hash();
	if wallet.accounts.contains_key(&script_hash) {
		return Err(CliError::Wallet(format!(
			"Multi-signature account already exists in wallet: {address}"
		)));
	}

	wallet.add_account(account);
	wallet
		.save_to_file(wallet_path)
		.map_err(|e| CliError::WalletOperation(format!("Failed to save wallet: {e}")))?;

	let mut table = create_table();
	table.add_row(vec![Cell::new("Address").fg(Color::Cyan), Cell::new(&address).fg(Color::Green)]);
	table.add_row(vec![
		Cell::new("Required Signatures").fg(Color::Cyan),
		Cell::new(min_signatures.to_string()).fg(Color::Yellow),
	]);
	table.add_row(vec![
		Cell::new("Participants").fg(Color::Cyan),
		Cell::new(pubkeys.len().to_string()).fg(Color::Yellow),
	]);
	table.add_row(vec![
		Cell::new("Script Hash").fg(Color::Cyan),
		Cell::new(format!("{:x}", script_hash)).fg(Color::Blue),
	]);
	println!("{table}");
	print_success("✅ Multi-signature account created");
	Ok(())
}

pub(super) async fn handle_set_default(
	address: String,
	state: &mut CliState,
) -> Result<(), CliError> {
	let wallet = state.wallet.as_mut().ok_or_else(|| {
		CliError::WalletNotLoaded(
			"No wallet open. Use 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;
	let wallet_path = state.wallet_path.clone().ok_or_else(|| {
		CliError::Config(
			"Wallet path unknown. Specify 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;

	let script_hash = address
		.address_to_script_hash()
		.map_err(|e| CliError::InvalidInput(format!("Invalid Neo address '{address}': {e}")))?;
	if !wallet.accounts.contains_key(&script_hash) {
		return Err(CliError::Wallet(format!("Address not found in wallet: {address}")));
	}

	wallet.set_default_account(script_hash);
	wallet
		.save_to_file(wallet_path)
		.map_err(|e| CliError::WalletOperation(format!("Failed to save wallet: {e}")))?;

	print_success(&format!("✅ Default account set to {address}"));
	Ok(())
}

pub(super) async fn handle_sign_message(
	message: String,
	address: Option<String>,
	password: Option<String>,
	state: &mut CliState,
) -> Result<(), CliError> {
	let wallet = state.wallet.as_ref().ok_or_else(|| {
		CliError::WalletNotLoaded(
			"No wallet open. Use 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;

	let hash = match address {
		Some(address) => address.address_to_script_hash().map_err(|err| {
			CliError::InvalidInput(format!("Invalid Neo address '{address}': {err}"))
		})?,
		None => wallet
			.default_account()
			.ok_or_else(|| CliError::Wallet("No default account".into()))?
			.get_script_hash(),
	};
	let account = wallet
		.get_account(&hash)
		.ok_or_else(|| CliError::Wallet("Address not found in wallet".into()))?;
	let prompted;
	let password = match password.as_deref().or(state.wallet_password.as_deref()) {
		Some(password) => password,
		None if account.key_pair().is_none()
			&& account.encrypted_private_key().is_some()
			&& !account.is_locked
			&& !account.is_multi_sig() =>
		{
			prompted = prompt_password("Enter wallet password").map_err(CliError::Io)?;
			&prompted
		},
		None => "",
	};
	let account = wallet
		.account_for_signing(&hash, password)
		.map_err(|err| CliError::WalletOperation(err.to_string()))?;

	let key_pair = account
		.key_pair()
		.as_ref()
		.ok_or_else(|| CliError::Wallet("Account does not contain a private key".to_string()))?;
	let signature = key_pair
		.sign(message.as_bytes())
		.map_err(|e| CliError::WalletOperation(format!("Failed to sign message: {e}")))?;

	let mut table = create_table();
	table.add_row(vec![
		Cell::new("Address").fg(Color::Cyan),
		Cell::new(account.get_address()).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Message Size").fg(Color::Cyan),
		Cell::new(format!("{} bytes", message.len())).fg(Color::Yellow),
	]);
	table.add_row(vec![
		Cell::new("Signature").fg(Color::Cyan),
		Cell::new(hex::encode(&signature)).fg(Color::Blue),
	]);
	println!("{table}");
	Ok(())
}

pub(super) async fn handle_export_key(
	path: Option<PathBuf>,
	address: Option<String>,
	format: String,
	state: &CliState,
) -> Result<(), CliError> {
	let wallet = state.wallet.as_ref().ok_or_else(|| {
		CliError::WalletNotLoaded(
			"No wallet open. Use 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;

	let format = format.to_lowercase();
	if !matches!(format.as_str(), "wif" | "json" | "csv") {
		return Err(CliError::InvalidArgument(
			"format".to_string(),
			"Supported formats: wif, json, csv".to_string(),
		));
	}

	let mut accounts: Vec<Account> = wallet.accounts();
	if let Some(target) = address.as_deref() {
		accounts.retain(|a| a.get_address() == target);
		if accounts.is_empty() {
			return Err(CliError::Wallet(format!("Account not found in wallet: {target}")));
		}
	}

	if accounts.is_empty() {
		return Err(CliError::Wallet("Wallet has no accounts.".to_string()));
	}

	print_warning("⚠️  Exporting private keys is sensitive and unsafe if mishandled.");
	print_warning("   Do not share exported files. Store them securely and offline.");
	if !prompt_yes_no("Proceed with exporting private keys?")? {
		return Err(CliError::UserCancelled("Export cancelled by user".to_string()));
	}

	let password = match state.wallet_password.clone() {
		Some(pwd) => pwd,
		None => prompt_password("Enter wallet password")?,
	};

	let mut exported: Vec<(String, String)> = Vec::new();
	for account in accounts {
		let mut account_clone = account.clone();
		if account_clone.key_pair().is_none() {
			if account_clone.encrypted_private_key().is_none() {
				print_warning(&format!(
					"Skipping watch-only account (no private key): {}",
					account_clone.get_address()
				));
				continue;
			}
			account_clone.decrypt_private_key(&password).map_err(|e| {
				CliError::WalletOperation(format!(
					"Failed to decrypt account {}: {e}",
					account_clone.get_address()
				))
			})?;
		}

		let key_pair = account_clone
			.key_pair()
			.as_ref()
			.ok_or_else(|| CliError::Wallet("No key pair available after decryption".to_string()))?
			.clone();
		let wif = key_pair
			.export_as_wif()
			.map_err(|e| CliError::WalletOperation(format!("Failed to export WIF: {e}")))?;
		exported.push((account_clone.get_address(), wif));
	}

	if exported.is_empty() {
		return Err(CliError::Wallet("No private keys available to export.".to_string()));
	}

	// Determine destination
	let output = match format.as_str() {
		"json" => serde_json::to_string_pretty(
			&exported
				.iter()
				.map(|(address, wif)| serde_json::json!({ "address": address, "wif": wif }))
				.collect::<Vec<_>>(),
		)?,
		"csv" => {
			let mut out = String::from("address,wif\n");
			for (address, wif) in &exported {
				out.push_str(&format!("{address},{wif}\n"));
			}
			out
		},
		_ => {
			// wif
			let mut out = String::new();
			for (address, wif) in &exported {
				out.push_str(&format!("{address}\t{wif}\n"));
			}
			out
		},
	};

	if let Some(path) = path {
		use std::fs::OpenOptions;
		use std::io::Write;

		let mut file = OpenOptions::new()
			.create(true)
			.truncate(true)
			.write(true)
			.open(&path)
			.map_err(|e| CliError::FileSystem(format!("Failed to create export file: {e}")))?;

		file.write_all(output.as_bytes())
			.map_err(|e| CliError::FileSystem(format!("Failed to write export file: {e}")))?;

		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let perm = std::fs::Permissions::from_mode(0o600);
			let _ = std::fs::set_permissions(&path, perm);
		}

		print_success(&format!("✅ Exported {} key(s) to {}", exported.len(), path.display()));
		return Ok(());
	}

	// No file path provided: only allow printing when exporting a single account.
	if exported.len() != 1 {
		return Err(CliError::InvalidArgument(
			"path".to_string(),
			"Refusing to print multiple private keys to stdout. Use --path to export to a file."
				.to_string(),
		));
	}

	print_warning(
		"⚠️  Printing private keys to the terminal can leak secrets via shell history/logs.",
	);
	if !prompt_yes_no("Print the private key to stdout?")? {
		return Err(CliError::UserCancelled("Export cancelled by user".to_string()));
	}

	let (addr, wif) = &exported[0];
	println!("Address: {addr}");
	println!("WIF: {wif}");
	Ok(())
}

pub(super) async fn handle_show_gas(
	address: Option<String>,
	state: &CliState,
) -> Result<(), CliError> {
	let wallet = state.wallet.as_ref().ok_or_else(|| {
		CliError::WalletNotLoaded(
			"No wallet open. Use 'wallet --file PATH' before the subcommand.".into(),
		)
	})?;
	let rpc_client = state.get_rpc_client()?;

	print_section_header("Unclaimed GAS");

	let mut accounts: Vec<Account> = wallet.accounts();
	if let Some(addr) = address.as_deref() {
		accounts.retain(|a| a.get_address() == addr);
		if accounts.is_empty() {
			return Err(CliError::Wallet(format!("Account not found in wallet: {addr}")));
		}
	}

	let mut table = create_table();
	table.set_header(vec![
		Cell::new("Address").fg(Color::Cyan),
		Cell::new("Unclaimed GAS").fg(Color::Cyan),
	]);

	for account in accounts {
		let script_hash = account.get_script_hash();
		let gas = rpc_client
			.get_unclaimed_gas(script_hash)
			.await
			.map_err(|e| CliError::Network(format!("Failed to query unclaimed GAS: {e}")))?;

		table.add_row(vec![Cell::new(account.get_address()), Cell::new(gas.unclaimed)]);
	}

	println!("{table}");
	Ok(())
}
