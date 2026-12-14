use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use p256::elliptic_curve::zeroize::Zeroize;
use sha2::Sha512;

use crate::neo_error::unified::{ErrorRecovery, NeoError};

pub(super) const HARDENED: u32 = 1 << 31;

/// HD wallet derivation path components
///
/// Represents a BIP-44 compliant derivation path for hierarchical deterministic
/// wallets. The path follows the format: m/purpose'/coin_type'/account'/change/index
/// where apostrophes (') indicate hardened derivation.
///
/// For Neo, the standard path is m/44'/888'/account'/0/index
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DerivationPath {
	/// Purpose (BIP-44 = 44')
	pub(super) purpose: u32,
	/// Coin type (NEO = 888')
	pub(super) coin_type: u32,
	/// Account number
	pub(super) account: u32,
	/// Change (0 = external, 1 = internal)
	pub(super) change: u32,
	/// Address index
	pub(super) index: u32,
}

impl DerivationPath {
	/// Create a new NEO derivation path
	///
	/// Creates a standard BIP-44 path for Neo blockchain.
	/// The coin type 888 is the registered number for Neo.
	///
	/// # Arguments
	///
	/// * `account` - Account index (will be hardened; must be < 2^31)
	/// * `index` - Address index within the account
	///
	/// # Returns
	///
	/// Default path: m/44'/888'/account'/0/index
	///
	/// # Errors
	///
	/// The account and address indices must each be less than 2^31.
	pub fn new_neo(account: u32, index: u32) -> Result<Self, NeoError> {
		if account >= HARDENED || index >= HARDENED {
			return Err(Self::index_error());
		}
		Ok(Self {
			purpose: HARDENED | 44,
			coin_type: HARDENED | 888,
			account: HARDENED | account,
			change: 0,
			index,
		})
	}

	pub(super) fn index_error() -> NeoError {
		NeoError::Wallet {
			message: "Derivation indices must be between 0 and 2147483647".into(),
			source: None,
			recovery: ErrorRecovery::new()
				.suggest("Use an apostrophe after the index for a hardened child"),
		}
	}

	/// Parse five decimal indices, with an optional leading `m/` and an
	/// optional apostrophe on each hardened index. Example: `m/44'/888'/0'/0/0`.
	pub fn from_string(path: &str) -> Result<Self, NeoError> {
		path.parse()
	}

	// Previous exports could contain the raw u32 child number, including
	// the high bit. Only the importer accepts those alternate spellings.
	pub(super) fn parse_path(path: &str, legacy: bool) -> Result<Self, NeoError> {
		let invalid = || NeoError::Wallet {
			message: "Invalid derivation path format".into(),
			source: None,
			recovery: ErrorRecovery::new().suggest("Use m/44'/888'/account'/change/index"),
		};
		let path = if legacy {
			path.trim_start_matches("m/")
		} else {
			path.strip_prefix("m/").unwrap_or(path)
		};
		let mut parts = path.split('/');
		let mut component = || {
			let value = parts.next().ok_or_else(invalid)?;
			let digits = value.strip_suffix('\'').unwrap_or(value);
			let hardened = digits.len() != value.len();
			if !legacy && !digits.bytes().all(|digit| digit.is_ascii_digit()) {
				return Err(invalid());
			}
			let index = digits.parse::<u32>().map_err(|_| invalid())?;
			if index >= HARDENED && (hardened || !legacy) {
				return Err(Self::index_error());
			}
			Ok(if hardened { index | HARDENED } else { index })
		};
		let path = Self {
			purpose: component()?,
			coin_type: component()?,
			account: component()?,
			change: component()?,
			index: component()?,
		};
		if parts.next().is_some() {
			return Err(invalid());
		}
		Ok(path)
	}
}

impl std::str::FromStr for DerivationPath {
	type Err = NeoError;
	fn from_str(path: &str) -> Result<Self, Self::Err> {
		Self::parse_path(path, false)
	}
}

impl fmt::Display for DerivationPath {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("m")?;
		for child in [self.purpose, self.coin_type, self.account, self.change, self.index] {
			write!(f, "/{}", child & !HARDENED)?;
			if child >= HARDENED {
				f.write_str("'")?;
			}
		}
		Ok(())
	}
}

// Scoped to a single batch or import. Only common ancestors are retained,
// and ExtendedPrivateKey clears its buffers on drop.
#[derive(Default)]
pub(super) struct DerivationBranch(Vec<(u32, ExtendedPrivateKey)>);

impl DerivationBranch {
	pub(super) fn derive(
		&mut self,
		master: &ExtendedPrivateKey,
		path: DerivationPath,
	) -> Result<ExtendedPrivateKey, NeoError> {
		let ancestors = [path.purpose, path.coin_type, path.account, path.change];
		let shared = self
			.0
			.iter()
			.zip(&ancestors)
			.take_while(|((index, _), other)| index == *other)
			.count();
		self.0.truncate(shared);

		for &index in &ancestors[shared..] {
			let key = self.0.last().map_or(master, |(_, key)| key).derive_child(index)?;
			self.0.push((index, key));
		}
		self.0.last().map_or(master, |(_, key)| key).derive_child(path.index)
	}
}

/// Extended private key for HD derivation
#[derive(Clone)]
pub(super) struct ExtendedPrivateKey {
	pub(super) key: Vec<u8>,
	pub(super) chain_code: Vec<u8>,
}

impl fmt::Debug for ExtendedPrivateKey {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("ExtendedPrivateKey")
			.field("key_len", &self.key.len())
			.field("chain_code_len", &self.chain_code.len())
			.field("key", &"<redacted>")
			.field("chain_code", &"<redacted>")
			.finish()
	}
}

impl Drop for ExtendedPrivateKey {
	fn drop(&mut self) {
		self.key.zeroize();
		self.chain_code.zeroize();
	}
}

impl ExtendedPrivateKey {
	/// Create master key from seed following SLIP-0010 for NIST P-256 (`Nist256p1 seed`).
	pub(super) fn from_seed(seed: &[u8]) -> Result<Self, NeoError> {
		let mut current_input = zeroize::Zeroizing::new(seed.to_vec());
		loop {
			let mut mac = Hmac::<Sha512>::new_from_slice(b"Nist256p1 seed").map_err(|e| {
				NeoError::Wallet {
					message: format!("Failed to create HMAC: {}", e),
					source: None,
					recovery: ErrorRecovery::new(),
				}
			})?;

			mac.update(&current_input);
			let mut bytes = mac.finalize().into_bytes();
			if p256::SecretKey::from_slice(&bytes[..32]).is_ok() {
				let res = Ok(Self { key: bytes[..32].to_vec(), chain_code: bytes[32..].to_vec() });
				bytes.zeroize();
				return res;
			}
			// Per SLIP-0010: if parse256(I_L) == 0 or >= n, re-hash S = I
			*current_input = bytes.to_vec();
			bytes.zeroize();
		}
	}

	/// Derive child key following SLIP-0010 for NIST P-256 (`k_i = (parse256(I_L) + k_par) mod n`).
	pub(super) fn derive_child(&self, index: u32) -> Result<Self, NeoError> {
		use p256::elliptic_curve::{Field, PrimeField};

		let parent_secret =
			p256::SecretKey::from_slice(&self.key).map_err(|e| NeoError::Wallet {
				message: format!("Invalid parent private key: {}", e),
				source: None,
				recovery: ErrorRecovery::new(),
			})?;
		let parent_scalar = *parent_secret.to_nonzero_scalar();

		let mut mac =
			Hmac::<Sha512>::new_from_slice(&self.chain_code).map_err(|e| NeoError::Wallet {
				message: format!("Failed to create HMAC for child derivation: {}", e),
				source: None,
				recovery: ErrorRecovery::new(),
			})?;

		if index >= 0x80000000 {
			// Hardened child: HMAC-SHA512(Key = chain_code, Data = 0x00 || key || index)
			mac.update(&[0x00]);
			mac.update(&self.key);
		} else {
			// Normal child: HMAC-SHA512(Key = chain_code, Data = compressed_public_key || index)
			let public_key = parent_secret.public_key();
			let compressed = public_key.to_sec1_bytes();
			mac.update(&compressed);
		}
		mac.update(&index.to_be_bytes());
		let mut current_hmac = mac.finalize().into_bytes();

		loop {
			let mut il_bytes = [0u8; 32];
			il_bytes.copy_from_slice(&current_hmac[..32]);
			let il_opt: Option<p256::Scalar> = p256::Scalar::from_repr(il_bytes.into()).into();
			il_bytes.zeroize();

			if let Some(il_scalar) = il_opt {
				let child_scalar = il_scalar + parent_scalar;
				if !bool::from(child_scalar.is_zero()) {
					let mut child_bytes = child_scalar.to_bytes();
					let res = Ok(Self {
						key: child_bytes.to_vec(),
						chain_code: current_hmac[32..].to_vec(),
					});
					child_bytes.zeroize();
					current_hmac.zeroize();
					return res;
				}
			}

			// Per SLIP-0010: if parse256(I_L) >= n or k_i == 0,
			// retry with HMAC-SHA512(Key = c_par, Data = 0x01 || I_R || ser32(index)).
			let mut retry_mac =
				Hmac::<Sha512>::new_from_slice(&self.chain_code).map_err(|e| NeoError::Wallet {
					message: format!("Failed to create HMAC for retry child derivation: {}", e),
					source: None,
					recovery: ErrorRecovery::new(),
				})?;
			retry_mac.update(&[0x01]);
			retry_mac.update(&current_hmac[32..]);
			retry_mac.update(&index.to_be_bytes());
			current_hmac.zeroize();
			current_hmac = retry_mac.finalize().into_bytes();
		}
	}
}
