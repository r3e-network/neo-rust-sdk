use neo3::{
	neo_clients::{APITrait, HttpProvider, RpcClient},
	neo_contract::{FungibleTokenContract, TokenTrait},
	prelude::U256,
	sdk::{DecimalAmount, Token},
};
use std::str::FromStr;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	println!("🔄 Neo N3 Big Number Conversion Example");
	println!("======================================");

	// 1. Basic U256 conversions for Neo blockchain values
	println!("\n1️⃣ Basic U256 Conversions");

	// Native NEO is indivisible. Its base units are whole NEO.
	let neo_amount = U256::from(1000u64);
	println!("   💎 NEO Amount (raw): {neo_amount}");

	// Safe conversions to smaller types
	let as_u128: u128 = neo_amount.as_u128();
	let as_u64: u64 = neo_amount.as_u64();
	let as_string: String = neo_amount.to_string();

	println!("   📊 As u128: {as_u128}");
	println!("   📊 As u64: {as_u64}");
	println!("   📊 As string: {as_string}");

	// Convert to human-readable format
	let human_readable = convert_to_token_amount(neo_amount, 0);
	println!("   👤 Human readable: {human_readable} NEO");

	// 2. Conversion from different input types
	println!("\n2️⃣ Converting from Different Input Types");

	// From string (hex)
	let hex_string = "0x1234567890abcdef";
	let from_hex = U256::from_str(hex_string)?;
	println!("   🔤 From hex '{hex_string}': {from_hex}");

	// From decimal string
	let decimal_string = "123456789012345678901234567890";
	let from_decimal = U256::from_dec_str(decimal_string)?;
	println!("   🔢 From decimal '{decimal_string}': {from_decimal}");

	// From bytes
	let bytes = [0x12, 0x34, 0x56, 0x78, 0x90, 0xab, 0xcd, 0xef];
	let from_bytes = U256::from_big_endian(&bytes);
	println!("   📦 From bytes {bytes:?}: {from_bytes}");

	// From smaller integers
	let from_u64 = U256::from(u64::MAX);
	let from_u32 = U256::from(42u32);
	println!("   🔢 From u64::MAX: {from_u64}");
	println!("   🔢 From 42u32: {from_u32}");

	// 3. Real Neo N3 network data conversion (env-gated)
	println!("\n3️⃣ Real Neo N3 Network Data Conversion");

	if let Ok(rpc_url) = std::env::var("NEO_RPC_URL") {
		let provider = HttpProvider::new(rpc_url.as_str())?;
		let client = RpcClient::new(provider);

		if let Ok(_block_count) = client.get_block_count().await {
			println!("   ✅ Connected to Neo RPC");

			// Get GAS total supply and convert to different formats
			let gas = FungibleTokenContract::new(&Token::GAS.contract_hash(), Some(&client));
			let total_supply = gas.get_total_supply_exact().await?;
			let supply_u256 = U256::from_dec_str(&total_supply.to_string())?;
			println!("   ⛽ GAS Total Supply Conversions:");
			println!("       Raw value: {supply_u256}");
			if let Some(supply) = safe_convert_to_u64(supply_u256) {
				println!("       As u64: {supply}");
			}
			println!("       Human readable: {} GAS", convert_to_token_amount(supply_u256, 8));
			println!("       Hex: 0x{supply_u256:x}");
			println!("       Scientific (approximate): {:.2e}", safe_convert_to_f64(supply_u256));
			let bytes = supply_u256.to_big_endian();
			println!("       As bytes (first 8): {:?}...", &bytes[..8]);
		}
	} else {
		println!("   ℹ️ Set NEO_RPC_URL to run the live network conversion (skipped).");
	}

	// 4. Safe conversion patterns
	println!("\n4️⃣ Safe Conversion Patterns");

	// Large number that might overflow smaller types
	let large_number = U256::from(u64::MAX) * U256::from(1000u64);
	println!("   🔢 Large number: {large_number}");

	// Safe conversion to u64 with overflow check
	match safe_convert_to_u64(large_number) {
		Some(value) => println!("   ✅ Safe u64 conversion: {value}"),
		None => println!("   ⚠️ Number too large for u64, value: {large_number}"),
	}

	// Safe conversion to f64 with precision warning
	let as_f64 = safe_convert_to_f64(large_number);
	println!("   🔄 As f64 (may lose precision): {as_f64:.2e}");

	// Conversion for display purposes
	let display_value = convert_for_display(large_number);
	println!("   👁️ Display format: {display_value}");

	// 5. Token amount conversions
	println!("\n5️⃣ Token Amount Conversions");

	// Convert user input to token amount
	let user_input = "123.45678900"; // User wants to send 123.45678900 tokens
	let token_amount = parse_token_amount(user_input, 8)?;
	println!("   📝 User input '{user_input}' -> {token_amount}");

	// Convert back to display
	let back_to_display = convert_to_token_amount(token_amount, 8);
	println!("   🔄 Back to display: {back_to_display}");

	// Different decimal places (like different tokens)
	let custom_decimals = parse_token_amount("1000.123", 3)?;
	println!("   🎯 Custom decimals (3): {custom_decimals}");
	println!("   🎯 Back to display: {}", convert_to_token_amount(custom_decimals, 3));

	// 6. Gas and fee conversions
	println!("\n6️⃣ Gas and Fee Conversions");

	// Convert GAS amounts for fee calculations
	let base_fee_gas = parse_token_amount("0.001", 8)?; // 0.001 GAS
	let size_fee_gas = parse_token_amount("0.00025", 8)?; // 0.00025 GAS
	let total_fee = base_fee_gas + size_fee_gas;

	println!("   💵 Base fee: {base_fee_gas} ({})", convert_to_token_amount(base_fee_gas, 8));
	println!("   📏 Size fee: {size_fee_gas} ({})", convert_to_token_amount(size_fee_gas, 8));
	println!("   💰 Total fee: {total_fee} ({} GAS)", convert_to_token_amount(total_fee, 8));

	// Convert to different units
	println!("   📊 Total fee in datoshi: {total_fee}");
	println!(
		"   📊 Same GAS amount in Neo X base units: {}",
		total_fee * U256::from(10_000_000_000u64)
	);

	// 7. Boundary and edge case conversions
	println!("\n7️⃣ Boundary and Edge Case Conversions");

	// Zero conversion
	let zero = U256::zero();
	println!("   🔢 Zero conversions:");
	println!("       As u64: {}", zero.as_u64());
	println!("       As string: {zero}");
	println!("       Display: {} tokens", convert_to_token_amount(zero, 8));

	// Maximum values
	let max_u64_in_u256 = U256::from(u64::MAX);
	let max_u256 = U256::max_value();

	println!("   🔢 Maximum value conversions:");
	println!("       u64::MAX in U256: {max_u64_in_u256}");
	println!("       U256::MAX (truncated): {:.30}...", max_u256.to_string());

	// One unit conversions
	let one_token = U256::from(100_000_000u64); // 1 token with 8 decimals
	println!(
		"   🔢 One token (8 decimals): {one_token} -> {}",
		convert_to_token_amount(one_token, 8)
	);

	println!("\n✅ Big number conversion example completed!");
	println!("💡 Keep exact integer amounts for arithmetic. Use rounded values only for display.");

	Ok(())
}

/// Safely convert U256 to u64, returning None if overflow would occur
fn safe_convert_to_u64(value: U256) -> Option<u64> {
	if value <= U256::from(u64::MAX) { Some(value.as_u64()) } else { None }
}

/// Convert U256 to f64 for display (may lose precision)
fn safe_convert_to_f64(value: U256) -> f64 {
	// Convert to string and then to f64 for better precision
	// This is safer than direct conversion for very large numbers
	if value.is_zero() {
		0.0
	} else if value <= U256::from(u64::MAX) {
		value.as_u64() as f64
	} else {
		// For very large numbers, use scientific notation approach
		let string_val = value.to_string();
		string_val.parse::<f64>().unwrap_or(f64::INFINITY)
	}
}

/// Convert large numbers to human-readable display format
fn convert_for_display(value: U256) -> String {
	if value.is_zero() {
		"0".to_string()
	} else if value < U256::from(1_000u64) {
		value.to_string()
	} else if value < U256::from(1_000_000u64) {
		format!("{:.1}K", value.as_u64() as f64 / 1_000.0)
	} else if value < U256::from(1_000_000_000u64) {
		format!("{:.1}M", value.as_u64() as f64 / 1_000_000.0)
	} else {
		format!("{:.1}B", safe_convert_to_f64(value) / 1_000_000_000.0)
	}
}

/// Parse exactly and reject nonzero fractional digits beyond the token scale.
fn parse_token_amount(amount_str: &str, decimals: u8) -> Result<U256, Box<dyn std::error::Error>> {
	let amount = DecimalAmount::parse(amount_str, decimals)?;
	Ok(U256::from_dec_str(amount.raw())?)
}

/// Place the decimal point without constructing 10^decimals in U256.
fn convert_to_token_amount(amount: U256, decimals: u8) -> String {
	DecimalAmount::try_from_raw(amount.to_string(), decimals)
		.expect("U256 always formats as unsigned base-10 digits")
		.to_string()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn full_width_values_round_trip_at_all_token_scales() {
		for amount in [U256::zero(), U256::one(), U256::max_value()] {
			for decimals in [0, 8, 18, 78, 255] {
				let text = convert_to_token_amount(amount, decimals);
				assert_eq!(parse_token_amount(&text, decimals).unwrap(), amount);
			}
		}
		assert_eq!(convert_to_token_amount(U256::from(1000), 0), "1000");
		assert_eq!(convert_to_token_amount(U256::one(), 8), "0.00000001");
	}

	#[test]
	fn parsing_rejects_overflow_invalid_input_and_lost_precision() {
		for text in ["1.2.3", "1.000000001", "1.1234567é", "-1"] {
			assert!(parse_token_amount(text, 8).is_err());
		}
		assert!(parse_token_amount("0.1", 0).is_err());
		assert!(parse_token_amount(&U256::max_value().to_string(), 1).is_err());
	}

	#[test]
	fn abbreviated_display_handles_values_beyond_u64() {
		let large = U256::from(u64::MAX) * U256::from(1000);
		assert_eq!(safe_convert_to_u64(large), None);
		assert!(convert_for_display(large).ends_with('B'));
	}
}
