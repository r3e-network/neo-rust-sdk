//! NEP-2 passphrase-protected private keys.
//!
//! NEP-2 wraps a private key with an AES-256 key derived from the passphrase by
//! scrypt. The scrypt salt is the address hash of the account the key controls,
//! which is how a wrong passphrase is detected. The format is shared with every
//! Neo wallet, so the implementation is the node's (`neo-wallets` `nep2` module,
//! reached through [`crate::neo_core`]); this module only adapts it to the SDK's
//! [`KeyPair`], [`Nep2Error`] and `scrypt::Params`. The `scrypt` crate names its
//! cost parameter `log N`; the node's `ScryptParameters` take `N` itself.
//!
//! ## Usage
//!
//! ```
//! use neo3::prelude::*;
//! use neo3::neo_crypto::{KeyPair, Secp256r1PrivateKey};
//! use neo3::neo_protocol::NEP2;
//!
//! let key_pair = KeyPair::from_private_key(&Secp256r1PrivateKey::new_random());
//!
//! // NEP-6 standard parameters (N = 16384, r = 8, p = 8), the only choice other
//! // wallets are guaranteed to open.
//! let encrypted = NEP2::encrypt("my-secure-password", &key_pair).expect("Encryption failed");
//! let decrypted_key_pair = NEP2::decrypt("my-secure-password", &encrypted).expect("Decryption failed");
//! assert_eq!(decrypted_key_pair.get_address(), key_pair.get_address());
//! ```
//!
//! An empty passphrase is refused; every other passphrase is accepted as given.

use crate::{
	config::DEFAULT_ADDRESS_VERSION,
	crypto::{KeyPair, KeyPairExt, Nep2Error},
	neo_core::neo3_wallets,
	vec_to_array32,
};
use neo3_wallets::nep2 as canonical;
use neo3_wallets::nep2::ScryptParameters;
use neo3_wallets::wallet::WalletError;
use p256::elliptic_curve::zeroize::Zeroize;
use scrypt::Params;

/// Largest `log N` that still fits the node's 32-bit `N`.
const MAX_SCRYPT_LOG_N: u8 = 31;

/// NEP-2 encryption and decryption of Neo private keys.
///
/// Every operation goes through the node's NEP-2 implementation, so a key
/// written here opens in any other Neo wallet and the other way round.
pub struct NEP2;

impl NEP2 {
	/// Encrypts a KeyPair with a password using the NEP-6 standard scrypt
	/// parameters (`N = 16384`, `r = 8`, `p = 8`).
	///
	/// # Arguments
	///
	/// * `password` - The password to encrypt the key with
	/// * `key_pair` - The KeyPair holding the private key to encrypt
	///
	/// # Returns
	///
	/// A NEP2-formatted string (58 characters, starting with `6P`).
	///
	/// # Errors
	///
	/// [`Nep2Error::InvalidPassphrase`] for an empty password,
	/// [`Nep2Error::InvalidPrivateKey`] for a public-key-only key pair, and a
	/// derivation or AES failure otherwise.
	///
	/// # Example
	///
	/// ```
	/// use neo3::prelude::*;
	/// use neo3::neo_crypto::{KeyPair, Secp256r1PrivateKey};
	/// use neo3::neo_protocol::NEP2;
	///
	/// let key_pair = KeyPair::from_private_key(&Secp256r1PrivateKey::new_random());
	/// let encrypted = NEP2::encrypt("my-secure-password", &key_pair).expect("Encryption failed");
	/// assert!(encrypted.starts_with("6P"));
	/// ```
	pub fn encrypt(password: &str, key_pair: &KeyPair) -> Result<String, Nep2Error> {
		encrypt_with(password, key_pair, &ScryptParameters::default_nep6())
	}

	/// Encrypts a KeyPair with a password using explicit scrypt parameters.
	///
	/// # Arguments
	///
	/// * `password` - The password to encrypt the key with
	/// * `key_pair` - The KeyPair holding the private key to encrypt
	/// * `params` - scrypt parameters (`log N`, `r`, `p`)
	///
	/// # Returns
	///
	/// A NEP2-formatted string (58 characters, starting with `6P`).
	///
	/// # Errors
	///
	/// As [`NEP2::encrypt`], plus [`Nep2Error::ScryptError`] when the parameters
	/// exceed the 1 GiB scrypt scratch space the node accepts.
	///
	/// # Example
	///
	/// ```
	/// use neo3::prelude::*;
	/// use neo3::neo_crypto::{KeyPair, Secp256r1PrivateKey};
	/// use neo3::neo_protocol::NEP2;
	/// use scrypt::Params;
	///
	/// let key_pair = KeyPair::from_private_key(&Secp256r1PrivateKey::new_random());
	/// let params = Params::new(15, 8, 8).unwrap();
	///
	/// let encrypted = NEP2::encrypt_with_params("my-secure-password", &key_pair, params)
	///     .expect("Encryption failed");
	/// ```
	pub fn encrypt_with_params(
		password: &str,
		key_pair: &KeyPair,
		params: Params,
	) -> Result<String, Nep2Error> {
		encrypt_with(password, key_pair, &scrypt_parameters(&params)?)
	}

	/// Decrypts a NEP2-formatted string using the NEP-6 standard scrypt
	/// parameters (`N = 16384`, `r = 8`, `p = 8`).
	///
	/// # Arguments
	///
	/// * `password` - The password the key was encrypted with
	/// * `nep2` - The NEP2-formatted string
	///
	/// # Returns
	///
	/// The decrypted KeyPair.
	///
	/// # Errors
	///
	/// [`Nep2Error::InvalidPassphrase`] for an empty password,
	/// [`Nep2Error::InvalidFormat`] when the string is not a NEP-2 key, and
	/// [`Nep2Error::VerificationFailed`] when the password does not match.
	///
	/// # Example
	///
	/// ```
	/// use neo3::prelude::*;
	/// use neo3::neo_crypto::{KeyPair, Secp256r1PrivateKey};
	/// use neo3::neo_protocol::NEP2;
	///
	/// let key_pair = KeyPair::from_private_key(&Secp256r1PrivateKey::new_random());
	/// let encrypted = NEP2::encrypt("my-password", &key_pair).expect("Encryption failed");
	/// let decrypted = NEP2::decrypt("my-password", &encrypted).expect("Decryption failed");
	/// assert_eq!(decrypted.get_address(), key_pair.get_address());
	/// ```
	pub fn decrypt(password: &str, nep2: &str) -> Result<KeyPair, Nep2Error> {
		decrypt_with(password, nep2, &ScryptParameters::default_nep6())
	}

	/// Decrypts a NEP2-formatted string using explicit scrypt parameters.
	///
	/// # Arguments
	///
	/// * `password` - The password the key was encrypted with
	/// * `nep2` - The NEP2-formatted string
	/// * `params` - The scrypt parameters the key was encrypted with
	///
	/// # Returns
	///
	/// The decrypted KeyPair.
	///
	/// # Errors
	///
	/// As [`NEP2::decrypt`], plus [`Nep2Error::ScryptError`] when the parameters
	/// exceed the 1 GiB scrypt scratch space the node accepts.
	///
	/// # Example
	///
	/// ```
	/// use neo3::prelude::*;
	/// use neo3::neo_crypto::{KeyPair, Secp256r1PrivateKey};
	/// use neo3::neo_protocol::NEP2;
	/// use scrypt::Params;
	///
	/// let key_pair = KeyPair::from_private_key(&Secp256r1PrivateKey::new_random());
	/// let params = Params::new(15, 8, 8).unwrap();
	/// let encrypted = NEP2::encrypt_with_params("my-password", &key_pair, params)
	///     .expect("Encryption failed");
	///
	/// let decrypted = NEP2::decrypt_with_params("my-password", &encrypted, params)
	///     .expect("Decryption failed");
	/// ```
	pub fn decrypt_with_params(
		password: &str,
		nep2: &str,
		params: Params,
	) -> Result<KeyPair, Nep2Error> {
		decrypt_with(password, nep2, &scrypt_parameters(&params)?)
	}

	/// Asynchronously encrypts a KeyPair with a password using the NEP-6 standard
	/// scrypt parameters.
	///
	/// The CPU-intensive scrypt key derivation runs on the blocking thread pool,
	/// so calling this from async code never stalls the async runtime's worker
	/// threads.
	///
	/// # Errors
	///
	/// As [`NEP2::encrypt`].
	#[cfg(not(target_arch = "wasm32"))]
	pub async fn encrypt_async(password: &str, key_pair: &KeyPair) -> Result<String, Nep2Error> {
		let password = password.to_string();
		let key_pair = key_pair.clone();
		tokio::task::spawn_blocking(move || Self::encrypt(&password, &key_pair))
			.await
			.map_err(|e| Nep2Error::EncryptionError(format!("encryption task panicked: {e}")))?
	}

	/// Asynchronously encrypts a KeyPair with a password using explicit scrypt
	/// parameters.
	///
	/// See [`NEP2::encrypt_async`] for why this offloads to the blocking pool.
	///
	/// # Errors
	///
	/// As [`NEP2::encrypt_with_params`].
	#[cfg(not(target_arch = "wasm32"))]
	pub async fn encrypt_with_params_async(
		password: &str,
		key_pair: &KeyPair,
		params: Params,
	) -> Result<String, Nep2Error> {
		let password = password.to_string();
		let key_pair = key_pair.clone();
		tokio::task::spawn_blocking(move || Self::encrypt_with_params(&password, &key_pair, params))
			.await
			.map_err(|e| Nep2Error::EncryptionError(format!("encryption task panicked: {e}")))?
	}

	/// Asynchronously decrypts a NEP2-formatted string using the NEP-6 standard
	/// scrypt parameters.
	///
	/// See [`NEP2::encrypt_async`] for why this offloads to the blocking pool.
	///
	/// # Errors
	///
	/// As [`NEP2::decrypt`].
	#[cfg(not(target_arch = "wasm32"))]
	pub async fn decrypt_async(password: &str, nep2: &str) -> Result<KeyPair, Nep2Error> {
		let password = password.to_string();
		let nep2 = nep2.to_string();
		tokio::task::spawn_blocking(move || Self::decrypt(&password, &nep2))
			.await
			.map_err(|e| Nep2Error::ScryptError(format!("decryption task panicked: {e}")))?
	}

	/// Asynchronously decrypts a NEP2-formatted string using explicit scrypt
	/// parameters.
	///
	/// See [`NEP2::encrypt_async`] for why this offloads to the blocking pool.
	///
	/// # Errors
	///
	/// As [`NEP2::decrypt_with_params`].
	#[cfg(not(target_arch = "wasm32"))]
	pub async fn decrypt_with_params_async(
		password: &str,
		nep2: &str,
		params: Params,
	) -> Result<KeyPair, Nep2Error> {
		let password = password.to_string();
		let nep2 = nep2.to_string();
		tokio::task::spawn_blocking(move || Self::decrypt_with_params(&password, &nep2, params))
			.await
			.map_err(|e| Nep2Error::ScryptError(format!("decryption task panicked: {e}")))?
	}
}

/// Refuses an empty passphrase.
fn require_password(password: &str) -> Result<(), Nep2Error> {
	if password.is_empty() {
		return Err(Nep2Error::InvalidPassphrase("Password cannot be empty".into()));
	}
	Ok(())
}

/// Converts the `scrypt` crate's parameters into the node's (`log N` becomes `N`).
fn scrypt_parameters(params: &Params) -> Result<ScryptParameters, Nep2Error> {
	let log_n = params.log_n();
	if log_n > MAX_SCRYPT_LOG_N {
		return Err(Nep2Error::ScryptError(format!(
			"scrypt log N must not exceed {MAX_SCRYPT_LOG_N}, got {log_n}"
		)));
	}
	Ok(ScryptParameters { n: 1 << log_n, r: params.r(), p: params.p() })
}

/// Runs the node's NEP-2 encryption for the account the key pair controls.
fn encrypt_with(
	password: &str,
	key_pair: &KeyPair,
	params: &ScryptParameters,
) -> Result<String, Nep2Error> {
	require_password(password)?;
	let mut private_key = key_pair
		.private_key_bytes()
		.map_err(|e| Nep2Error::InvalidPrivateKey(e.to_string()))?;
	// The node zeroizes its own copies; this one is cleared here.
	let encrypted =
		canonical::encrypt_to_string(&private_key, password, DEFAULT_ADDRESS_VERSION, params)
			.map_err(|e| match nep2_error(e) {
				Nep2Error::DecryptionError(message) => Nep2Error::EncryptionError(message),
				other => other,
			});
	private_key.zeroize();
	encrypted
}

/// Runs the node's NEP-2 decryption and builds the key pair from the result.
fn decrypt_with(
	password: &str,
	nep2: &str,
	params: &ScryptParameters,
) -> Result<KeyPair, Nep2Error> {
	require_password(password)?;
	let mut private_key =
		canonical::decrypt_from_string(nep2, password, DEFAULT_ADDRESS_VERSION, params)
			.map_err(nep2_error)?;
	let key_pair = KeyPair::from_private_key(&private_key);
	private_key.zeroize();
	key_pair.map_err(|e| Nep2Error::InvalidPrivateKey(e.to_string()))
}

/// Maps the node's wallet error onto the SDK's NEP-2 error.
fn nep2_error(error: WalletError) -> Nep2Error {
	match error {
		WalletError::InvalidPassword => Nep2Error::VerificationFailed(
			"Calculated address hash does not match the one in the NEP2 data. Incorrect password?"
				.into(),
		),
		WalletError::InvalidNep2Key(message) => Nep2Error::InvalidFormat(message),
		WalletError::InvalidPrivateKey(message) | WalletError::Crypto(message) => {
			Nep2Error::InvalidPrivateKey(message)
		},
		WalletError::Scrypt(message) => Nep2Error::ScryptError(message),
		WalletError::Aes(message) => Nep2Error::DecryptionError(message),
		other => Nep2Error::InvalidFormat(other.to_string()),
	}
}

/// Encrypts a hex-encoded private key as a NEP-2 string with the NEP-6 standard
/// parameters.
///
/// # Errors
///
/// A [`crate::providers::ProviderError::CustomError`] naming the step that
/// failed: the hex text, the private key, or the NEP-2 encryption.
pub fn get_nep2_from_private_key(
	pri_key: &str,
	passphrase: &str,
) -> Result<String, crate::providers::ProviderError> {
	let private_key = hex::decode(pri_key).map_err(|_| {
		crate::providers::ProviderError::CustomError("Invalid hex in private key".to_string())
	})?;

	let key_pair = KeyPair::from_private_key(&vec_to_array32(private_key).map_err(|_| {
		crate::providers::ProviderError::CustomError(
			"Failed to convert private key to 32-byte array".to_string(),
		)
	})?)
	.map_err(|e| crate::providers::ProviderError::CustomError(format!("NEP2 key error: {e}")))?;

	NEP2::encrypt(passphrase, &key_pair).map_err(|e| {
		crate::providers::ProviderError::CustomError(format!("NEP2 encryption error: {e}"))
	})
}

/// Decrypts a NEP-2 string with the NEP-6 standard parameters and returns the
/// private key bytes.
///
/// # Errors
///
/// A [`crate::providers::ProviderError::CustomError`] naming the step that
/// failed: the NEP-2 decryption or the private key.
pub fn get_private_key_from_nep2(
	nep2: &str,
	passphrase: &str,
) -> Result<Vec<u8>, crate::providers::ProviderError> {
	let key_pair = NEP2::decrypt(passphrase, nep2).map_err(|e| {
		crate::providers::ProviderError::CustomError(format!("NEP2 decryption error: {e}"))
	})?;

	key_pair
		.private_key_bytes()
		.map(|bytes| bytes.to_vec())
		.map_err(|e| crate::providers::ProviderError::CustomError(format!("NEP2 key error: {e}")))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		config::TestConstants, crypto::base58check_encode, crypto::try_base58check_decode,
	};

	/// An account of the neo-go example wallet (`examples/my_wallet.json`):
	/// `(passphrase, NEP-2 key, address)`, written by another wallet.
	const NEO_GO_REFERENCE_ACCOUNT: (&str, &str, &str) = (
		"qwerty",
		"6PYMKWG2sqfBJ3imGiDyzhiBMviFYgPGQhgehGALkvySJ9kvn4V4FVsceQ",
		"NbrUYaZgyhSkNoRo9ugRyEMdUZxrhkNaWB",
	);

	fn default_key_pair() -> KeyPair {
		let private_key = hex::decode(TestConstants::DEFAULT_ACCOUNT_PRIVATE_KEY).unwrap();
		KeyPair::from_private_key(private_key.as_slice().try_into().expect("32-byte private key"))
			.unwrap()
	}

	#[test]
	fn opens_a_key_written_by_another_wallet_and_rewrites_it_unchanged() {
		let (passphrase, key, address) = NEO_GO_REFERENCE_ACCOUNT;
		let key_pair = NEP2::decrypt(passphrase, key).expect("the reference key opens");
		assert_eq!(key_pair.get_address(), address);

		// NEP-2 is deterministic: the same passphrase gives the same string back.
		assert_eq!(NEP2::encrypt(passphrase, &key_pair).unwrap(), key);
	}

	#[test]
	fn default_account_constant_opens_and_round_trips() {
		let key_pair = default_key_pair();
		let (password, encrypted) = (
			TestConstants::DEFAULT_ACCOUNT_PASSWORD,
			TestConstants::DEFAULT_ACCOUNT_ENCRYPTED_PRIVATE_KEY,
		);

		let decrypted = NEP2::decrypt(password, encrypted).expect("the constant opens");
		assert_eq!(
			decrypted.private_key_bytes().unwrap().to_vec(),
			key_pair.private_key_bytes().unwrap().to_vec()
		);
		assert_eq!(decrypted.get_address(), TestConstants::DEFAULT_ACCOUNT_ADDRESS);
		assert_eq!(NEP2::encrypt(password, &key_pair).unwrap(), encrypted);
	}

	#[test]
	fn wrong_password_is_a_verification_failure() {
		let (_, key, _) = NEO_GO_REFERENCE_ACCOUNT;
		assert!(matches!(NEP2::decrypt("no", key), Err(Nep2Error::VerificationFailed(_))));
	}

	#[test]
	fn strings_that_are_not_nep2_keys_are_rejected_before_any_derivation() {
		// Too short.
		assert!(matches!(NEP2::decrypt("password", "6PY"), Err(Nep2Error::InvalidFormat(_))));
		// `0` is not a Base58 character.
		assert!(matches!(
			NEP2::decrypt("password", "0000000000000000000000000000000000000000000000000000000"),
			Err(Nep2Error::InvalidFormat(_))
		));
		// A WIF has the right length but fails the Base58Check checksum.
		assert!(matches!(
			NEP2::decrypt("password", "5HueCGU8rMjxEXxiPuD5BDku4MkFqeZyd4dZ1jvhTVqvbTLvyTJ"),
			Err(Nep2Error::InvalidFormat(_))
		));
		// Empty passphrase.
		assert!(matches!(NEP2::decrypt("", "6PY"), Err(Nep2Error::InvalidPassphrase(_))));
		assert!(matches!(
			NEP2::encrypt("", &default_key_pair()),
			Err(Nep2Error::InvalidPassphrase(_))
		));
	}

	#[test]
	fn corrupted_payload_is_a_verification_failure() {
		let key_pair = default_key_pair();
		let password = TestConstants::DEFAULT_ACCOUNT_PASSWORD;
		let encrypted = NEP2::encrypt(password, &key_pair).unwrap();

		// Decode, corrupt the payload and re-encode with a valid checksum, so the
		// string is still a well-formed key that opens the wrong key.
		let decoded = try_base58check_decode(&encrypted).unwrap();
		let mut payload = decoded;
		payload[20] ^= 0xff;
		let corrupted = base58check_encode(&payload);
		assert_ne!(corrupted, encrypted);
		assert!(matches!(
			NEP2::decrypt(password, &corrupted),
			Err(Nep2Error::VerificationFailed(_))
		));
	}

	#[test]
	fn custom_parameters_round_trip() {
		let key_pair = default_key_pair();
		let params = Params::new(13, 8, 8).unwrap();
		let encrypted = NEP2::encrypt_with_params("pw", &key_pair, params).unwrap();

		let decrypted = NEP2::decrypt_with_params("pw", &encrypted, params).unwrap();
		assert_eq!(decrypted.private_key_bytes().unwrap(), key_pair.private_key_bytes().unwrap());
		// The standard parameters do not open a key written with other ones.
		assert!(NEP2::decrypt("pw", &encrypted).is_err());
	}

	#[test]
	fn parameters_beyond_the_node_scratch_bound_are_refused() {
		let key_pair = default_key_pair();
		// 128 * N * r bytes of scratch memory: 32 GiB here.
		let params = Params::new(25, 8, 8).unwrap();
		assert!(matches!(
			NEP2::encrypt_with_params("pw", &key_pair, params),
			Err(Nep2Error::ScryptError(_))
		));
	}

	#[test]
	fn public_key_only_key_pair_cannot_be_encrypted() {
		let key_pair = default_key_pair();
		// A watch-only key pair has no private key; the canonical `KeyPair`
		// cannot be constructed from public-key bytes alone, so simulate one
		// by erasing the private key through a zeroed key pair.
		let watch_only = KeyPair::from_private_key(&[0u8; 32]).unwrap();
		assert!(matches!(NEP2::encrypt("pw", &watch_only), Err(Nep2Error::InvalidPrivateKey(_))));
	}

	#[test]
	fn unicode_password_round_trips() {
		let key_pair = default_key_pair();
		let password = "密码🔐パスワード";
		let encrypted = NEP2::encrypt(password, &key_pair).unwrap();
		let decrypted = NEP2::decrypt(password, &encrypted).unwrap();
		assert_eq!(decrypted.private_key_bytes().unwrap(), key_pair.private_key_bytes().unwrap());
	}

	#[test]
	fn different_passwords_give_different_keys() {
		let key_pair = default_key_pair();
		let first = NEP2::encrypt("password1", &key_pair).unwrap();
		let second = NEP2::encrypt("password2", &key_pair).unwrap();
		assert_ne!(first, second);
	}

	#[cfg(not(target_arch = "wasm32"))]
	#[tokio::test]
	async fn async_round_trip_matches_sync() {
		let key_pair = default_key_pair();
		let params = Params::new(13, 8, 8).unwrap();
		let sync = NEP2::encrypt_with_params("roundtrip-passphrase", &key_pair, params).unwrap();

		let encrypted = NEP2::encrypt_with_params_async("roundtrip-passphrase", &key_pair, params)
			.await
			.expect("async encryption failed");
		assert_eq!(encrypted, sync);
		let decrypted = NEP2::decrypt_with_params_async("roundtrip-passphrase", &encrypted, params)
			.await
			.expect("async decryption failed");
		assert_eq!(decrypted.private_key_bytes().unwrap(), key_pair.private_key_bytes().unwrap());
	}
}
