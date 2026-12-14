//! Helpers for creating wallets backed by a YubiHSM2 device.
//!
//! The [`yubihsm`] crate's typed `ecdsa::Signer<C>` wrapper is coupled to the
//! crate's own elliptic-curve dependency version. To keep the SDK's `p256`
//! integration independent of that coupling, this module wraps the raw
//! YubiHSM2 client APIs (`sign_ecdsa_prehash_raw` / `get_public_key`) in a
//! thin [`YubiHsmSigner`] that plugs directly into [`WalletSigner`].
//!
//! [`WalletSigner`]: crate::neo_wallets::WalletSigner
#[cfg(feature = "yubi")]
use crate::{
	Address, neo_clients::public_key_to_address, neo_crypto::Secp256r1PublicKeyExt,
	neo_error::WalletError, neo_wallets::WalletSigner,
};
#[cfg(feature = "yubi")]
use p256::{ecdsa::Signature, elliptic_curve::sec1::ToSec1Point as _};
#[cfg(feature = "yubi")]
use signature::hazmat::PrehashSigner;
#[cfg(feature = "yubi")]
use yubihsm::{Capability, Client, Connector, Credentials, Domain, object, object::Label};

/// A signer backed by an ECDSA (NIST P-256) asymmetric key stored on a
/// YubiHSM2 device.
///
/// Signing is performed on the device; the private key never leaves the HSM.
#[cfg(feature = "yubi")]
#[derive(Clone)]
pub struct YubiHsmSigner<C = Client> {
	client: C,
	key_id: object::Id,
	public_key: p256::PublicKey,
}

#[cfg(feature = "yubi")]
impl YubiHsmSigner {
	/// Builds a signer from an open YubiHSM client and an existing EcP256 key.
	fn from_client(client: Client, key_id: object::Id) -> Result<Self, WalletError> {
		let hsm_key = client.get_public_key(key_id).map_err(|e| {
			WalletError::YubiHsmError(format!("Failed to get public key from YubiHSM: {e}"))
		})?;

		Self::from_public_key(client, key_id, hsm_key)
	}
}

#[cfg(feature = "yubi")]
impl<C> YubiHsmSigner<C> {
	fn from_public_key(
		client: C,
		key_id: object::Id,
		hsm_key: yubihsm::asymmetric::PublicKey,
	) -> Result<Self, WalletError> {
		if hsm_key.algorithm != yubihsm::asymmetric::Algorithm::EcP256 {
			return Err(WalletError::YubiHsmError(format!(
				"YubiHSM key {key_id} is not an EcP256 (secp256r1) key"
			)));
		}

		if hsm_key.bytes.len() != 64 {
			return Err(WalletError::YubiHsmError(format!(
				"YubiHSM key {key_id} has invalid public key length: {}",
				hsm_key.bytes.len()
			)));
		}

		// The HSM returns X || Y (64 bytes) without the SEC1 point tag, so the
		// uncompressed 0x04 prefix must be prepended for `from_sec1_bytes`.
		let mut encoded = [0x04u8; 65];
		encoded[1..].copy_from_slice(&hsm_key.bytes);

		let public_key = p256::elliptic_curve::PublicKey::<p256::NistP256>::from_sec1_bytes(
			&encoded,
		)
		.map_err(|e| {
			WalletError::YubiHsmError(format!("YubiHSM returned an invalid public key: {e}"))
		})?;

		Ok(Self { client, key_id, public_key })
	}

	/// The [`p256::PublicKey`] corresponding to the key stored on the device.
	pub fn public_key(&self) -> &p256::PublicKey {
		&self.public_key
	}

	/// The object ID of the signing key on the device.
	pub fn key_id(&self) -> object::Id {
		self.key_id
	}

	/// The underlying YubiHSM client.
	pub fn client(&self) -> &C {
		&self.client
	}
}

#[cfg(feature = "yubi")]
impl PrehashSigner<Signature> for YubiHsmSigner {
	fn sign_prehash(&self, prehash: &[u8]) -> Result<Signature, signature::Error> {
		let der = self
			.client
			.sign_ecdsa_prehash_raw(self.key_id, prehash.to_vec())
			.map_err(|_| signature::Error::new())?;

		Signature::from_der(&der).map_err(|_| signature::Error::new())
	}
}

#[cfg(feature = "yubi")]
impl WalletSigner<YubiHsmSigner> {
	fn open_client(connector: Connector, credentials: Credentials) -> Result<Client, WalletError> {
		Client::open(connector, credentials, true)
			.map_err(|e| WalletError::YubiHsmError(format!("Failed to open YubiHSM client: {e}")))
	}

	fn finish_setup(client: Client, id: object::Id) -> Result<Self, WalletError> {
		Ok(YubiHsmSigner::from_client(client, id)?.into())
	}

	/// Connects to a YubiHSM2 ECDSA (secp256r1) account at the provided object ID.
	pub fn connect(
		connector: Connector,
		credentials: Credentials,
		id: object::Id,
	) -> Result<Self, WalletError> {
		let client = Self::open_client(connector, credentials)?;
		Self::finish_setup(client, id)
	}

	/// Creates a new random ECDSA keypair on the YubiHSM at the provided ID.
	pub fn new(
		connector: Connector,
		credentials: Credentials,
		id: object::Id,
		label: Label,
		domain: Domain,
	) -> Result<Self, WalletError> {
		let client = Self::open_client(connector, credentials)?;

		let id = client
			.generate_asymmetric_key(
				id,
				label,
				domain,
				Capability::SIGN_ECDSA,
				yubihsm::asymmetric::Algorithm::EcP256,
			)
			.map_err(|e| {
				WalletError::YubiHsmError(format!("Failed to generate asymmetric key: {e}"))
			})?;

		Self::finish_setup(client, id)
	}

	/// Uploads the provided keypair on the YubiHSM at the provided ID.
	pub fn from_key(
		connector: Connector,
		credentials: Credentials,
		id: object::Id,
		label: Label,
		domain: Domain,
		key: impl Into<Vec<u8>>,
	) -> Result<Self, WalletError> {
		let client = Self::open_client(connector, credentials)?;

		let id = client
			.put_asymmetric_key(
				id,
				label,
				domain,
				Capability::SIGN_ECDSA,
				yubihsm::asymmetric::Algorithm::EcP256,
				key,
			)
			.map_err(|e| WalletError::YubiHsmError(format!("Failed to put asymmetric key: {e}")))?;

		Self::finish_setup(client, id)
	}
}

#[cfg(feature = "yubi")]
impl<C> From<YubiHsmSigner<C>> for WalletSigner<YubiHsmSigner<C>>
where
	YubiHsmSigner<C>: PrehashSigner<Signature>,
{
	fn from(signer: YubiHsmSigner<C>) -> Self {
		let compressed = signer.public_key().to_sec1_point(true);
		let public_key_bytes = compressed.as_bytes();

		// The first byte can be either 0x02 or 0x03 for compressed public keys
		debug_assert!(public_key_bytes[0] == 0x02 || public_key_bytes[0] == 0x03);

		let address = match Secp256r1PublicKeyExt::from_bytes(public_key_bytes) {
			Ok(secp_public_key) => public_key_to_address(&secp_public_key),
			Err(_) => {
				tracing::warn!(
					"Failed to convert YubiHSM public key to Secp256r1PublicKey, using zero address as fallback"
				);
				Address::default()
			},
		};

		Self { signer, address, network: None }
	}
}

/// In-memory P-256 device for tests. It provides no hardware isolation.
#[cfg(feature = "mock-hsm")]
#[derive(Clone)]
pub struct MockDevice(p256::ecdsa::SigningKey);

#[cfg(feature = "mock-hsm")]
impl PrehashSigner<Signature> for YubiHsmSigner<MockDevice> {
	fn sign_prehash(&self, prehash: &[u8]) -> Result<Signature, signature::Error> {
		let signature: Signature = self.client.0.sign_prehash(prehash)?;
		// Match the device's DER response format.
		Signature::from_der(signature.to_der().as_bytes())
	}
}

#[cfg(feature = "mock-hsm")]
impl WalletSigner<YubiHsmSigner<MockDevice>> {
	/// Create an in-memory P-256 wallet for tests with a fresh key.
	pub fn mock_random(id: object::Id) -> Result<Self, WalletError> {
		use elliptic_curve::Generate;
		let key = p256::ecdsa::SigningKey::try_generate()
			.map_err(|e| WalletError::YubiHsmError(format!("Mock key generation failed: {e}")))?;
		Self::mock_with_signer(id, key)
	}

	/// Create a deterministic test wallet from a 32-byte P-256 private scalar.
	/// Only use test keys. The key lives in process memory.
	pub fn mock_from_key(id: object::Id, key: &[u8; 32]) -> Result<Self, WalletError> {
		let key = p256::ecdsa::SigningKey::from_slice(key)
			.map_err(|_| WalletError::YubiHsmError("Invalid mock P-256 key".into()))?;
		Self::mock_with_signer(id, key)
	}

	fn mock_with_signer(id: object::Id, key: p256::ecdsa::SigningKey) -> Result<Self, WalletError> {
		let point = key.verifying_key().to_sec1_point(false);
		let public = yubihsm::asymmetric::PublicKey {
			algorithm: yubihsm::asymmetric::Algorithm::EcP256,
			bytes: point.as_bytes()[1..].to_vec(),
		};
		Ok(YubiHsmSigner::from_public_key(MockDevice(key), id, public)?.into())
	}
}

#[cfg(test)]
mod tests {
	#[cfg(feature = "mock-hsm")]
	use std::str::FromStr;

	#[cfg(feature = "mock-hsm")]
	use super::*;
	#[cfg(feature = "mock-hsm")]
	use signature::Verifier;

	#[cfg(feature = "mock-hsm")]
	#[tokio::test]
	async fn from_key() {
		let key = hex::decode("2d8c44dc2dd2f0bea410e342885379192381e82d855b1b112f9b55544f1e0900")
			.expect("Should be able to decode valid hex");

		let wallet = crate::neo_wallets::MockYubiWallet::mock_from_key(7, &key.try_into().unwrap())
			.expect("Should be able to create wallet from key");
		assert_eq!(wallet.signer().key_id(), 7);

		let msg = "Some data";
		let sig = wallet
			.sign_message(msg.as_bytes())
			.await
			.expect("Should be able to sign message");

		let compressed = wallet.signer().public_key().to_sec1_point(true);
		let verify_key = p256::ecdsa::VerifyingKey::from_sec1_bytes(compressed.as_bytes())
			.expect("Should be able to create verifying key from public key");

		assert!(verify_key.verify(msg.as_bytes(), &sig).is_ok());

		assert_eq!(
			wallet.address(),
			Address::from_str("NPZyWCdSCWghLM7hcxT5kgc7cC2V2RGeHZ")
				.expect("Should be able to parse valid address")
		);
	}

	#[cfg(feature = "mock-hsm")]
	#[tokio::test]
	async fn new_key() {
		let wallet = crate::neo_wallets::MockYubiWallet::mock_random(42)
			.expect("Should be able to create new wallet");
		assert_eq!(wallet.signer().key_id(), 42);

		let msg = "Some data";
		let sig = wallet
			.sign_message(msg.as_bytes())
			.await
			.expect("Should be able to sign message");

		let compressed = wallet.signer().public_key().to_sec1_point(true);
		let verify_key = p256::ecdsa::VerifyingKey::from_sec1_bytes(compressed.as_bytes())
			.expect("Should be able to create verifying key from public key");

		assert!(verify_key.verify(msg.as_bytes(), &sig).is_ok());
	}

	#[cfg(feature = "mock-hsm")]
	#[test]
	fn rejects_invalid_test_keys_and_device_responses() {
		assert!(crate::neo_wallets::MockYubiWallet::mock_from_key(1, &[0; 32]).is_err());
		let mut key = yubihsm::asymmetric::PublicKey {
			algorithm: yubihsm::asymmetric::Algorithm::EcP256,
			bytes: vec![0; 63],
		};
		assert!(YubiHsmSigner::from_public_key((), 1, key.clone()).is_err());
		key.algorithm = yubihsm::asymmetric::Algorithm::EcP384;
		assert!(YubiHsmSigner::from_public_key((), 1, key).is_err());
	}

	// Non-mock tests can be added here for production hardware testing
	#[test]
	fn test_wallet_signer_creation() {
		// This test doesn't require mockhsm and can run in production builds
		// Add tests that don't require actual hardware here

		// Test that the WalletSigner type exists and has correct type parameters
		#[cfg(feature = "yubi")]
		{
			use crate::neo_wallets::WalletSigner;
			use std::marker::PhantomData;

			let _phantom: PhantomData<WalletSigner<YubiHsmSigner>> = PhantomData;
		}

		// Test that required error types exist
		use crate::neo_wallets::wallet::WalletError;
		let _error = WalletError::YubiHsmError("test".to_string());

		// Professional test validates type system without hardware dependency
	}
}
