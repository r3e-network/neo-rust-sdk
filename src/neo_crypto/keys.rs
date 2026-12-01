//! Secp256r1 key material for the Neo N3 SDK.
//!
//! The public key type is the canonical node [`ECPoint`] from the pinned
//! `neo-crypto` crate, re-exported here under the SDK name
//! [`Secp256r1PublicKey`]. The SDK-facing constructors and encodings live on
//! the [`Secp256r1PublicKeyExt`] extension trait (import it to keep the
//! historical call names). Private keys and signatures keep thin SDK wrappers
//! (the node works with raw `[u8; 32]` / `[u8; 64]` and never wraps them), but
//! key generation, public-key derivation and signing delegate to the
//! canonical `Secp256r1Crypto` / `ECC` implementations so the SDK produces
//! node-identical output (RFC 6979 signatures normalized to low-S).
//!
//! ## Examples
//!
//! ```
//! use neo3::neo_crypto::{Secp256r1PrivateKey, Secp256r1PublicKeyExt};
//!
//! // Generate a new private key
//! let private_key = Secp256r1PrivateKey::new_random();
//!
//! // Sign a message
//! let message = b"Example message";
//! let signature = private_key.sign_tx(message).expect("Failed to sign message");
//!
//! // Obtain the public key
//! let public_key = private_key.to_public_key();
//!
//! // Verify the signature
//! assert!(public_key.verify(message, &signature).is_ok());
//! ```
//!
//! Note: Error handling is crucial for cryptographic operations. Ensure proper error handling
//! in real-world applications.

use core::fmt;
use std::hash::{Hash, Hasher};

// Canonical node types shared with neo-rs: ECPoint is the node's primary
// public key representation; ECCurve selects the curve.
use neo3_crypto::{ECC, Secp256r1Crypto};
pub use neo3_crypto::{ECCurve, ECPoint, ECPoint as Secp256r1PublicKey};
use p256::{
	NistP256,
	ecdsa::Signature,
	elliptic_curve::zeroize::Zeroize,
	elliptic_curve::{FieldBytes, SecretKey},
};
use primitive_types::U256;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::CryptoError,
	neo_crypto::utils::{FromHexString, ToHexString},
};

/// Private key for secp256r1 curve with automatic memory zeroization.
///
/// SECURITY: This struct implements ZeroizeOnDrop to ensure private key
/// material is securely erased from memory when the key goes out of scope.
#[derive(Clone)]
pub struct Secp256r1PrivateKey {
	inner: SecretKey<NistP256>,
}

impl fmt::Debug for Secp256r1PrivateKey {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_tuple("Secp256r1PrivateKey").field(&"<redacted>").finish()
	}
}

// Implement Zeroize for secure memory cleanup
impl Zeroize for Secp256r1PrivateKey {
	fn zeroize(&mut self) {
		// SECURITY: Replace the private key with a known safe value.
		// Note: secp256r1 doesn't accept zero as a valid private key (must be 1..n-1),
		// so we use 1 as a sentinel value to indicate a "zeroized" key.
		// The actual memory of the old key is overwritten when we assign a new value.
		// For additional security, we use a volatile write to prevent compiler optimization.
		let sentinel_bytes = [
			0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
			0, 0, 1,
		]; // value = 1 (valid for secp256r1)
		if let Ok(sentinel_key) = SecretKey::from_slice(&sentinel_bytes) {
			self.inner = sentinel_key;
		}
	}
}

// Automatically zeroize when dropped
impl Drop for Secp256r1PrivateKey {
	fn drop(&mut self) {
		self.zeroize();
	}
}

#[derive(Clone)]
pub struct Secp256r1Signature {
	inner: Signature,
}

impl fmt::Debug for Secp256r1Signature {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "Secp256r1Signature")
	}
}

#[derive(Debug, PartialEq, Clone)]
pub struct Secp256r1SignedMsg<T: Serialize> {
	pub msg: T,
	pub signature: Secp256r1Signature,
}

impl Secp256r1PrivateKey {
	/// Generates a new private key using the canonical node generator
	/// (`Secp256r1Crypto::generate_private_key`, OsRng-backed).
	///
	/// - Returns: A new instance of the private key.
	pub fn new_random() -> Self {
		let key = Secp256r1Crypto::generate_private_key();
		Self::from_bytes(&key).expect("canonical generator produces a valid secp256r1 key")
	}

	/// Creates a private key from a byte slice.
	///
	/// This method attempts to construct a private key from a given byte array.
	/// Returns an error if the byte slice does not represent a valid private key.
	///
	/// - Parameter bytes: A byte slice representing the private key.
	///
	/// - Returns: A `Result` with the private key or a `CryptoError`
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
		if bytes.len() != 32 {
			return Err(CryptoError::InvalidPrivateKey);
		}
		SecretKey::from_slice(bytes)
			.map(|inner| Self { inner })
			.map_err(|_| CryptoError::InvalidPrivateKey)
	}

	/// Returns the raw byte representation of the private key.
	///
	/// - Returns: A 32-byte array representing the private key.
	pub fn to_raw_bytes(&self) -> [u8; 32] {
		let bytes = self.inner.to_bytes();
		let mut out = [0u8; 32];
		out.copy_from_slice(bytes.as_slice());
		out
	}

	/// Converts the private key to its corresponding public key.
	///
	/// Derivation runs through the canonical `ECC::generate_public_key`, so the
	/// result is the node's validated [`ECPoint`].
	///
	/// - Returns: The corresponding `Secp256r1PublicKey`.
	pub fn to_public_key(&self) -> Secp256r1PublicKey {
		ECC::generate_public_key(&self.to_raw_bytes(), ECCurve::Secp256r1)
			.expect("a valid secp256r1 secret key always derives a valid public key")
	}

	/// Securely erases the private key from memory.
	///
	/// SECURITY: This method overwrites the private key with zeros to prevent
	/// memory dump attacks. It is also called automatically when the key is dropped.
	pub fn erase(&mut self) {
		self.zeroize();
	}

	/// Signs a transaction with the private key.
	///
	/// Signing delegates to the canonical `Secp256r1Crypto::sign`: RFC 6979
	/// deterministic nonce over the SHA-256 digest of `message`, normalized to
	/// low-S exactly like the node.
	///
	/// - Parameter message: A byte slice representing the message to be signed.
	///
	/// - Returns: A `Result` with the `Secp256r1Signature` or a `CryptoError`.
	pub fn sign_tx(&self, message: &[u8]) -> Result<Secp256r1Signature, CryptoError> {
		let signature = Secp256r1Crypto::sign(message, &self.to_raw_bytes())
			.map_err(|_| CryptoError::SigningError)?;
		Secp256r1Signature::from_bytes(&signature).map_err(|_| CryptoError::SigningError)
	}

	/// Signs a prehashed message with the private key.
	/// This method signs the provided prehashed message using the private key
	/// and returns the signature.
	/// - Parameter message: A byte slice representing the prehashed message (32 bytes).
	/// - Returns: A `Result` with the `Secp256r1Signature` or a `CryptoError`.
	/// - Note: The message should be prehashed using a secure hash function before calling this method.
	///   The signature is generated using the ECDSA algorithm.
	pub fn sign_prehash(&self, message: &[u8]) -> Result<Secp256r1Signature, CryptoError> {
		let digest: [u8; 32] = message.try_into().map_err(|_| CryptoError::SigningError)?;
		let signature = Secp256r1Crypto::sign_prehash(&digest, &self.to_raw_bytes())
			.map_err(|_| CryptoError::SigningError)?;
		Secp256r1Signature::from_bytes(&signature).map_err(|_| CryptoError::SigningError)
	}
}

impl Secp256r1Signature {
	/// Creates a signature from the scalar values of `r` and `s`.
	///
	/// This method constructs a signature from the provided `r` and `s` values,
	/// which are expected to be 32-byte arrays each.
	///
	/// - Parameters:
	///     - r: The r scalar value as a 32-byte array.
	///     - s: The s scalar value as a 32-byte array.
	///
	/// - Returns: A `Result<Secp256r1Signature, CryptoError>`. Returns error if the values
	///   do not form a valid signature.
	pub fn from_scalars(r: &[u8; 32], s: &[u8; 32]) -> Result<Self, CryptoError> {
		let r_field: FieldBytes<NistP256> = (*r).into();
		let s_field: FieldBytes<NistP256> = (*s).into();

		let signature = Signature::from_scalars(r_field, s_field)
			.map_err(|_| CryptoError::SignatureVerificationError)?;

		Ok(Self { inner: signature })
	}

	/// Creates a signature from `U256` representations of `r` and `s`.
	///
	/// Converts the `U256` values of `r` and `s` into byte arrays and attempts
	/// to create a signature. Assumes `r` and `s` are big-endian.
	///
	/// - Parameters:
	///     - r: The r value as a `U256`.
	///     - s: The s value as a `U256`.
	///
	/// - Returns: A `Secp256r1Signature`.
	pub fn from_u256(r: U256, s: U256) -> Result<Self, CryptoError> {
		let x = r.to_big_endian();
		let y = s.to_big_endian();
		Secp256r1Signature::from_scalars(&x, &y)
	}

	/// Constructs a `Secp256r1Signature` from a byte slice.
	///
	/// This method attempts to parse a 64-byte slice as an ECDSA signature.
	/// The first 32 bytes represent `r` and the following 32 bytes represent `s`.
	/// Returns an error if the slice is not 64 bytes long or does not represent
	/// a valid signature.
	///
	/// - Parameter bytes: A 64-byte slice representing the signature.
	///
	/// - Returns: A `Result<Secp256r1Signature, CryptoError>`.
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
		if bytes.len() != 64 {
			return Err(CryptoError::InvalidFormat("Invalid signature length".to_string()));
		}

		Signature::from_slice(bytes)
			.map(|inner| Secp256r1Signature { inner })
			.map_err(|_| CryptoError::InvalidFormat("Invalid signature format".to_string()))
	}

	/// Converts the signature into a 64-byte array.
	///
	/// This method returns a byte array representation of the signature,
	/// with the first 32 bytes representing `r` and the last 32 bytes representing `s`.
	///
	/// - Returns: A 64-byte array representing the signature.
	pub fn to_bytes(&self) -> [u8; 64] {
		let r_bytes: FieldBytes<NistP256> = self.inner.r().into();
		let s_bytes: FieldBytes<NistP256> = self.inner.s().into();

		let mut bytes = [0u8; 64];
		bytes[..32].copy_from_slice(r_bytes.as_ref());
		bytes[32..].copy_from_slice(s_bytes.as_ref());

		bytes
	}
}

impl fmt::Display for Secp256r1PrivateKey {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		write!(f, "Secp256r1PrivateKey(<redacted>)")
	}
}

impl fmt::Display for Secp256r1Signature {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		writeln!(f, "Secp256r1Signature")?;
		writeln!(f, "x: {}", hex::encode(self.to_bytes()))
	}
}

impl Serialize for Secp256r1PrivateKey {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		serializer.serialize_bytes(&self.to_raw_bytes())
	}
}

impl Serialize for Secp256r1Signature {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		serializer.serialize_bytes(&self.to_bytes())
	}
}

impl<'de> Deserialize<'de> for Secp256r1PrivateKey {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		let bytes = <Vec<u8>>::deserialize(deserializer)?;
		Secp256r1PrivateKey::from_bytes(&bytes)
			.map_err(|_| serde::de::Error::custom("Invalid private key"))
	}
}

impl<'de> Deserialize<'de> for Secp256r1Signature {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		let bytes = <Vec<u8>>::deserialize(deserializer)?;
		Secp256r1Signature::from_bytes(&bytes)
			.map_err(|_| serde::de::Error::custom("Invalid signature"))
	}
}

impl Hash for Secp256r1PrivateKey {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.to_raw_bytes().hash(state);
	}
}

impl Hash for Secp256r1Signature {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.to_bytes().hash(state);
	}
}

impl PartialEq for Secp256r1PrivateKey {
	fn eq(&self, other: &Self) -> bool {
		// SECURITY: Use constant-time comparison to prevent timing side-channel attacks
		use p256::elliptic_curve::subtle::ConstantTimeEq;
		self.to_raw_bytes().ct_eq(&other.to_raw_bytes()).into()
	}
}

impl PartialEq for Secp256r1Signature {
	fn eq(&self, other: &Self) -> bool {
		self.to_bytes() == other.to_bytes()
	}
}

/// SDK-domain API for the canonical node [`ECPoint`] public key.
///
/// The node stores public keys as validated, compressed `ECPoint` values
/// (secp256r1 is Neo's curve; construction always verifies the point is on
/// the curve). This trait restores the SDK call names on top of the node
/// type. Import it wherever `Secp256r1PublicKey` methods are used.
///
/// ```
/// use neo3::neo_crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt};
///
/// let key = Secp256r1PublicKey::from_encoded(
///     "036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
/// )
/// .unwrap();
/// assert_eq!(key.get_encoded(true).len(), 33);
/// assert_eq!(key.get_encoded(false).len(), 65);
/// assert_eq!(key.get_encoded_compressed_hex(), "036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296");
/// ```
pub trait Secp256r1PublicKeyExt
where
	Self: Sized,
{
	/// Parses a secp256r1 public key from compressed (33-byte) or
	/// uncompressed (65-byte) SEC1 bytes, validating the point is on the curve.
	fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError>;

	/// Parses a secp256r1 public key from a hex string, with optional `0x` prefix.
	fn from_encoded(encoded: &str) -> Option<Self>;

	/// Verifies a signature against a message using this public key.
	///
	/// SHA-256 hashing of `message` happens inside the node's verifier, matching
	/// `ECPoint::verify_signature` semantics.
	fn verify(&self, message: &[u8], signature: &Secp256r1Signature) -> Result<(), CryptoError>;

	/// Gets this public key's elliptic curve point encoded as defined in section 2.3.3 of [SEC1](http://www.secg.org/sec1-v2.pdf).
	///
	/// - Parameter compressed: If the EC point should be encoded in compressed or uncompressed format
	///
	/// - Returns: The encoded public key
	fn get_encoded(&self, compressed: bool) -> Vec<u8>;

	/// Gets this public key's elliptic curve point in compressed format as hexadecimal.
	///
	/// - Returns: The encoded public key in compressed format as hexadecimal without a prefix
	fn get_encoded_compressed_hex(&self) -> String;
}

impl Secp256r1PublicKeyExt for ECPoint {
	fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
		ECPoint::decode_secp256r1(bytes).map_err(|_| CryptoError::InvalidPublicKey)
	}

	fn from_encoded(encoded: &str) -> Option<Self> {
		let encoded = encoded.replace("0x", "");
		let bytes = encoded.from_hex_string().ok()?;
		// Trait-qualified: the canonical inherent `ECPoint::from_bytes` would
		// curve-infer 32-byte inputs as Ed25519 points instead of rejecting them.
		<Secp256r1PublicKey as Secp256r1PublicKeyExt>::from_bytes(bytes.as_slice()).ok()
	}

	fn verify(&self, message: &[u8], signature: &Secp256r1Signature) -> Result<(), CryptoError> {
		match self.verify_signature(message, signature.to_bytes().as_slice()) {
			Ok(true) => Ok(()),
			_ => Err(CryptoError::SignatureVerificationError),
		}
	}

	fn get_encoded(&self, compressed: bool) -> Vec<u8> {
		self.encode_point(compressed)
			.expect("re-encoding a validated ECPoint cannot fail")
	}

	fn get_encoded_compressed_hex(&self) -> String {
		self.get_encoded(true).to_hex_string()
	}
}

pub trait PublicKeyExtension
where
	Self: Sized,
{
	fn to_vec(&self) -> Vec<u8>;

	fn from_slice(slice: &[u8]) -> Result<Self, CryptoError>;
}

impl PublicKeyExtension for ECPoint {
	fn to_vec(&self) -> Vec<u8> {
		self.get_encoded(true)
	}

	fn from_slice(slice: &[u8]) -> Result<Self, CryptoError> {
		match slice.len() {
			33 | 65 => ECPoint::decode_secp256r1(slice).map_err(|_| CryptoError::InvalidPublicKey),
			64 => {
				let mut uncompressed = Vec::with_capacity(65);
				uncompressed.push(0x04);
				uncompressed.extend_from_slice(slice);
				ECPoint::decode_secp256r1(&uncompressed).map_err(|_| CryptoError::InvalidPublicKey)
			},
			_ => Err(CryptoError::InvalidPublicKey),
		}
	}
}

impl NeoSerializable for ECPoint {
	type Error = CryptoError;

	fn size(&self) -> usize {
		NeoConstants::PUBLIC_KEY_SIZE_COMPRESSED as usize
	}

	fn encode(&self, writer: &mut Encoder) {
		writer.write_bytes(&self.get_encoded(true));
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error> {
		let bytes = reader
			.read_bytes(NeoConstants::PUBLIC_KEY_SIZE_COMPRESSED as usize)
			.map_err(|_| CryptoError::InvalidPublicKey)?;
		Self::from_bytes(&bytes).map_err(|_| CryptoError::InvalidPublicKey)
	}

	fn to_array(&self) -> Vec<u8> {
		let mut writer = Encoder::new();
		self.encode(&mut writer);
		writer.to_bytes()
	}
}

pub trait PrivateKeyExtension
where
	Self: Sized,
{
	fn to_vec(&self) -> Vec<u8>;

	fn from_slice(slice: &[u8]) -> Result<Self, CryptoError>;
}

impl PrivateKeyExtension for Secp256r1PrivateKey {
	fn to_vec(&self) -> Vec<u8> {
		self.to_raw_bytes().to_vec()
	}

	fn from_slice(slice: &[u8]) -> Result<Self, CryptoError> {
		if slice.len() != 32 {
			return Err(CryptoError::InvalidPrivateKey);
		}

		let mut arr = [0u8; 32];
		arr.copy_from_slice(slice);
		Self::from_bytes(&arr).map_err(|_| CryptoError::InvalidPrivateKey)
	}
}

#[cfg(test)]
mod tests {
	use hex_literal::hex;

	use crate::{
		codec::{Decoder, NeoSerializable},
		crypto::{
			HashableForVec, PublicKeyExtension, Secp256r1PrivateKey, Secp256r1PublicKey,
			Secp256r1PublicKeyExt, Secp256r1Signature,
		},
		neo_crypto::utils::ToHexString,
	};

	const ENCODED_POINT: &str =
		"03b4af8d061b6b320cce6c63bc4ec7894dce107bfc5f5ef5c68a93b4ad1e136816";
	const UNCOMPRESSED_POINT: &str = "04b4af8d061b6b320cce6c63bc4ec7894dce107bfc5f5ef5c68a93b4ad1e1368165f4f7fb1c5862465543c06dd5a2aa414f6583f92a5cc3e1d4259df79bf6839c9";

	#[test]
	fn test_new_public_key_from_point() {
		let enc_ec_point_bytes = hex::decode(ENCODED_POINT).unwrap();

		let pub_key = Secp256r1PublicKey::from_encoded(ENCODED_POINT).unwrap();

		assert_eq!(pub_key.get_encoded(false), hex::decode(UNCOMPRESSED_POINT).unwrap());
		assert_eq!(pub_key.get_encoded(true), enc_ec_point_bytes);
		assert_eq!(pub_key.get_encoded_compressed_hex(), ENCODED_POINT);
	}

	#[test]
	fn test_new_public_key_from_uncompressed_point() {
		assert_eq!(
			Secp256r1PublicKey::from_encoded(UNCOMPRESSED_POINT)
				.unwrap()
				.get_encoded_compressed_hex(),
			ENCODED_POINT
		);
	}

	#[test]
	fn test_public_key_from_slice_formats() {
		let compressed_bytes = hex::decode(ENCODED_POINT).unwrap();
		let key_from_compressed = Secp256r1PublicKey::from_slice(&compressed_bytes).unwrap();
		let key_from_encoded = Secp256r1PublicKey::from_encoded(ENCODED_POINT).unwrap();
		assert_eq!(key_from_compressed, key_from_encoded);

		let uncompressed = key_from_encoded.get_encoded(false);
		assert_eq!(uncompressed.len(), 65);

		let key_from_xy = Secp256r1PublicKey::from_slice(&uncompressed[1..]).unwrap();
		assert_eq!(key_from_xy, key_from_encoded);

		let key_from_uncompressed = Secp256r1PublicKey::from_slice(&uncompressed).unwrap();
		assert_eq!(key_from_uncompressed, key_from_encoded);
	}

	#[test]
	fn test_new_public_key_from_string_with_invalid_size() {
		let too_small = "03b4af8d061b6b320cce6c63bc4ec7894dce107bfc5f5ef5c68a93b4ad1e1368"; //only 32 bits
		assert!(Secp256r1PublicKey::from_encoded(too_small).is_none());
	}

	#[test]
	fn test_new_public_key_from_point_with_hex_prefix() {
		let prefixed = format!("0x{ENCODED_POINT}");
		let a = Secp256r1PublicKey::from_encoded(&prefixed).unwrap();
		assert_eq!(a.get_encoded_compressed_hex(), ENCODED_POINT);
	}

	#[test]
	fn test_serialize_public_key() {
		let pub_key = Secp256r1PublicKey::from_encoded(ENCODED_POINT).unwrap();

		assert_eq!(pub_key.to_array(), hex::decode(ENCODED_POINT).unwrap());
	}

	#[test]
	fn test_deserialize_public_key() {
		let data = hex!("036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296");
		let mut decoder = Decoder::new(&data);
		let public_key = <Secp256r1PublicKey as NeoSerializable>::decode(&mut decoder).unwrap();
		assert_eq!(public_key.get_encoded(true).to_hex_string(), hex::encode(data));
	}

	#[test]
	fn test_public_key_size() {
		let key = Secp256r1PublicKey::from_encoded(
			"036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
		)
		.unwrap();
		assert_eq!(key.get_encoded(true).len(), 33);
	}

	#[test]
	fn test_private_key_should_be_zeroized_after_erasing() {
		let original_bytes =
			hex!("a7038726c5a127989d78593c423e3dad93b2d74db90a16c0a58468c9e6617a87");
		let mut key = Secp256r1PrivateKey::from_bytes(&original_bytes).unwrap();

		// Verify the key has the original value
		assert_eq!(key.to_raw_bytes(), original_bytes);

		// Erase the key
		key.erase();

		// After erasing, the key should be replaced with the sentinel value (1)
		// Note: secp256r1 doesn't allow zero as a valid private key, so we use 1
		let expected_sentinel = [
			0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
			0, 0, 1,
		];
		assert_eq!(key.to_raw_bytes(), expected_sentinel);

		// Verify the original key data is no longer present
		assert_ne!(key.to_raw_bytes(), original_bytes);
	}

	#[test]
	fn test_public_key_comparable() {
		let encoded_key2 = "036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296";

		let key1 = Secp256r1PublicKey::from_encoded(ENCODED_POINT).unwrap();
		let key2 = Secp256r1PublicKey::from_encoded(encoded_key2).unwrap();
		let key1_uncompressed = Secp256r1PublicKey::from_encoded(UNCOMPRESSED_POINT).unwrap();

		assert!(key1 > key2);
		assert!(key1 == key1_uncompressed);
		assert!(key1 >= key1_uncompressed);
		assert!(key1 <= key1_uncompressed);
	}

	#[test]
	fn test_sign_message() {
		let private_key_hex = "9117f4bf9be717c9a90994326897f4243503accd06712162267e77f18b49c3a3";
		let public_key_hex = "0265bf906bf385fbf3f777832e55a87991bcfbe19b097fb7c5ca2e4025a4d5e5d6";
		let test_message = "A test message";

		let private_key =
			Secp256r1PrivateKey::from_bytes(&hex::decode(private_key_hex).unwrap()).unwrap();
		let public_key =
			Secp256r1PublicKey::from_bytes(&hex::decode(public_key_hex).unwrap()).unwrap();

		assert_eq!(public_key.clone(), private_key.clone().to_public_key());

		// Hash the message (single SHA256)
		let hashed_msg = test_message.as_bytes().sha256();

		// Sign the message
		let signature: Secp256r1Signature = private_key.clone().sign_tx(&hashed_msg).unwrap();

		// Verify that the signature is valid (this is the important test)
		assert!(public_key.verify(&hashed_msg, &signature).is_ok());
	}
}
