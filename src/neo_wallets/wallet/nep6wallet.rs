use std::collections::HashMap;

use crate::{ScryptParamsDef, neo_wallets::NEP6Account};
use getset::{CopyGetters, Getters};
use serde::{Deserialize, Deserializer, Serialize};

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
	T: Default + Deserialize<'de>,
	D: Deserializer<'de>,
{
	let opt = Option::deserialize(deserializer)?;
	Ok(opt.unwrap_or_default())
}

pub(crate) fn deserialize_extra_map<'de, D>(
	deserializer: D,
) -> Result<Option<HashMap<String, String>>, D::Error>
where
	D: Deserializer<'de>,
{
	let opt = Option::<serde_json::Map<String, serde_json::Value>>::deserialize(deserializer)?;
	Ok(opt.map(|map| {
		map.into_iter()
			.map(|(k, v)| {
				let s = match v {
					serde_json::Value::String(s) => s,
					other => other.to_string(),
				};
				(k, s)
			})
			.collect()
	}))
}

/// Represents a NEP-6 wallet.
#[derive(Serialize, Deserialize, Clone, Getters, CopyGetters)]
#[getset(get = "pub", set = "pub")]
pub struct Nep6Wallet {
	/// The name of the wallet.
	#[serde(rename = "name", default, deserialize_with = "deserialize_null_default")]
	pub(crate) name: String,
	/// The version of the wallet.
	#[serde(rename = "version")]
	pub(crate) version: String,
	/// The scrypt parameters used for encryption.
	#[serde(rename = "scrypt")]
	pub(crate) scrypt: ScryptParamsDef,
	/// The accounts associated with the wallet.
	#[serde(rename = "accounts")]
	pub(crate) accounts: Vec<NEP6Account>,
	/// Additional data associated with the wallet.
	#[serde(rename = "extra", default, deserialize_with = "deserialize_extra_map")]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub(crate) extra: Option<HashMap<String, String>>,
}

impl Nep6Wallet {
	/// Creates a new NEP-6 wallet with the given parameters.
	///
	/// # Arguments
	///
	/// * `name` - The name of the wallet.
	/// * `version` - The version of the wallet.
	/// * `scrypt` - The scrypt parameters used for encryption.
	/// * `accounts` - The accounts associated with the wallet.
	/// * `extra` - Additional data associated with the wallet.
	///
	/// # Example
	///
	/// ```
	/// use std::collections::HashMap;
	/// use neo3::prelude::*;
	/// use neo3::ScryptParamsDef;
	///
	/// let name = "MyWallet".to_string();
	/// let version = "1.0".to_string();
	/// let scrypt = ScryptParamsDef::default();
	/// let accounts = vec![];
	/// let extra = Some(HashMap::new());
	///
	/// let wallet = wallets::Nep6Wallet::new(name, version, scrypt, accounts, extra);
	/// ```
	pub fn new(
		name: String,
		version: String,
		scrypt: ScryptParamsDef,
		accounts: Vec<NEP6Account>,
		extra: Option<HashMap<String, String>>,
	) -> Self {
		Self { name, version, scrypt, accounts, extra }
	}
}

#[cfg(test)]
mod tests {
	use crate::{ScryptParamsDef, neo_wallets::Nep6Wallet};
	use neo3::prelude::ContractParameterType;

	#[test]
	fn test_read_wallet() {
		let data = include_str!("../../../test_resources/wallet/wallet.json");
		let wallet: Nep6Wallet = serde_json::from_str(data)
			.expect("Should be able to deserialize valid Nep6Wallet JSON in test");

		assert_eq!(wallet.name, "Wallet");
		assert_eq!(wallet.version, "1.0");
		assert_eq!(wallet.scrypt, ScryptParamsDef::default());
		assert_eq!(wallet.accounts.len(), 2);

		let account1 = &wallet.accounts[0];

		assert_eq!(account1.address, "NLnyLtep7jwyq1qhNPkwXbJpurC4jUT8ke");
		assert_eq!(account1.label, Some("Account1".to_string()));
		assert!(account1.is_default);
		assert!(!account1.lock);
		assert_eq!(
			account1.key,
			Some("6PYVEi6ZGdsLoCYbbGWqoYef7VWMbKwcew86m5fpxnZRUD8tEjainBgQW1".to_string())
		);
		assert!(account1.extra.is_none());

		let contract1 =
			account1.contract.as_ref().expect("Contract should be present in test account1");

		assert_eq!(
			contract1.script,
			Some("DCECJJQloGtaH45hM/x5r6LCuEML+TJyl/F2dh33no2JKcULQZVEDXg=".to_string())
		);
		assert!(!contract1.is_deployed);

		let parameter1 = &contract1.nep6_parameters[0];
		assert_eq!(parameter1.param_name, "signature".to_string());
		assert_eq!(parameter1.param_type, ContractParameterType::Signature);

		let account2 = &wallet.accounts[1];

		assert_eq!(account2.address, "NWcx4EfYdfqn5jNjDz8AHE6hWtWdUGDdmy".to_string());
		assert_eq!(account2.label, Some("Account2".to_string()));
		assert!(!account2.is_default);
		assert!(!account2.lock);
		assert_eq!(
			account2.key,
			Some("6PYSQWBqZE5oEFdMGCJ3xR7bz6ezz814oKE7GqwB9i5uhtUzkshe9B6YGB".to_string())
		);
		assert!(account2.extra.is_none());

		let contract2 =
			account2.contract.as_ref().expect("Contract should be present in test account2");

		assert_eq!(
			contract2.script,
			Some("DCEDHMqqRt98SU9EJpjIwXwJMR42FcLcBCy9Ov6rpg+kB0ALQZVEDXg=".to_string())
		);
		assert!(!contract2.is_deployed);

		let parameter2 = &contract2.nep6_parameters[0];
		assert_eq!(parameter2.param_name, "signature".to_string());
		assert_eq!(parameter2.param_type, ContractParameterType::Signature);
	}

	#[test]
	fn test_nep6_wallet_allows_null_name_and_mixed_extra_values() {
		let json = serde_json::json!({
			"name": null,
			"version": "1.0",
			"scrypt": ScryptParamsDef::default(),
			"accounts": [],
			"extra": {
				"count": 3,
				"active": true,
				"tag": "main",
				"meta": { "a": 1 }
			}
		});
		let wallet: Nep6Wallet = serde_json::from_value(json).unwrap();
		assert_eq!(wallet.name(), "");
		let extra = wallet.extra().as_ref().unwrap();
		assert_eq!(extra.get("count").map(String::as_str), Some("3"));
		assert_eq!(extra.get("active").map(String::as_str), Some("true"));
		assert_eq!(extra.get("tag").map(String::as_str), Some("main"));
		assert_eq!(extra.get("meta").map(String::as_str), Some("{\"a\":1}"));
	}
}
