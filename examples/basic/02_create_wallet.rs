/*!
# Basic Wallet Creation Example

This example demonstrates how to create and manage wallets in NeoRust.

## What you'll learn:
- Creating new wallets with random keys
- Loading existing wallets from WIF/private keys
- Wallet address generation and validation
- Basic wallet security practices

## Security Notes:
- Never hardcode private keys in production
- Always use secure random generation
- Store private keys encrypted (NEP-2)
*/

use colored::*;
use neo3::{
	neo_crypto::{KeyPair, KeyPairExt, Secp256r1PublicKeyExt},
	neo_types::{ScriptHash, ScriptHashExtension},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
	println!("{}", "💼 NeoRust Basic Wallet Creation Example".cyan().bold());
	println!("{}", "=".repeat(50));

	// Example 1: Create a new wallet with random keys
	println!("\n{}", "🔑 Creating New Wallet...".yellow().bold());
	let key_pair = KeyPair::generate()?;
	let script_hash = key_pair.get_script_hash();
	let address = script_hash.to_address();

	println!("  📍 Address: {}", address.to_string().green());
	println!(
		"  🔐 Public Key: {}",
		hex::encode(key_pair.public_key_ref().get_encoded(false)).dimmed()
	);
	println!("  🎯 Script Hash: {}", script_hash.to_string().dimmed());

	// Example 2: Create wallet from WIF
	println!("\n{}", "📥 Loading Wallet from WIF...".yellow().bold());
	let wif = key_pair.export_as_wif()?;
	// Verify the round trip without displaying any part of the exported key.
	let loaded_key = KeyPair::from_wif(&wif)?;
	let loaded_address = loaded_key.get_script_hash().to_address();
	if address != loaded_address {
		return Err("WIF round trip changed the account address".into());
	}
	println!("  Loaded address matches {}", loaded_address.to_string().green());

	// Example 3: Wallet validation
	println!("\n{}", "✅ Wallet Validation...".yellow().bold());
	validate_address(&address.to_string());
	validate_address("NInvalidAddress123");

	// Example 4: Multiple wallet generation
	println!("\n{}", "🔄 Generating Multiple Wallets...".yellow().bold());
	for i in 1..=3 {
		let wallet_key = KeyPair::generate()?;
		let wallet_script_hash = wallet_key.get_script_hash();
		let wallet_addr = wallet_script_hash.to_address();
		println!("  Wallet {}: {}", i.to_string().cyan(), wallet_addr.to_string().green());
	}

	println!("\n{}", "✅ Wallet creation examples completed!".green().bold());
	println!("\n{}", "🔒 Security Reminder:".yellow().bold());
	println!("  • Never share private keys or WIF strings");
	println!("  • Use NEP-2 encryption for key storage");
	println!("  • Always backup wallet files securely");

	Ok(())
}

fn validate_address(address_str: &str) {
	print!("  🔍 Validating {}: ", address_str.cyan());

	match ScriptHash::from_address(address_str) {
		Ok(_) => {
			println!("{}", "✅ Valid".green());
		},
		Err(_) => {
			println!("{}", "❌ Invalid".red());
		},
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_wallet_creation() {
		let key_pair = KeyPair::generate().unwrap();
		let script_hash = key_pair.get_script_hash();
		let address = script_hash.to_address();

		// Wallet should have valid address format
		assert!(address.to_string().starts_with('N'));
		assert_eq!(address.to_string().len(), 34);
	}

	#[test]
	fn test_wif_roundtrip() {
		let original_key = KeyPair::generate().unwrap();
		let wif = original_key.export_as_wif().unwrap();
		let loaded_key = KeyPair::from_wif(&wif).unwrap();

		// A failed assertion should print only the account identifiers.
		assert_eq!(original_key.get_script_hash(), loaded_key.get_script_hash());
	}

	#[test]
	fn test_address_validation() {
		// Valid addresses should parse successfully
		let key_pair = KeyPair::generate().unwrap();
		let script_hash = key_pair.get_script_hash();
		let address = script_hash.to_address();
		let address_str = address.to_string();

		assert!(ScriptHash::from_address(&address_str).is_ok());

		// Invalid addresses should fail
		assert!(ScriptHash::from_address("InvalidAddress").is_err());
		assert!(ScriptHash::from_address("N").is_err());
	}
}
