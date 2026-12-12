//! Secp256r1 key material for the Neo N3 SDK.
//!
//! The public key type is the canonical node `ECPoint` from `neo-crypto`.
//! Private keys and signatures are raw byte arrays (`[u8; 32]` / `[u8; 64]`)
//! — the node never wraps them in SDK structs. Generation, public-key
//! derivation and signing delegate to the canonical `Secp256r1Crypto` /
//! `ECC` implementations so the SDK produces node-identical output
//! (RFC 6979 signatures normalized to low-S).

use core::fmt;
use std::hash::Hash;

pub use neo3_cryptography::ECPoint as Secp256r1PublicKey;
use neo3_cryptography::{ECC, ECCurve, ECPoint, Secp256r1Crypto};
use primitive_types::U256;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroize;

use crate::{
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	crypto::CryptoError,
	neo_crypto::utils::{FromHexString, ToHexString},
};

/// Raw secp256r1 private key (32 bytes).
///
/// SECURITY: Implements [`Zeroize`] so the key material is erased when dropped.
#[derive(Clone, PartialEq, Eq, Hash, Zeroize)]
#[zeroize(drop)]
pub struct Secp256r1PrivateKey(pub [u8; 32]);

impl fmt::Debug for Secp256r1PrivateKey {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_tuple("Secp256r1PrivateKey").field(&"<redacted>").finish()
	}
}

impl Secp256r1PrivateKey {
	/// Generates a new random private key using the canonical node generator
	/// (`Secp256r1Crypto::generate_private_key`, OsRng-backed).
	pub fn new_random() -> Self {
		let bytes = Secp256r1Crypto::generate_private_key();
		Self(bytes)
	}

	/// Creates a private key from a byte slice.
	///
	/// Returns an error if the byte slice is not a valid non-zero secp256r1 scalar.
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
		if bytes.len() != 32 {
			return Err(CryptoError::InvalidPrivateKey);
		}
		p256::SecretKey::from_slice(bytes).map_err(|_| CryptoError::InvalidPrivateKey)?;
		let mut arr = [0u8; 32];
		arr.copy_from_slice(bytes);
		Ok(Self(arr))
	}

	/// Returns the raw 32-byte representation of the private key.
	pub fn to_raw_bytes(&self) -> [u8; 32] {
		self.0
	}

	/// Converts the private key to its corresponding public key.
	///
	/// Derivation runs through the canonical `ECC::generate_public_key`, so the
	/// result is the node's validated [`ECPoint`].
	pub fn to_public_key(&self) -> ECPoint {
		ECC::generate_public_key(&self.0, ECCurve::Secp256r1)
			.expect("a valid secp256r1 secret key always derives a valid public key")
	}

	/// Securely erases the private key from memory.
	pub fn erase(&mut self) {
		self.zeroize();
	}

	/// Signs a message with the private key.
	///
	/// Signing delegates to the canonical `Secp256r1Crypto::sign`: RFC 6979
	/// deterministic nonce over the SHA-256 digest of `message`, normalized to
	/// low-S exactly like the node.
	pub fn sign_tx(&self, message: &[u8]) -> Result<Secp256r1Signature, CryptoError> {
		let sig = Secp256r1Crypto::sign(message, &self.0).map_err(|_| CryptoError::SigningError)?;
		Ok(Secp256r1Signature(sig))
	}

	/// Signs a prehashed message with the private key.
	///
	/// `message` must be a 32-byte digest.
	pub fn sign_prehash(&self, message: &[u8]) -> Result<Secp256r1Signature, CryptoError> {
		let digest: [u8; 32] = message.try_into().map_err(|_| CryptoError::SigningError)?;
		let sig = Secp256r1Crypto::sign_prehash(&digest, &self.0)
			.map_err(|_| CryptoError::SigningError)?;
		Ok(Secp256r1Signature(sig))
	}
}

/// Raw secp256r1 signature (64 bytes: `r || s`).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Secp256r1Signature(pub [u8; 64]);

impl From<p256::ecdsa::Signature> for Secp256r1Signature {
	fn from(signature: p256::ecdsa::Signature) -> Self {
		Self(signature.to_bytes().into())
	}
}

impl fmt::Debug for Secp256r1Signature {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "Secp256r1Signature")
	}
}

impl Secp256r1Signature {
	/// Creates a signature from the scalar values of `r` and `s`.
	///
	/// `r` and `s` are expected to be 32-byte arrays each.
	pub fn from_scalars(r: &[u8; 32], s: &[u8; 32]) -> Result<Self, CryptoError> {
		let mut bytes = [0u8; 64];
		bytes[..32].copy_from_slice(r);
		bytes[32..].copy_from_slice(s);
		Ok(Self(bytes))
	}

	/// Creates a signature from `U256` representations of `r` and `s`.
	///
	/// Assumes `r` and `s` are big-endian.
	pub fn from_u256(r: U256, s: U256) -> Result<Self, CryptoError> {
		let x = r.to_big_endian();
		let y = s.to_big_endian();
		Self::from_scalars(&x, &y)
	}

	/// Creates a signature from a byte slice.
	///
	/// Parses a 64-byte slice as an ECDSA signature.
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
		if bytes.len() != 64 {
			return Err(CryptoError::InvalidFormat("Invalid signature length".to_string()));
		}
		let mut arr = [0u8; 64];
		arr.copy_from_slice(bytes);
		Ok(Self(arr))
	}

	/// Converts the signature into a 64-byte array (`r || s`).
	pub fn to_bytes(&self) -> [u8; 64] {
		self.0
	}
}

#[derive(Debug, PartialEq, Clone)]
pub struct Secp256r1SignedMsg<T: Serialize> {
	pub msg: T,
	pub signature: Secp256r1Signature,
}

impl fmt::Display for Secp256r1PrivateKey {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		write!(f, "Secp256r1PrivateKey(<redacted>)")
	}
}

impl fmt::Display for Secp256r1Signature {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		writeln!(f, "Secp256r1Signature")?;
		writeln!(f, "x: {}", hex::encode(self.0))
	}
}

impl Serialize for Secp256r1PrivateKey {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		serializer.serialize_bytes(&self.0)
	}
}

impl Serialize for Secp256r1Signature {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		serializer.serialize_bytes(&self.0)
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

/// SDK-domain API for the canonical node [`ECPoint`] public key.
///
/// The node stores public keys as validated, compressed `ECPoint` values
/// (secp256r1 is Neo's curve; construction always verifies the point is on
/// the curve). This trait restores the SDK call names on top of the node
/// type. Import it wherever `Secp256r1PublicKey` methods are used.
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

	/// Verifies a signature over an existing 32-byte SHA-256 digest.
	///
	/// Pair this with [Secp256r1PrivateKey::sign_prehash]. Use [Self::verify]
	/// for the original message, which still needs to be hashed.
	fn verify_prehash(
		&self,
		digest: &[u8],
		signature: &Secp256r1Signature,
	) -> Result<(), CryptoError> {
		verify_digest(&self.get_encoded(true), digest, signature)
	}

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

fn verify_digest(
	public_key: &[u8],
	digest: &[u8],
	signature: &Secp256r1Signature,
) -> Result<(), CryptoError> {
	let digest: &[u8; 32] =
		digest.try_into().map_err(|_| CryptoError::SignatureVerificationError)?;
	match Secp256r1Crypto::verify_prehash(digest, &signature.0, public_key) {
		Ok(true) => Ok(()),
		_ => Err(CryptoError::SignatureVerificationError),
	}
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
		match self.verify_signature(message, signature.0.as_slice()) {
			Ok(true) => Ok(()),
			_ => Err(CryptoError::SignatureVerificationError),
		}
	}

	fn verify_prehash(
		&self,
		digest: &[u8],
		signature: &Secp256r1Signature,
	) -> Result<(), CryptoError> {
		if self.curve() != ECCurve::Secp256r1 {
			return Err(CryptoError::InvalidPublicKey);
		}
		verify_digest(self.as_bytes(), digest, signature)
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
		self.0.to_vec()
	}

	fn from_slice(slice: &[u8]) -> Result<Self, CryptoError> {
		Self::from_bytes(slice)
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

		// After erasing, the key material must no longer be the original value.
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
	fn prehash_verification_matches_message_verification_without_double_hashing() {
		let private = Secp256r1PrivateKey::new_random();
		let public = private.to_public_key();
		let message = b"Neo SDK prehash round trip";
		let mut digest = message.sha256();
		let signature = private.sign_prehash(&digest).unwrap();
		public.verify_prehash(&digest, &signature).unwrap();
		public.verify(message, &signature).unwrap();
		assert!(public.verify(&digest, &signature).is_err());
		assert!(public.verify_prehash(&digest[..31], &signature).is_err());
		digest[0] ^= 1;
		assert!(public.verify_prehash(&digest, &signature).is_err());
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
