//! `getunclaimedgas` result; the node's RPC client owns the wire type.

pub use neo3_rpc_client::models::RpcUnclaimedGas as UnclaimedGas;

/// Sums unclaimed GAS over the accounts of a wallet.
pub trait UnclaimedGasExt: Sized {
	/// Adds `other` to `self`, keeping `self`'s address.
	///
	/// The amounts are summed as exact decimals: a node reports GAS as a
	/// decimal string such as `1.00000001`, which no integer type holds.
	fn summed(self, other: Self) -> Self;
}

/// GAS amounts are summed in units of 10^-18, far below the 10^-8 of GAS.
const SCALE: i128 = 1_000_000_000_000_000_000;

/// Reads a non-negative decimal amount into `SCALE` units.
fn to_units(text: &str) -> Option<i128> {
	let (integral, fractional) = text.split_once('.').unwrap_or((text, ""));
	if fractional.len() > 18
		|| !integral.bytes().chain(fractional.bytes()).all(|b| b.is_ascii_digit())
	{
		return None;
	}
	let integral = if integral.is_empty() { 0 } else { integral.parse::<i128>().ok()? };
	let fractional = if fractional.is_empty() {
		0
	} else {
		fractional.parse::<i128>().ok()? * 10i128.pow((18 - fractional.len()) as u32)
	};
	integral.checked_mul(SCALE)?.checked_add(fractional)
}

/// Renders `SCALE` units as a decimal with no trailing fraction zeros.
fn from_units(units: i128) -> String {
	let mut text = format!("{}.{:0>18}", units / SCALE, units % SCALE);
	while text.ends_with('0') {
		text.pop();
	}
	if text.ends_with('.') {
		text.pop();
	}
	text
}

impl UnclaimedGasExt for UnclaimedGas {
	fn summed(self, other: Self) -> Self {
		let total =
			to_units(&self.unclaimed).unwrap_or(0) + to_units(&other.unclaimed).unwrap_or(0);
		Self {
			unclaimed: from_units(total),
			address: self.address, // Keep the original address
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn gas(unclaimed: &str) -> UnclaimedGas {
		UnclaimedGas {
			unclaimed: unclaimed.to_string(),
			address: "NQ7cbaBqX1p5quJDQr6b1qnBZBHae3mJzA".to_string(),
		}
	}

	#[test]
	fn unclaimed_gas_defaults_to_zero() {
		assert_eq!(UnclaimedGas::default().unclaimed, "");
	}

	#[test]
	fn unclaimed_gas_sums_integers() {
		let total = gas("5").summed(gas("7"));
		assert_eq!(total.unclaimed, "12");
		assert_eq!(total.address, "NQ7cbaBqX1p5quJDQr6b1qnBZBHae3mJzA");
	}

	#[test]
	fn unclaimed_gas_sums_decimals_exactly() {
		// A decimal report used to parse as 0 and vanish from the sum.
		assert_eq!(gas("1.00000001").summed(gas("1.00000001")).unclaimed, "2.00000002");
		assert_eq!(gas("0.0984060").summed(gas("1.5")).unclaimed, "1.598406");
	}

	#[test]
	fn unclaimed_gas_ignores_an_invalid_amount() {
		assert_eq!(gas("not-a-number").summed(gas("2")).unclaimed, "2");
	}

	#[test]
	fn unclaimed_gas_is_the_node_wire_form() {
		let rendered = serde_json::to_value(gas("1.00000001")).unwrap();
		assert_eq!(
			rendered,
			serde_json::json!({"unclaimed": "1.00000001", "address": "NQ7cbaBqX1p5quJDQr6b1qnBZBHae3mJzA"})
		);
	}
}
