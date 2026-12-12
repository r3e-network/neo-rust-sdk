use std::{collections::HashMap, fmt};

use crate::{
	Address, AddressOrScriptHash, Base64Encode, ContractParameterType, ScriptHashExtension,
	StringExt,
	builder::VerificationScript,
	neo_protocol::Account,
	neo_wallets::{NEP6Contract, NEP6Parameter, WalletError},
};
use getset::{Getters, Setters};
use p256::elliptic_curve::zeroize::Zeroize;
use primitive_types::H160;
use serde::{Deserialize, Serialize};

/// Represents an account in the NEP-6 format.
#[derive(Clone, Serialize, Deserialize, Getters, Setters)]
pub struct NEP6Account {
	/// The address of the account.
	#[getset(get = "pub")]
	#[serde(rename = "address")]
	pub address: Address,

	/// An optional label for the account.
	#[getset(get = "pub")]
	#[serde(skip_serializing_if = "Option::is_none")]
	#[serde(rename = "label")]
	pub label: Option<String>,

	/// Indicates whether the account is set as default.
	#[getset(get = "pub")]
	#[serde(default)]
	#[serde(rename = "isDefault")]
	pub is_default: bool,

	/// Indicates whether the account is locked.
	#[getset(get = "pub")]
	#[serde(rename = "lock")]
	pub lock: bool,

	/// An optional private key associated with the account.
	#[getset(get = "pub")]
	#[serde(skip_serializing_if = "Option::is_none")]
	#[serde(rename = "key")]
	pub key: Option<String>,

	/// An optional NEP-6 contract associated with the account.
	#[getset(get = "pub")]
	#[serde(skip_serializing_if = "Option::is_none")]
	#[serde(rename = "contract")]
	pub contract: Option<NEP6Contract>,

	/// An optional additional data associated with the account.
	#[getset(get = "pub")]
	#[serde(skip_serializing_if = "Option::is_none")]
	#[serde(
		rename = "extra",
		default,
		deserialize_with = "crate::neo_wallets::wallet::nep6wallet::deserialize_extra_map"
	)]
	pub extra: Option<HashMap<String, String>>,
}

impl fmt::Debug for NEP6Account {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("NEP6Account")
			.field("address", &self.address)
			.field("label", &self.label)
			.field("is_default", &self.is_default)
			.field("lock", &self.lock)
			.field("has_key", &self.key.is_some())
			.field("contract", &self.contract)
			.field("extra", &self.extra.as_ref().map(|m| m.len()))
			.finish()
	}
}

impl NEP6Account {
	/// Creates a new NEP-6 account with the given parameters.
	///
	/// # Arguments
	///
	/// * `address` - The address of the account.
	/// * `label` - An optional label for the account.
	/// * `is_default` - Indicates whether the account is set as default.
	/// * `lock` - Indicates whether the account is locked.
	/// * `key` - An optional private key associated with the account.
	/// * `contract` - An optional NEP-6 contract associated with the account.
	/// * `extra` - An optional additional data associated with the account.
	///
	/// # Example
	///
	/// ```
	/// use std::collections::HashMap;
	/// use neo3::prelude::*;
	///
	/// let address = "example_address".to_string();
	/// let label = Some("My Account".to_string());
	/// let is_default = true;
	/// let lock = false;
	/// let key = Some("example_private_key".to_string());
	/// let contract = None; // NEP6Contract::new() is not directly available
	/// let extra = Some(HashMap::new());
	///
	/// let account = wallets::NEP6Account::new(address, label, is_default, lock, key, contract, extra);
	/// ```
	pub fn new(
		address: Address,
		label: Option<String>,
		is_default: bool,
		lock: bool,
		key: Option<String>,
		contract: Option<NEP6Contract>,
		extra: Option<HashMap<String, String>>,
	) -> Self {
		Self { address, label, is_default, lock, key, contract, extra }
	}

	/// Converts an `Account` into a `NEP6Account`.
	///
	/// # Arguments
	///
	/// * `account` - The account to convert.
	///
	/// # Errors
	///
	/// Returns a `WalletError` if there is an issue converting the account.
	///
	/// # Example
	///
	/// ```
	/// use neo3::prelude::*;
	/// use neo3::neo_protocol::AccountTrait;
	///
	/// let account = protocol::Account::create().unwrap();
	/// let nep6_account = wallets::NEP6Account::from_account(&account);
	/// ```
	pub fn from_account(account: &Account) -> Result<NEP6Account, WalletError> {
		if account.key_pair.is_some() && account.encrypted_private_key.is_none() {
			return Err(WalletError::AccountState(
				"Account private key is available but not encrypted.".to_string(),
			));
		}

		let mut parameters = Vec::new();
		if let Some(verification_script) = &account.verification_script {
			if let Some((threshold, _)) = verification_script.multi_sig_parameters() {
				for i in 0..threshold {
					parameters.push(NEP6Parameter {
						param_name: format!("signature{i}"),
						param_type: ContractParameterType::Signature,
					});
				}
			} else if verification_script.is_single_sig() {
				parameters.push(NEP6Parameter {
					param_name: "signature".to_string(),
					param_type: ContractParameterType::Signature,
				});
			}
		}

		let contract = if !parameters.is_empty() {
			Some(NEP6Contract {
				script: account
					.verification_script
					.as_ref()
					.map(|script| script.script().to_base64()),
				is_deployed: false,
				nep6_parameters: parameters,
			})
		} else {
			None
		};

		Ok(NEP6Account {
			address: account.address_or_scripthash.address().clone(),
			label: account.label.clone(),
			is_default: account.is_default,
			lock: account.is_locked,
			key: account.encrypted_private_key.clone(),
			contract,
			extra: None,
		})
	}

	/// Converts a `NEP6Account` into an `Account`.
	///
	/// Accounts with an address or contract verification script are converted directly.
	/// Encrypted-key-only accounts are also accepted and use a temporary script hash until
	/// [`crate::neo_protocol::AccountTrait::decrypt_private_key`] derives the real single-signature state. Truly
	/// incomplete accounts without address, contract script, or encrypted key return an error.
	///
	/// # Errors
	///
	/// Returns a `WalletError` if there is an issue converting the account.
	///
	/// # Example
	///
	/// ```
	/// use neo3::prelude::*;
	/// # let nep6_account = wallets::NEP6Account::new(String::new(), None, false, false, None, None, None);
	/// let account = nep6_account.to_account();
	/// ```
	pub fn to_account(&self) -> Result<Account, WalletError> {
		let verification_script = self
			.contract
			.as_ref()
			.and_then(|c| c.script.as_ref())
			.map(|encoded| {
				encoded.base64_decoded().map(VerificationScript::from).map_err(|e| {
					WalletError::AccountState(format!("Failed to decode base64 script: {e}"))
				})
			})
			.transpose()?;
		let (signing_threshold, nr_of_participants) =
			match verification_script.as_ref().and_then(VerificationScript::multi_sig_parameters) {
				Some((threshold, keys)) => (Some(threshold as u32), Some(keys.len() as u32)),
				None => (None, None),
			};

		let script_hash = if self.address.is_empty() {
			if let Some(script) = verification_script.as_ref() {
				H160::from_script(script.script())
			} else if self.key.is_some() {
				H160::zero()
			} else {
				return Err(WalletError::AccountState(
					"NEP6 account is missing both address and verification script".to_string(),
				));
			}
		} else {
			let hash = H160::from_address(&self.address).map_err(|e| {
				WalletError::AccountState(format!("Invalid address '{}': {e}", self.address))
			})?;
			// A deployed contract is identified by its deployment hash. A local
			// verification script must hash to the address carried by the wallet.
			if self.contract.as_ref().is_some_and(|c| !c.is_deployed)
				&& let Some(script) = verification_script.as_ref()
				&& !script.script().is_empty()
				&& script.hash() != hash
			{
				return Err(WalletError::AccountState(
					"Verification script does not match the NEP-6 account address".into(),
				));
			}
			hash
		};

		Ok(Account {
			key_pair: None,
			address_or_scripthash: AddressOrScriptHash::ScriptHash(script_hash),
			label: self.label.clone(),
			verification_script,
			is_default: self.is_default,
			is_locked: self.lock,
			encrypted_private_key: self.key.clone(),
			signing_threshold,
			nr_of_participants,
			wallet: None,
		})
	}
}

impl PartialEq for NEP6Account {
	/// Checks if two `NEP6Account` instances are equal based on their addresses.
	///
	/// # Example
	///
	/// ```
	///
	/// use neo3::prelude::*;
	///
	/// let account1 = wallets::NEP6Account::new(String::new(), None, false, false, None, None, None);
	/// let account2 = wallets::NEP6Account::new(String::new(), None, false, false, None, None, None);
	/// assert_eq!(account1, account2);
	/// ```
	fn eq(&self, other: &Self) -> bool {
		self.address == other.address
	}
}

impl Drop for NEP6Account {
	fn drop(&mut self) {
		// Zeroize the encrypted private key to prevent sensitive data
		// from lingering in memory after the account is dropped.
		if let Some(ref mut key) = self.key {
			key.zeroize();
		}
	}
}

#[cfg(test)]
mod tests {
	use crate::{
		ContractParameterType,
		config::TestConstants,
		crypto::{KeyPair, KeyPairExt, Secp256r1PrivateKey, Secp256r1PublicKey},
		neo_clients::ProviderError,
		neo_protocol::{Account, AccountTrait, NEP2},
		neo_types::Base64Encode,
		neo_wallets::NEP6Account,
	};

	#[test]
	fn test_decrypt_with_standard_scrypt_params() {
		let private_key_bytes = hex::decode(TestConstants::DEFAULT_ACCOUNT_PRIVATE_KEY)
			.expect("Should be able to decode valid hex in test");
		let private_key = Secp256r1PrivateKey::from_bytes(&private_key_bytes)
			.expect("Should be able to create private key from valid bytes in test");

		// Create a key pair and encrypt it with current parameters
		let key_pair = KeyPair::from_private_key(&private_key_bytes)
			.expect("Should be able to create key pair from valid bytes in test");
		let encrypted_key = NEP2::encrypt(TestConstants::DEFAULT_ACCOUNT_PASSWORD, &key_pair)
			.expect("Should be able to encrypt key pair");

		let nep6_account =
			NEP6Account::new("".to_string(), None, true, false, Some(encrypted_key), None, None);

		let mut account = nep6_account
			.to_account()
			.expect("Should be able to convert NEP6Account to Account in test");

		account
			.decrypt_private_key(TestConstants::DEFAULT_ACCOUNT_PASSWORD)
			.expect("Should be able to decrypt private key with correct password in test");

		assert_eq!(
			account
				.key_pair
				.clone()
				.expect("Key pair should be present after decryption")
				.private_key_bytes()
				.unwrap()
				.to_vec(),
			private_key.to_raw_bytes().to_vec()
		);

		// Decrypt again
		account
			.decrypt_private_key(TestConstants::DEFAULT_ACCOUNT_PASSWORD)
			.expect("Should be able to decrypt private key with correct password in test");
		assert_eq!(
			account
				.key_pair
				.clone()
				.expect("Key pair should be present after decryption")
				.private_key(),
			&private_key.to_raw_bytes()
		);
	}

	#[test]
	fn test_decrypt_encrypted_only_account_repairs_script_hash() {
		let private_key_bytes = hex::decode(TestConstants::DEFAULT_ACCOUNT_PRIVATE_KEY)
			.expect("Should be able to decode valid hex in test");
		let _private_key = Secp256r1PrivateKey::from_bytes(&private_key_bytes)
			.expect("Should be able to create private key from valid bytes in test");

		let key_pair = KeyPair::from_private_key(&private_key_bytes)
			.expect("Should be able to create key pair from valid bytes in test");
		let encrypted_key = NEP2::encrypt(TestConstants::DEFAULT_ACCOUNT_PASSWORD, &key_pair)
			.expect("Should be able to encrypt key pair");

		let nep6_account =
			NEP6Account::new(String::new(), None, true, false, Some(encrypted_key), None, None);

		let mut account = nep6_account
			.to_account()
			.expect("Should be able to convert encrypted-only NEP6Account to Account in test");

		account
			.decrypt_private_key(TestConstants::DEFAULT_ACCOUNT_PASSWORD)
			.expect("Should be able to decrypt private key with correct password in test");

		assert_eq!(account.get_script_hash(), KeyPairExt::get_script_hash(&key_pair));
	}

	#[test]
	fn test_load_account_from_nep6() {
		let data = include_str!("../../../test_resources/wallet/account.json");
		let nep6_account: NEP6Account = serde_json::from_str(data)
			.expect("Should be able to deserialize valid NEP6Account JSON in test");

		let account = nep6_account
			.to_account()
			.expect("Should be able to convert NEP6Account to Account in test");

		assert!(!account.is_default);
		assert!(!account.is_locked);
		assert_eq!(
			account.address_or_scripthash().address(),
			TestConstants::DEFAULT_ACCOUNT_ADDRESS
		);
		assert_eq!(
			account
				.encrypted_private_key()
				.clone()
				.expect("Encrypted private key should be present"),
			TestConstants::DEFAULT_ACCOUNT_ENCRYPTED_PRIVATE_KEY
		);

		assert_eq!(
			account
				.verification_script
				.as_ref()
				.expect("Verification script should be present")
				.script(),
			&hex::decode(TestConstants::DEFAULT_ACCOUNT_VERIFICATION_SCRIPT)
				.expect("Should be able to decode valid verification script hex in test")
		);
	}

	#[test]
	fn test_load_multi_sig_account_from_nep6() {
		let data = include_str!("../../../test_resources/wallet/multiSigAccount.json");
		let nep6_account: NEP6Account = serde_json::from_str(data)
			.expect("Should be able to deserialize valid NEP6Account JSON in test");

		let account = nep6_account
			.to_account()
			.expect("Should be able to convert NEP6Account to Account in test");

		assert!(!account.is_default);
		assert!(!account.is_locked);
		assert_eq!(
			account.address_or_scripthash().address(),
			TestConstants::COMMITTEE_ACCOUNT_ADDRESS
		);
		assert_eq!(
			account
				.verification_script()
				.clone()
				.expect("Verification script should be present")
				.script(),
			&hex::decode(TestConstants::COMMITTEE_ACCOUNT_VERIFICATION_SCRIPT)
				.expect("Should be able to decode valid verification script hex in test")
		);
		assert_eq!(
			account
				.get_nr_of_participants()
				.expect("Should be able to get number of participants"),
			1
		);
		assert_eq!(
			account
				.get_signing_threshold()
				.expect("Should be able to get signing threshold"),
			1
		);
	}

	#[test]
	fn test_to_nep6_account_with_only_an_address() {
		let account = Account::from_address(TestConstants::DEFAULT_ACCOUNT_ADDRESS)
			.expect("Should be able to create account from valid address in test");

		let nep6_account = account
			.to_nep6_account()
			.expect("Should be able to convert Account to NEP6Account in test");

		assert!(nep6_account.contract().is_none());
		assert!(!nep6_account.is_default());
		assert!(!nep6_account.lock());
		assert_eq!(nep6_account.address(), TestConstants::DEFAULT_ACCOUNT_ADDRESS);
		assert_eq!(
			nep6_account.label().clone().expect("Label should be present in test"),
			TestConstants::DEFAULT_ACCOUNT_ADDRESS
		);
		assert!(nep6_account.extra().is_none());
	}

	#[test]
	fn test_to_account_rejects_missing_address_and_contract_script() {
		let nep6_account = NEP6Account::new(String::new(), None, false, false, None, None, None);

		let result = nep6_account.to_account();
		assert!(result.is_err());
	}

	#[test]
	fn test_to_nep6_account_with_unecrypted_private_key() {
		let account = Account::from_wif(TestConstants::DEFAULT_ACCOUNT_WIF)
			.expect("Should be able to create account from valid WIF in test");

		let err = account.to_nep6_account().unwrap_err();

		assert_eq!(
			err,
			ProviderError::IllegalState(
				"Account private key is available but not encrypted.".to_string()
			)
		);
	}

	#[test]
	fn test_to_nep6_account_with_ecrypted_private_key() {
		let mut account = Account::from_wif(TestConstants::DEFAULT_ACCOUNT_WIF)
			.expect("Should be able to create account from valid WIF in test");
		account
			.encrypt_private_key("neo")
			.expect("Should be able to encrypt private key with password in test");

		let nep6_account = account
			.to_nep6_account()
			.expect("Should be able to convert Account to NEP6Account in test");

		assert_eq!(
			nep6_account
				.contract()
				.clone()
				.expect("Contract should be present")
				.script()
				.clone()
				.expect("Script should be present"),
			TestConstants::DEFAULT_ACCOUNT_VERIFICATION_SCRIPT.to_string().to_base64()
		);

		// Instead of comparing exact encrypted value, verify that:
		// 1. There is an encrypted key
		// 2. It can be decrypted back to the original private key
		let encrypted_key = nep6_account.key().clone().expect("Key should be present");
		assert!(!encrypted_key.is_empty());
		assert!(encrypted_key.starts_with("6P")); // NEP-2 encrypted keys start with "6P"

		// Verify we can decrypt it back
		let mut account_from_nep6 = nep6_account
			.to_account()
			.expect("Should be able to convert NEP6Account to Account");
		account_from_nep6
			.decrypt_private_key("neo")
			.expect("Should be able to decrypt with correct password");

		// Verify the decrypted private key matches the original
		let original_private_key =
			hex::decode(TestConstants::DEFAULT_ACCOUNT_PRIVATE_KEY).expect("Should decode hex");
		assert_eq!(
			account_from_nep6
				.key_pair
				.as_ref()
				.expect("Key pair should be present")
				.private_key_bytes()
				.unwrap()
				.to_vec(),
			original_private_key
		);

		assert!(!nep6_account.is_default());
		assert!(!nep6_account.lock());
		assert_eq!(nep6_account.address(), TestConstants::DEFAULT_ACCOUNT_ADDRESS);
		assert_eq!(
			nep6_account.label().clone().expect("Label should be present in test"),
			TestConstants::DEFAULT_ACCOUNT_ADDRESS
		);
	}

	#[test]
	fn test_to_nep6_account_with_muliti_sig_account() {
		let public_key = Secp256r1PublicKey::from_bytes(
			&hex::decode(TestConstants::DEFAULT_ACCOUNT_PUBLIC_KEY)
				.expect("Should be able to decode valid public key hex in test"),
		)
		.expect("Should be able to create public key from valid bytes in test");
		let account = Account::multi_sig_from_public_keys(&mut [public_key], 1)
			.expect("Should be able to create multi-sig account from valid public key in test");
		let nep6_account = account
			.to_nep6_account()
			.expect("Should be able to convert Account to NEP6Account in test");

		assert_eq!(
			nep6_account
				.contract()
				.clone()
				.expect("Contract should be present")
				.script()
				.clone()
				.expect("Script should be present"),
			TestConstants::COMMITTEE_ACCOUNT_VERIFICATION_SCRIPT.to_string().to_base64()
		);
		assert!(!nep6_account.is_default());
		assert!(!nep6_account.lock());
		assert_eq!(nep6_account.address(), TestConstants::COMMITTEE_ACCOUNT_ADDRESS);
		assert_eq!(
			nep6_account.label().clone().expect("Label should be present"),
			TestConstants::COMMITTEE_ACCOUNT_ADDRESS
		);
		assert!(nep6_account.key().is_none());
		assert_eq!(
			nep6_account
				.contract()
				.clone()
				.expect("Contract should be present")
				.nep6_parameters()[0]
				.param_name(),
			"signature0"
		);
		assert_eq!(
			nep6_account
				.contract()
				.clone()
				.expect("Contract should be present")
				.nep6_parameters()[0]
				.param_type(),
			&ContractParameterType::Signature
		);
	}

	#[test]
	fn nep6_checks_local_verification_script_against_the_account_address() {
		let account =
			Account::from_public_key(&KeyPair::generate().unwrap().public_key_ref()).unwrap();
		let mut entry = NEP6Account::from_account(&account).unwrap();
		assert_eq!(entry.to_account().unwrap().get_script_hash(), account.get_script_hash());
		entry.address = Account::create().unwrap().get_address();
		assert!(entry.to_account().is_err());
		entry.contract.as_mut().unwrap().is_deployed = true;
		assert!(entry.to_account().is_ok());
	}

	#[test]
	fn test_nep6_from_account_and_to_account_round_trip() {
		let kp = KeyPair::generate().unwrap();
		let mut account = Account::from_key_pair(kp, None, None).unwrap();
		let fast_params = scrypt::Params::new(4, 8, 1).unwrap();
		account.encrypt_private_key_with_params("test-pass", &fast_params).unwrap();
		let nep6 = NEP6Account::from_account(&account).unwrap();
		let restored = nep6.to_account().unwrap();

		assert_eq!(restored.get_script_hash(), account.get_script_hash());
		assert_eq!(restored.verification_script, account.verification_script);
		assert_eq!(restored.encrypted_private_key, account.encrypted_private_key);
	}

	#[test]
	fn test_nep6_account_deserializes_mixed_extra_values() {
		let json = serde_json::json!({
			"address": "NLnyLtep7jwyq1qhNPkwXbJpurC4jUT8ke",
			"isDefault": false,
			"lock": false,
			"extra": {
				"index": 7,
				"hardware": true,
				"note": "ledger"
			}
		});
		let account: NEP6Account = serde_json::from_value(json).unwrap();
		let extra = account.extra().as_ref().unwrap();
		assert_eq!(extra.get("index").map(String::as_str), Some("7"));
		assert_eq!(extra.get("hardware").map(String::as_str), Some("true"));
		assert_eq!(extra.get("note").map(String::as_str), Some("ledger"));
	}
}
