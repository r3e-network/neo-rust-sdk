//! # KeyPair
//!
//! Thin facade over the canonical node [`neo3_wallets::KeyPair`].
//!
//! The SDK's historical `KeyPair` struct (with `Secp256r1PrivateKey` /
//! `Secp256r1PublicKey` fields and `ZeroizeOnDrop`) was deleted. The canonical
//! type owns the key material (raw `[u8; 32]` private key, uncompressed and
//! compressed public key bytes) and delegates all cryptographic operations to
//! `neo-crypto`'s `Secp256r1Crypto` / `ECC` / `ECDsa`.
//!
//! This module re-exports the canonical type under the historical SDK name and
//! adds a few SDK-ergonomic extension methods via [`KeyPairExt`].

use crate::crypto::{CryptoError, Secp256r1PrivateKey, Secp256r1PublicKey, Secp256r1Signature};
use crate::neo_types::{ScriptHash, script_hash_from_uint160};
use neo3_wallets::KeyPair as CanonicalKeyPair;

pub use neo3_wallets::KeyPair;

/// SDK-ergonomic extension methods on top of the canonical [`KeyPair`].
///
/// Import this trait wherever the SDK-style method names are used.
pub trait KeyPairExt {
    /// Returns the 32-byte private key.
    fn private_key_bytes(&self) -> Result<[u8; 32], CryptoError>;

    /// Returns the private key wrapped as `Secp256r1PrivateKey`.
    fn private_key_ref(&self) -> Result<Secp256r1PrivateKey, CryptoError>;

    /// Returns the 64-byte uncompressed public key (x || y, without the `0x04` prefix).
    fn public_key_bytes(&self) -> [u8; 64];

    /// Returns the public key as a validated `Secp256r1PublicKey` (`ECPoint`).
    fn public_key_ref(&self) -> Secp256r1PublicKey;

    /// Returns the public key as raw uncompressed bytes (65 bytes, with `0x04` prefix).
    fn public_key_vec(&self) -> Vec<u8>;

    /// Signs a message, returning a raw 64-byte `r || s` signature normalized to low-S.
    fn sign(&self, message: &[u8]) -> Result<Secp256r1Signature, CryptoError>;

    /// Exports the key pair as a WIF string.
    fn export_as_wif(&self) -> Result<String, CryptoError>;

    /// Returns the script hash for this key pair (SDK display order `H160`).
    fn get_script_hash(&self) -> ScriptHash;

    /// Returns the address for this key pair.
    fn get_address(&self) -> String;
}

impl KeyPairExt for CanonicalKeyPair {
    fn private_key_bytes(&self) -> Result<[u8; 32], CryptoError> {
        let bytes = self.private_key();
        let mut arr = [0u8; 32];
        arr.copy_from_slice(bytes);
        Ok(arr)
    }

    fn private_key_ref(&self) -> Result<Secp256r1PrivateKey, CryptoError> {
        let bytes = self.private_key();
        let mut arr = [0u8; 32];
        arr.copy_from_slice(bytes);
        Ok(Secp256r1PrivateKey(arr))
    }

    fn public_key_bytes(&self) -> [u8; 64] {
        let uncompressed = self.public_key();
        let mut buf = [0u8; 64];
        if uncompressed.len() == 65 {
            buf.copy_from_slice(&uncompressed[1..]);
        } else if uncompressed.len() == 64 {
            buf.copy_from_slice(&uncompressed);
        }
        buf
    }

    fn public_key_ref(&self) -> Secp256r1PublicKey {
        Secp256r1PublicKey::from_bytes(&self.public_key())
            .expect("a key pair's public key is a valid secp256r1 point")
    }

    fn public_key_vec(&self) -> Vec<u8> {
        self.public_key()
    }

    fn sign(&self, message: &[u8]) -> Result<Secp256r1Signature, CryptoError> {
        CanonicalKeyPair::sign(self, message)
            .map(|sig| Secp256r1Signature::from_bytes(&sig).expect("canonical sign returns 64 bytes"))
            .map_err(|_| CryptoError::SigningError)
    }

    fn export_as_wif(&self) -> Result<String, CryptoError> {
        Ok(self.to_wif())
    }

    fn get_script_hash(&self) -> ScriptHash {
        script_hash_from_uint160(&CanonicalKeyPair::get_script_hash(self))
    }

    fn get_address(&self) -> String {
        CanonicalKeyPair::get_script_hash(self).to_address()
    }
}