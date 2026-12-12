/*!
# Basic Balance Checking Example

This example demonstrates how to check NEO and GAS balances for addresses.

## What you'll learn:
- Checking NEO and GAS balances
- Querying NEP-17 token balances
- Understanding decimal precision
- Handling balance formatting

## Network Requirements:
- Requires connection to Neo N3 TestNet
- Some test addresses may have zero balances
*/

mod balances;
mod network;

use neo3::sdk::Network;

use colored::*;
use neo3::sdk::DecimalAmount;
use neo3::{
	neo_clients::{HttpProvider, RpcClient},
	neo_types::{ScriptHash, ScriptHashExtension},
};
const SAMPLE_ADDRESS: &str = "NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	println!("{}", "💰 NeoRust Basic Balance Checking Example".cyan().bold());
	println!("{}", "=".repeat(50));

	// Connect to TestNet
	println!("\n{}", "📡 Connecting to TestNet...".yellow().bold());
	let neo = network::connect(Network::TestNet).await?;
	let client = neo.client();

	// Pass one or more public N3 addresses after the cargo argument separator.
	let mut addresses = std::env::args().skip(1).peekable();
	if addresses.peek().is_none() {
		check_address_balances(client, SAMPLE_ADDRESS).await?;
	}
	for address in addresses {
		check_address_balances(client, &address).await?;
	}

	// Demonstrate balance formatting
	println!("\n{}", "📊 Balance Formatting Examples".green().bold());
	demonstrate_balance_formatting()?;

	println!("\n{}", "✅ Balance checking examples completed!".green().bold());
	println!("\n{}", "💡 Tips:".yellow().bold());
	println!("  • NEO is indivisible (no decimal places)");
	println!("  • GAS has 8 decimal places");
	println!("  • Use TestNet faucets to get test tokens");
	println!("  • Always handle network timeouts gracefully");

	Ok(())
}

async fn check_address_balances(
	client: &RpcClient<HttpProvider>,
	address: &str,
) -> Result<(), Box<dyn std::error::Error>> {
	let script_hash = ScriptHash::from_address(address)?;
	println!("Checking balances for {address}");
	let (neo, gas) = balances::native_balances(client, script_hash).await?;
	println!("  NEO balance: {}", neo.to_fixed_string().green());
	println!("  GAS balance: {}", gas.to_fixed_string().green());
	Ok(())
}

fn demonstrate_balance_formatting() -> Result<(), Box<dyn std::error::Error>> {
	let neo_amounts = vec![1, 50, 1000, 10000];
	let gas_amounts = vec![100000000u64, 250000000, 1000000000, 10000000000]; // In base units

	println!("\n  🔶 NEO Formatting:");
	for amount in neo_amounts {
		println!("    {} NEO", amount.to_string().cyan());
	}

	println!("\n  ⛽ GAS Formatting:");
	for amount in gas_amounts {
		let gas_value = DecimalAmount::try_from_raw(amount.to_string(), 8)?;
		println!("    {} GAS", gas_value.to_fixed_string().cyan());
	}

	println!("\n  📏 Precision Examples:");
	println!("    1 NEO = {} base units", "1".cyan());
	println!("    1 GAS = {} base units", "100000000".cyan());
	println!("    0.00000001 GAS = {} base unit", "1".cyan());
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	use neo3::neo_clients::MockProvider;
	use serde_json::json;

	#[tokio::test]
	async fn balances_preserve_large_values_and_missing_tokens() {
		let address = SAMPLE_ADDRESS;
		let provider = MockProvider::new();
		provider.push_result(
			"getnep17balances",
			json!({
				"address": address,
				"balance": [{
					"assethash": "0xd2a4cff31913016155e38e474a2c06d08be276cf",
					"amount": "9007199254740993",
					"lastupdatedblock": 100
				}]
			}),
		);
		let client = RpcClient::new(provider.clone());
		let (neo, gas) =
			balances::native_balances(&client, ScriptHash::from_address(address).unwrap())
				.await
				.unwrap();
		assert_eq!(neo.to_fixed_string(), "0");
		assert_eq!(gas.to_fixed_string(), "90071992.54740993");
		assert_eq!(provider.take_requests().len(), 1);
	}

	#[test]
	fn test_address_validation() {
		// Valid Neo N3 addresses should pass validation
		let hash = ScriptHash::from_address(SAMPLE_ADDRESS).unwrap();
		assert_eq!(hash.to_address().to_string(), SAMPLE_ADDRESS);
		assert!(ScriptHash::from_address("NXV6f9rNvR7hqP8PD5nTi6fQjZDmb7TaX5").is_err());

		// Invalid addresses should fail
		assert!(ScriptHash::from_address("InvalidAddress").is_err());
		assert!(ScriptHash::from_address("").is_err());
	}

	#[tokio::test]
	async fn rpc_failure_is_not_a_zero_balance() {
		let client = RpcClient::new(MockProvider::new());
		assert!(balances::native_balances(&client, ScriptHash::zero()).await.is_err());
	}
}
