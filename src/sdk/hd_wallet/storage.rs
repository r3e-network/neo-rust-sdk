//! Encrypted JSON serialization and key derivation storage for [`HDWallet`].

use bip39::Language;
use hmac::{Hmac, KeyInit, Mac};
use p256::elliptic_curve::zeroize::Zeroize;
use serde::{Deserialize, Serialize};
use sha2::Sha512;

use super::{DerivationBranch, DerivationPath, HDWallet};
use crate::neo_error::unified::{ErrorRecovery, NeoError};

const HD_WALLET_EXPORT_VERSION: u8 = 2;
const HD_WALLET_LEGACY_ECB_VERSION: u8 = 1;
const HD_WALLET_SALT_LEN: usize = 16;
const HD_WALLET_NONCE_LEN: usize = 16;
const HD_WALLET_KEY_MATERIAL_LEN: usize = 64;
const HD_WALLET_TAG_LEN: usize = 32;

/// Serializable wallet data
#[derive(Serialize, Deserialize)]
struct HDWalletData {
	mnemonic: String,
	#[serde(default)]
	passphrase: Option<String>,
	language: String,
	accounts: Vec<String>,
}

/// Encrypted HD wallet export format.
#[derive(Serialize, Deserialize)]
struct EncryptedHDWalletData {
	version: u8,
	scrypt: crate::neo_types::ScryptParamsDef,
	/// base64-encoded salt
	salt: String,
	/// base64-encoded AES-256-CTR nonce (version 2+)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	nonce: Option<String>,
	/// base64-encoded authentication tag (version 2+)
	#[serde(default, skip_serializing_if = "Option::is_none")]
	tag: Option<String>,
	/// base64-encoded ciphertext
	ciphertext: String,
}

impl HDWallet {
	/// Export wallet to encrypted JSON
	pub fn export_encrypted(&self, password: &str) -> Result<String, NeoError> {
		use base64::Engine;
		use base64::engine::general_purpose;
		use rand::RngCore;

		validate_non_empty_password(
			password,
			ErrorRecovery::new()
				.suggest("Provide a non-empty password")
				.suggest("Use a strong passphrase"),
		)?;

		let mut accounts: Vec<_> = self.accounts.keys().map(ToString::to_string).collect();
		accounts.sort_unstable();
		let wallet_data = HDWalletData {
			mnemonic: self.mnemonic_phrase.clone(),
			passphrase: self.passphrase.clone(),
			language: format!("{:?}", self.language),
			accounts,
		};

		let plaintext = zeroize::Zeroizing::new(serde_json::to_vec(&wallet_data).map_err(|e| {
			NeoError::Wallet {
				message: format!("Failed to serialize wallet: {e}"),
				source: Some(Box::new(e)),
				recovery: ErrorRecovery::new(),
			}
		})?);

		// Derive key using standard Neo scrypt parameters and random salt
		let scrypt_def = crate::neo_types::ScryptParamsDef::default();
		let params = parse_scrypt_params(&scrypt_def)?;

		let mut salt = [0u8; HD_WALLET_SALT_LEN];
		rand::rng().fill_bytes(&mut salt);

		let mut nonce = [0u8; HD_WALLET_NONCE_LEN];
		rand::rng().fill_bytes(&mut nonce);

		let mut key_material =
			derive_hd_wallet_key_material(password, &salt, &params, HD_WALLET_KEY_MATERIAL_LEN)?;
		let mut encryption_key = [0u8; 32];
		let mut mac_key = [0u8; 32];
		encryption_key.copy_from_slice(&key_material[..32]);
		mac_key.copy_from_slice(&key_material[32..]);

		let ciphertext = aes256_ctr_crypt(&encryption_key, &nonce, &plaintext)?;
		let tag = hd_wallet_auth_tag(
			HD_WALLET_EXPORT_VERSION,
			&scrypt_def,
			&salt,
			&nonce,
			&ciphertext,
			&mac_key,
		)?;

		key_material.zeroize();
		encryption_key.zeroize();
		mac_key.zeroize();

		let encrypted = EncryptedHDWalletData {
			version: HD_WALLET_EXPORT_VERSION,
			scrypt: scrypt_def,
			salt: general_purpose::STANDARD.encode(salt),
			nonce: Some(general_purpose::STANDARD.encode(nonce)),
			tag: Some(general_purpose::STANDARD.encode(tag)),
			ciphertext: general_purpose::STANDARD.encode(ciphertext),
		};

		serde_json::to_string_pretty(&encrypted).map_err(|e| NeoError::Wallet {
			message: format!("Failed to serialize encrypted wallet: {e}"),
			source: Some(Box::new(e)),
			recovery: ErrorRecovery::new(),
		})
	}

	/// Import wallet from encrypted JSON
	pub fn import_encrypted(json: &str, password: &str) -> Result<Self, NeoError> {
		use aes::cipher::{BlockDecryptMut, KeyInit, block_padding::Pkcs7};
		use scrypt::scrypt;

		type Aes256EcbDec = ecb::Decryptor<aes::Aes256>;

		// First try to parse as encrypted payload (new format).
		let encrypted_payload: Result<EncryptedHDWalletData, _> = serde_json::from_str(json);
		let wallet_data: HDWalletData = if let Ok(encrypted_payload) = encrypted_payload {
			validate_non_empty_password(
				password,
				ErrorRecovery::new().suggest("Provide the password used for export"),
			)?;

			let salt = decode_b64(&encrypted_payload.salt, "salt")?;
			let ciphertext = decode_b64(&encrypted_payload.ciphertext, "ciphertext")?;
			let params = parse_scrypt_params(&encrypted_payload.scrypt)?;

			let plaintext = match encrypted_payload.version {
				HD_WALLET_EXPORT_VERSION => {
					let nonce: [u8; HD_WALLET_NONCE_LEN] = decode_b64_fixed(
						encrypted_payload.nonce.as_deref(),
						"Missing nonce",
						"nonce",
						"Invalid nonce length",
					)?;
					let tag: [u8; HD_WALLET_TAG_LEN] = decode_b64_fixed(
						encrypted_payload.tag.as_deref(),
						"Missing authentication tag",
						"authentication tag",
						"Invalid authentication tag length",
					)?;

					let mut key_material = derive_hd_wallet_key_material(
						password,
						&salt,
						&params,
						HD_WALLET_KEY_MATERIAL_LEN,
					)?;
					let mut encryption_key = [0u8; 32];
					let mut mac_key = [0u8; 32];
					encryption_key.copy_from_slice(&key_material[..32]);
					mac_key.copy_from_slice(&key_material[32..]);

					verify_hd_wallet_auth_tag(
						HD_WALLET_EXPORT_VERSION,
						&encrypted_payload.scrypt,
						&salt,
						&nonce,
						&ciphertext,
						&mac_key,
						&tag,
					)?;

					let plaintext = zeroize::Zeroizing::new(aes256_ctr_crypt(
						&encryption_key,
						&nonce,
						&ciphertext,
					)?);
					key_material.zeroize();
					encryption_key.zeroize();
					mac_key.zeroize();
					plaintext
				},
				HD_WALLET_LEGACY_ECB_VERSION => {
					let mut key = [0u8; 32];
					scrypt(password.as_bytes(), &salt, &params, &mut key).map_err(|e| {
						NeoError::Wallet {
							message: format!("Failed to derive decryption key: {e}"),
							source: Some(Box::new(e)),
							recovery: ErrorRecovery::new().suggest("Check password correctness"),
						}
					})?;

					let mut buf = zeroize::Zeroizing::new(vec![0u8; ciphertext.len()]);
					let plaintext = Aes256EcbDec::new(&key.into())
						.decrypt_padded_b2b_mut::<Pkcs7>(&ciphertext, &mut buf)
						.map_err(|_| NeoError::Wallet {
							message: "AES decryption failed (wrong password?)".to_string(),
							source: None,
							recovery: ErrorRecovery::new()
								.suggest("Verify the password")
								.retryable(false),
						})?
						.to_vec();
					key.zeroize();
					zeroize::Zeroizing::new(plaintext)
				},
				version => {
					return Err(encrypted_wallet_error(format!(
						"Unsupported encrypted wallet version: {version}"
					)));
				},
			};

			let plaintext_str =
				zeroize::Zeroizing::new(String::from_utf8(plaintext.to_vec()).map_err(|e| {
					NeoError::Wallet {
						message: format!("Decrypted data is not valid UTF-8: {e}"),
						source: Some(Box::new(e)),
						recovery: ErrorRecovery::new(),
					}
				})?);

			serde_json::from_str::<HDWalletData>(&plaintext_str).map_err(|e| NeoError::Wallet {
				message: format!("Failed to deserialize wallet data: {e}"),
				source: Some(Box::new(e)),
				recovery: ErrorRecovery::new(),
			})?
		} else {
			// Backwards-compatible plaintext import.
			serde_json::from_str::<HDWalletData>(json).map_err(|e| NeoError::Wallet {
				message: format!("Failed to deserialize wallet: {e}"),
				source: Some(Box::new(e)),
				recovery: ErrorRecovery::new(),
			})?
		};

		let language = match wallet_data.language.as_str() {
			"English" => Language::English,
			"SimplifiedChinese" => Language::SimplifiedChinese,
			"TraditionalChinese" => Language::TraditionalChinese,
			"French" => Language::French,
			"Italian" => Language::Italian,
			"Japanese" => Language::Japanese,
			"Korean" => Language::Korean,
			"Spanish" => Language::Spanish,
			#[allow(unreachable_patterns)]
			_ => Language::English,
		};

		let mut wallet =
			Self::from_phrase(&wallet_data.mnemonic, wallet_data.passphrase.as_deref(), language)?;
		// Restore cached accounts based on stored derivation paths.
		let mut branch = DerivationBranch::default();
		for path in wallet_data.accounts {
			let path = DerivationPath::parse_path(&path, true)?;
			wallet.derive_at_path(path, &mut branch)?;
		}

		Ok(wallet)
	}
}

fn validate_non_empty_password(password: &str, recovery: ErrorRecovery) -> Result<(), NeoError> {
	if password.is_empty() {
		return Err(NeoError::Validation {
			message: "Password cannot be empty".to_string(),
			field: "password".to_string(),
			value: None,
			recovery,
		});
	}
	Ok(())
}

fn parse_scrypt_params(
	def: &crate::neo_types::ScryptParamsDef,
) -> Result<scrypt::Params, NeoError> {
	scrypt::Params::new(def.log_n, def.r, def.p).map_err(|e| NeoError::Wallet {
		message: format!("Invalid scrypt parameters: {e}"),
		source: None,
		recovery: ErrorRecovery::new(),
	})
}

fn decode_b64(encoded: &str, label: &str) -> Result<Vec<u8>, NeoError> {
	use base64::{Engine, engine::general_purpose};

	general_purpose::STANDARD
		.decode(encoded.as_bytes())
		.map_err(|e| NeoError::Wallet {
			message: format!("Invalid {label} encoding: {e}"),
			source: Some(Box::new(e)),
			recovery: ErrorRecovery::new(),
		})
}

fn decode_b64_fixed<const N: usize>(
	encoded: Option<&str>,
	missing_msg: &str,
	label: &str,
	length_msg: &str,
) -> Result<[u8; N], NeoError> {
	let encoded = encoded.ok_or_else(|| encrypted_wallet_error(missing_msg))?;
	decode_b64(encoded, label)?
		.try_into()
		.map_err(|_| encrypted_wallet_error(length_msg))
}

fn encrypted_wallet_error(message: impl Into<String>) -> NeoError {
	NeoError::Wallet { message: message.into(), source: None, recovery: ErrorRecovery::new() }
}

fn derive_hd_wallet_key_material(
	password: &str,
	salt: &[u8],
	params: &scrypt::Params,
	len: usize,
) -> Result<Vec<u8>, NeoError> {
	use scrypt::scrypt;

	let mut key_material = vec![0u8; len];
	scrypt(password.as_bytes(), salt, params, &mut key_material).map_err(|e| NeoError::Wallet {
		message: format!("Failed to derive wallet encryption key: {e}"),
		source: Some(Box::new(e)),
		recovery: ErrorRecovery::new()
			.suggest("Check password encoding")
			.suggest("Verify the password"),
	})?;

	Ok(key_material)
}

fn aes256_ctr_crypt(
	key: &[u8; 32],
	nonce: &[u8; HD_WALLET_NONCE_LEN],
	input: &[u8],
) -> Result<Vec<u8>, NeoError> {
	use aes::cipher::{BlockEncrypt, KeyInit};

	let cipher =
		aes::Aes256::new_from_slice(key).map_err(|_| encrypted_wallet_error("Invalid AES key"))?;
	let mut counter = *nonce;
	let mut output = Vec::with_capacity(input.len());

	for chunk in input.chunks(16) {
		let mut block = counter.into();
		cipher.encrypt_block(&mut block);

		for (byte, keystream) in chunk.iter().zip(block.iter()) {
			output.push(byte ^ keystream);
		}

		for byte in counter.iter_mut().rev() {
			let (next, overflow) = byte.overflowing_add(1);
			*byte = next;
			if !overflow {
				break;
			}
		}
	}

	Ok(output)
}

fn hd_wallet_auth_tag(
	version: u8,
	params: &crate::neo_types::ScryptParamsDef,
	salt: &[u8],
	nonce: &[u8; HD_WALLET_NONCE_LEN],
	ciphertext: &[u8],
	mac_key: &[u8; 32],
) -> Result<[u8; HD_WALLET_TAG_LEN], NeoError> {
	let mut mac = Hmac::<Sha512>::new_from_slice(mac_key)
		.map_err(|_| encrypted_wallet_error("Invalid wallet authentication key"))?;
	mac.update(&[version]);
	mac.update(&[params.log_n]);
	mac.update(&params.r.to_be_bytes());
	mac.update(&params.p.to_be_bytes());
	mac.update(salt);
	mac.update(nonce);
	mac.update(ciphertext);

	let digest = mac.finalize().into_bytes();
	let mut tag = [0u8; HD_WALLET_TAG_LEN];
	tag.copy_from_slice(&digest[..HD_WALLET_TAG_LEN]);
	Ok(tag)
}

fn verify_hd_wallet_auth_tag(
	version: u8,
	params: &crate::neo_types::ScryptParamsDef,
	salt: &[u8],
	nonce: &[u8; HD_WALLET_NONCE_LEN],
	ciphertext: &[u8],
	mac_key: &[u8; 32],
	tag: &[u8; HD_WALLET_TAG_LEN],
) -> Result<(), NeoError> {
	let expected = hd_wallet_auth_tag(version, params, salt, nonce, ciphertext, mac_key)?;
	let diff = expected
		.iter()
		.zip(tag.iter())
		.fold(0u8, |acc, (expected, actual)| acc | (expected ^ actual));

	if diff == 0 {
		Ok(())
	} else {
		Err(NeoError::Wallet {
			message: "Encrypted wallet authentication failed (wrong password or tampered data)"
				.to_string(),
			source: None,
			recovery: ErrorRecovery::new().suggest("Verify the password").retryable(false),
		})
	}
}
