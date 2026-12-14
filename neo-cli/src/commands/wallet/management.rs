use super::CliState;
use crate::{
	errors::CliError,
	utils_core::{
		create_table, display_key_value, print_info, print_section_header, print_success,
		print_warning, prompt_input, prompt_password, prompt_yes_no, with_loading,
	},
};
use comfy_table::{Cell, Color};
use neo3::neo_wallets::{Wallet, WalletBackup, WalletTrait};
use std::path::PathBuf;

/// Create a new wallet
pub(super) async fn handle_create_wallet(
	path: Option<PathBuf>,
	name: Option<String>,
	password: Option<String>,
	state: &mut CliState,
) -> Result<(), CliError> {
	print_section_header("Creating New Wallet");

	let wallet_name = name.unwrap_or_else(|| {
		prompt_input("Enter wallet name").unwrap_or_else(|_| "MyWallet".to_string())
	});

	let wallet_path = path.unwrap_or_else(|| {
		PathBuf::from(format!("{}.json", wallet_name.to_lowercase().replace(" ", "_")))
	});

	if wallet_path.exists() {
		let overwrite = prompt_yes_no(&format!(
			"Wallet file '{}' already exists. Overwrite?",
			wallet_path.display()
		))
		.map_err(|e| CliError::Io(e))?;

		if !overwrite {
			print_warning("Wallet creation cancelled");
			return Ok(());
		}
	}

	let password = match password {
		Some(pwd) => pwd,
		None => {
			let pwd = prompt_password("Enter password for the new wallet")
				.map_err(|e| CliError::Io(e))?;
			let confirm_password =
				prompt_password("Confirm password").map_err(|e| CliError::Io(e))?;

			if pwd != confirm_password {
				return Err(CliError::Wallet("Passwords do not match".to_string()));
			}
			pwd
		},
	};

	let wallet = with_loading("Creating wallet...", async {
		let mut wallet = Wallet::try_new()
			.map_err(|err| CliError::Wallet(format!("Cannot create wallet: {err}")))?;
		wallet.name = wallet_name.clone();
		wallet
			.encrypt_accounts(&password)
			.map_err(|e| CliError::WalletOperation(format!("Failed to encrypt wallet: {e}")))?;
		wallet
			.save_to_file(wallet_path.clone())
			.map_err(|e| CliError::Wallet(format!("Failed to save wallet: {e}")))?;
		Ok::<Wallet, CliError>(wallet)
	})
	.await?;

	state.wallet = Some(wallet);
	state.wallet_path = Some(wallet_path.clone());
	state.wallet_password = Some(password);

	let mut table = create_table();
	table.add_row(vec![
		Cell::new("Wallet Name").fg(Color::Cyan),
		Cell::new(&wallet_name).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("File Path").fg(Color::Cyan),
		Cell::new(wallet_path.display().to_string()).fg(Color::Green),
	]);
	table.add_row(vec![
		Cell::new("Status").fg(Color::Cyan),
		Cell::new("Created Successfully").fg(Color::Green),
	]);

	println!("{table}");
	print_info(&format!(
		"List accounts with neo-cli wallet --file \"{}\" list",
		wallet_path.display()
	));

	Ok(())
}

/// Open an existing wallet
pub(super) async fn handle_open_wallet(
	path: PathBuf,
	password: Option<String>,
	state: &mut CliState,
) -> Result<(), CliError> {
	print_section_header("Opening Wallet");

	if !path.exists() {
		return Err(CliError::Wallet(format!("Wallet file not found: {}", path.display())));
	}

	let password = match password {
		Some(pwd) => pwd,
		None => prompt_password("Enter wallet password").map_err(|e| CliError::Io(e))?,
	};

	let wallet = with_loading("Opening wallet...", async {
		Wallet::open_wallet(path.as_path(), &password)
			.map_err(|e| CliError::Wallet(format!("Failed to open wallet: {e}")))
	})
	.await?;

	state.wallet = Some(wallet);
	state.wallet_path = Some(path.clone());
	state.wallet_password = Some(password);

	display_key_value("Wallet Path", &path.display().to_string());
	display_key_value("Status", "Opened Successfully");

	if let Some(wallet) = &state.wallet {
		display_key_value("Wallet Name", wallet.name());
		display_key_value("Accounts", &wallet.accounts.len().to_string());
	}

	Ok(())
}

/// Close the current wallet
pub(super) async fn handle_close_wallet(state: &mut CliState) -> Result<(), CliError> {
	if state.wallet.is_none() {
		print_warning("No wallet is currently open");
		return Ok(());
	}

	state.wallet = None;
	state.wallet_path = None;
	state.wallet_password = None;
	print_success("🔒 Wallet closed successfully");
	Ok(())
}

/// Change wallet password
pub(super) async fn handle_change_password(state: &mut CliState) -> Result<(), CliError> {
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

	print_section_header("Change Wallet Password");

	let current_password = prompt_password("Enter current wallet password")?;
	if !wallet.verify_password(&current_password) {
		return Err(CliError::Authentication("Invalid current password".to_string()));
	}

	let new_password = prompt_password("Enter new wallet password")?;
	let confirm_password = prompt_password("Confirm new wallet password")?;
	if new_password != confirm_password {
		return Err(CliError::Wallet("Passwords do not match".to_string()));
	}

	wallet
		.change_password(&current_password, &new_password)
		.map_err(|e| CliError::WalletOperation(format!("Failed to change password: {e}")))?;
	wallet
		.save_to_file(wallet_path)
		.map_err(|e| CliError::WalletOperation(format!("Failed to save wallet: {e}")))?;

	state.wallet_password = Some(new_password);
	print_success("🔐 Password changed successfully");
	Ok(())
}

pub(super) async fn handle_backup_wallet(path: PathBuf, state: &CliState) -> Result<(), CliError> {
	let wallet = state.wallet.as_ref().ok_or_else(|| {
		CliError::WalletNotLoaded(
			"No wallet is currently loaded. Use 'wallet --file PATH' before the subcommand."
				.to_string(),
		)
	})?;

	// Create backup using WalletBackup
	match WalletBackup::backup(wallet, path.clone()) {
		Ok(_) => {
			println!("✅ Wallet backup created successfully!");
			println!("📁 Backup saved to: {}", path.display());
			println!("🔐 Backup contains {} accounts", wallet.accounts.len());
			println!("\n⚠️  Security reminders:");
			println!("   • Store this backup in a secure location");
			println!("   • Keep multiple copies in different locations");
			println!("   • Never share your backup file");
			println!("   • Remember your wallet password - it's required for recovery");
			Ok(())
		},
		Err(e) => Err(CliError::WalletOperation(format!("Failed to create backup: {}", e))),
	}
}

pub(super) async fn handle_restore_wallet(
	path: PathBuf,
	state: &mut CliState,
) -> Result<(), CliError> {
	// Check if backup file exists
	if !path.exists() {
		return Err(CliError::InvalidOperation(format!(
			"Backup file not found: {}",
			path.display()
		)));
	}

	// Warn if a wallet is already loaded
	if state.wallet.is_some() {
		println!(
			"⚠️  Warning: A wallet is already loaded. Restoring will replace the current wallet."
		);
		print!("Continue? (y/N): ");
		use std::io::Write;
		std::io::stdout().flush().map_err(CliError::Io)?;

		let mut input = String::new();
		std::io::stdin().read_line(&mut input).map_err(CliError::Io)?;

		if !input.trim().to_lowercase().starts_with('y') {
			println!("Restore cancelled.");
			return Ok(());
		}
	}

	// Backups are valid NEP-6 wallets; restore by opening the backup file with a password.
	let password = prompt_password("Enter wallet password")?;
	let wallet = Wallet::open_wallet(path.as_path(), &password)
		.map_err(|e| CliError::WalletOperation(format!("Failed to open backup wallet: {e}")))?;

	println!("✅ Wallet restored successfully!");
	println!("📁 Loaded from: {}", path.display());
	println!("🏷️  Wallet name: {}", wallet.name());
	println!("🔐 Accounts loaded: {}", wallet.accounts.len());

	// Display account addresses
	println!("\n📋 Accounts:");
	let accounts = wallet.get_accounts();
	for (i, account) in accounts.iter().enumerate() {
		println!("   {}. {}", i + 1, account.get_address());
	}

	state.wallet = Some(wallet);
	state.wallet_path = Some(path);
	state.wallet_password = Some(password);

	Ok(())
}

// HD Wallet implementation
