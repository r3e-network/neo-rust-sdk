//! Interactive wizard for Neo CLI
//!
//! Provides a user-friendly interface for common blockchain operations

use crate::{
	commands::{
		contract::{ContractArgs, ContractCommands, handle_contract_command},
		network::{NetworkArgs, NetworkCommands, handle_network_command},
		wallet::{CliState, WalletArgs, WalletCommands, handle_wallet_command},
	},
	generator::{self, ProjectTemplate},
	network_state,
	utils::config::{ConfigFile, get_config_path},
};
use anyhow::Result;
use clap::ValueEnum;
use colored::*;
use dialoguer::{Input, Select, theme::ColorfulTheme};
use std::path::PathBuf;

fn choose(prompt: &str, choices: &[&str]) -> Result<usize> {
	Ok(Select::with_theme(&ColorfulTheme::default())
		.with_prompt(prompt)
		.items(choices)
		.default(0)
		.interact()?)
}

fn input(prompt: &str) -> Result<String> {
	Ok(Input::with_theme(&ColorfulTheme::default())
		.with_prompt(prompt)
		.interact_text()?)
}

struct Session {
	config: Option<PathBuf>,
	network: Option<String>,
}

impl Session {
	fn profile(&self) -> Result<ConfigFile> {
		let path = self.config.clone().map(Ok).unwrap_or_else(get_config_path)?;
		Ok(ConfigFile::open(path)?)
	}

	fn state(&self) -> Result<CliState> {
		let state = network_state(&self.profile()?, self.network.as_deref())?;
		if let Some(current) = &state.current_network {
			println!("Network: {} ({})", current.name, current.network_type);
		}
		Ok(state)
	}

	async fn connect(&mut self, network: String) -> Result<()> {
		let file = self.profile()?;
		let mut state = network_state(&file, Some(&network))?;
		let command = NetworkCommands::Connect { network: Some(network.clone()) };
		handle_network_command(NetworkArgs { command }, &mut state, file).await?;
		// Only a verified selection replaces the previous session network.
		self.network = Some(network);
		Ok(())
	}

	async fn run(&mut self, selection: usize) -> Result<()> {
		match selection {
			0 => self.connect(input("Network name or RPC URL")?).await,
			1 => wallet_operations().await,
			2 => {
				let mut state = self.state()?;
				let address = input("Neo address")?;
				let command =
					WalletCommands::Balance { address: Some(address), token: None, detailed: true };
				handle_wallet_command(
					WalletArgs { command, file: None, password: None },
					&mut state,
				)
				.await?;
				Ok(())
			},
			3 => {
				let mut state = self.state()?;
				let path = wallet_path()?;
				let asset = input("Token (NEO, GAS or contract hash)")?;
				let to = input("Recipient address")?;
				let amount = input("Amount")?;
				handle_wallet_command(simulation(path, asset, to, amount), &mut state).await?;
				Ok(())
			},
			4 => contract_operation(&mut self.state()?).await,
			5 => generate_project(),
			6 => show_documentation(),
			_ => unreachable!(),
		}
	}
}

/// The wizard keeps only network selection across operations.
pub async fn run_wizard(config: Option<PathBuf>, network: Option<String>) -> Result<()> {
	print_banner();
	let mut session = Session { config, network };
	let choices = [
		"Connect to network",
		"Wallet operations",
		"Check balances",
		"Simulate transfer (no signing or broadcast)",
		"Read smart contract",
		"Generate project",
		"Documentation",
		"Exit",
	];
	loop {
		let selection = choose("What would you like to do?", &choices)?;
		if selection == choices.len() - 1 {
			return Ok(());
		}
		if let Err(err) = session.run(selection).await {
			eprintln!("{} {err:#}", "Operation failed.".red());
		}
	}
}

fn print_banner() {
	println!();
	println!("{}", "╔══════════════════════════════════════╗".cyan());
	println!("{}", format!("║{:^width$}║", "NeoRust Interactive Wizard", width = 38).cyan().bold());
	println!(
		"{}",
		format!("║{:^width$}║", format!("Version {}", env!("CARGO_PKG_VERSION")), width = 38)
			.cyan()
	);
	println!("{}", "╚══════════════════════════════════════╝".cyan());
	println!();
	println!("{}", "Welcome to the NeoRust Interactive Wizard!".green());
	println!("{}", "This tool will help you interact with the Neo blockchain easily.\n".white());
}

fn wallet_path() -> Result<PathBuf> {
	let path: String = Input::with_theme(&ColorfulTheme::default())
		.with_prompt("NEP-6 wallet file")
		.default("wallet.json".to_string())
		.interact_text()?;
	Ok(path.into())
}

fn simulation(file: PathBuf, asset: String, to: String, amount: String) -> WalletArgs {
	WalletArgs {
		file: Some(file),
		password: None,
		command: WalletCommands::Send { asset, to, amount, from: None, fee: None, dry_run: true },
	}
}

async fn wallet_operations() -> Result<()> {
	let choice = choose(
		"Wallet operation",
		&[
			"Create encrypted wallet",
			"View wallet information",
			"List accounts",
			"Create address",
			"Add watch-only address",
			"Back up wallet",
			"Back",
		],
	)?;
	if choice == 6 {
		return Ok(());
	}
	let path = wallet_path()?;
	let command = match choice {
		0 => WalletCommands::Create {
			path: Some(path.clone()),
			name: Some(input("Wallet name")?),
			password: None,
		},
		1 => WalletCommands::Info,
		2 => WalletCommands::List,
		3 => WalletCommands::CreateAddress { count: 1, label: None },
		4 => WalletCommands::ImportAddress { address: input("Public Neo address")?, label: None },
		5 => {
			let backup = PathBuf::from(input("New backup file path")?);
			anyhow::ensure!(!backup.try_exists()?, "Backup destination already exists");
			WalletCommands::Backup { path: backup }
		},
		_ => unreachable!(),
	};
	let args = WalletArgs { file: (choice != 0).then_some(path), password: None, command };
	handle_wallet_command(args, &mut CliState::default()).await?;
	Ok(())
}

async fn contract_operation(state: &mut CliState) -> Result<()> {
	let command = match choose(
		"Read contract",
		&["Contract metadata", "Native contract by name", "Call method", "Back"],
	)? {
		0 => ContractCommands::Get { script_hash: Some(input("Contract script hash")?), id: None },
		1 => ContractCommands::Native { name: input("Native contract name (e.g. GasToken)")? },
		2 => ContractCommands::Call {
			script_hash: input("Contract script hash")?,
			method: input("Method name")?,
			params: Some(
				Input::with_theme(&ColorfulTheme::default())
					.with_prompt("JSON parameters")
					.default("[]".to_string())
					.interact_text()?,
			),
		},
		_ => return Ok(()),
	};
	handle_contract_command(ContractArgs { command }, state).await?;
	Ok(())
}

fn generate_project() -> Result<()> {
	println!("\n{}", "🔧 Generate Project".cyan().bold());

	let choices = ProjectTemplate::value_variants();
	let templates: Vec<_> = choices.iter().map(ProjectTemplate::display_name).collect();

	let template_choice = Select::with_theme(&ColorfulTheme::default())
		.with_prompt("Select project template")
		.items(&templates)
		.default(0)
		.interact()?;

	let project_name: String = Input::with_theme(&ColorfulTheme::default())
		.with_prompt("Enter project name")
		.default("my-neo-project".to_string())
		.interact()?;

	generator::generate_project(choices[template_choice], &project_name, None)
}

fn show_documentation() -> Result<()> {
	println!("\n{}", "📚 Documentation".cyan().bold());

	let docs = vec![
		("Getting Started", "https://github.com/r3e-network/neo-rust-sdk#getting-started"),
		("API Documentation", "https://docs.rs/neo3"),
		("Examples", "https://github.com/r3e-network/neo-rust-sdk/tree/master/examples"),
		("Neo Developer Docs", "https://developers.neo.org"),
		("Discord Community", "https://discord.gg/neo"),
	];

	println!("\n{}", "Available Resources:".cyan());
	for (name, url) in docs {
		println!("  📖 {}: {}", name.white(), url.blue());
	}

	println!("\n💡 {}", "Tip: Use 'neo-cli --help' for command-line options".yellow());

	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn transfer_menu_only_builds_read_only_simulations() {
		let args = simulation("watch.json".into(), "GAS".into(), "recipient".into(), "1.2".into());
		assert!(args.requires_network());
		assert_eq!(args.file, Some(PathBuf::from("watch.json")));
		assert!(args.password.is_none());
		assert!(matches!(
			args.command,
			WalletCommands::Send { dry_run: true, from: None, fee: None, .. }
		));
	}

	#[tokio::test]
	async fn invalid_network_switch_preserves_previous_selection() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("session.json");
		let mut session = Session { config: Some(path.clone()), network: Some("testnet".into()) };
		assert!(session.connect("unknown-name".into()).await.is_err());
		let state = session.state().unwrap();
		assert_eq!(state.current_network.unwrap().network_type, "testnet");
		assert!(!path.exists());
	}
}
