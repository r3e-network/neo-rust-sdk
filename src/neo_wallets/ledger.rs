use std::{fmt, sync::Arc};

use crate::{
	Address, ScriptHashExtension, builder::Transaction, neo_clients::JsonRpcProvider,
	neo_wallets::WalletError,
};
use coins_ledger::transports::LedgerAsync;
use primitive_types::H160;
use sha2::Digest;

/// Neo N3 APDU commands for Ledger devices.
mod apdu {
	use coins_ledger::common::APDUCommand;

	fn encode_derivation_path(derivation_path: &[u32], payload: &[u8]) -> Result<Vec<u8>, String> {
		let len = u8::try_from(derivation_path.len())
			.map_err(|_| "Derivation path exceeds 255 components".to_string())?;
		let mut data = Vec::with_capacity(1 + derivation_path.len() * 4 + payload.len());
		data.push(len);
		for &item in derivation_path {
			data.extend_from_slice(&item.to_be_bytes());
		}
		data.extend_from_slice(payload);
		Ok(data)
	}

	/// APDU command to get the Neo N3 address for a given derivation path.
	pub(crate) fn get_address(
		derivation_path: &[u32],
		display: bool,
	) -> Result<APDUCommand, String> {
		let data = encode_derivation_path(derivation_path, &[])?;
		Ok(APDUCommand {
			cla: 0x80,
			ins: 0x02,
			p1: if display { 0x01 } else { 0x00 },
			p2: 0x00,
			data: data.into(),
			response_len: Some(65),
		})
	}

	/// APDU command to sign a Neo N3 transaction.
	pub(crate) fn sign_tx(derivation_path: &[u32], tx_hash: &[u8]) -> Result<APDUCommand, String> {
		let data = encode_derivation_path(derivation_path, tx_hash)?;
		Ok(APDUCommand {
			cla: 0x80,
			ins: 0x04,
			p1: 0x00,
			p2: 0x00,
			data: data.into(),
			response_len: Some(64),
		})
	}

	/// APDU command to sign a Neo N3 message.
	pub(crate) fn sign_message(
		derivation_path: &[u32],
		message_hash: &[u8],
	) -> Result<APDUCommand, String> {
		let data = encode_derivation_path(derivation_path, message_hash)?;
		Ok(APDUCommand {
			cla: 0x80,
			ins: 0x08,
			p1: 0x00,
			p2: 0x00,
			data: data.into(),
			response_len: Some(64),
		})
	}
}

/// Represents a hierarchical deterministic path for Neo N3 accounts.
#[derive(Debug, Clone)]
pub enum HDPath {
	/// Ledger Live-style derivation path: m/44'/888'/0'/0/0
	LedgerLive(u32),
	/// Legacy derivation path: m/44'/888'/0'/0
	Legacy(u32),
	/// Custom derivation path
	Custom(Vec<u32>),
}

impl HDPath {
	/// Converts the HD path to a vector of integers.
	pub fn to_vec(&self) -> Vec<u32> {
		match self {
			HDPath::LedgerLive(index) => {
				vec![44 + 0x80000000, 888 + 0x80000000, 0x80000000, 0, *index]
			},
			HDPath::Legacy(index) => {
				vec![44 + 0x80000000, 888 + 0x80000000, 0x80000000, *index]
			},
			HDPath::Custom(path) => path.clone(),
		}
	}
}

/// A Ledger hardware wallet signer for Neo N3.
pub struct LedgerWallet<T: LedgerAsync> {
	/// The Ledger device
	pub(crate) ledger: Arc<T>,
	/// The derivation path
	pub(crate) derivation_path: HDPath,
	/// The wallet's address
	pub(crate) address: Option<Address>,
	/// The network ID
	pub(crate) network: Option<u64>,
}

impl<T: LedgerAsync> LedgerWallet<T> {
	/// Creates a new Ledger wallet with the specified derivation path and account index.
	pub async fn new(ledger: T, derivation_path: HDPath) -> Result<Self, WalletError> {
		let ledger = Arc::new(ledger);
		let mut wallet = Self { ledger, derivation_path, address: None, network: None };

		// Derive the address
		wallet.address = Some(wallet.get_address().await?);

		Ok(wallet)
	}

	/// Gets the Neo N3 address for the current derivation path.
	pub async fn get_address(&self) -> Result<Address, WalletError> {
		let path = self.derivation_path.to_vec();
		let command = apdu::get_address(&path, false).map_err(WalletError::LedgerError)?;

		let response = self
			.ledger
			.exchange(&command)
			.await
			.map_err(|e| WalletError::LedgerError(format!("Failed to get address: {e}")))?;

		if response.retcode() != 0x9000 {
			return Err(WalletError::LedgerError(format!(
				"Ledger error: {:x}",
				response.retcode()
			)));
		}

		// The response data contains the public key and the Neo N3 address
		// Extract the public key (first 65 bytes) and derive the address
		let data = response
			.data()
			.ok_or_else(|| WalletError::LedgerError("No data in response".to_string()))?;
		if data.len() < 65 {
			return Err(WalletError::LedgerError("Invalid response data length".to_string()));
		}

		let public_key = &data[0..65];
		// Convert the public key to a Neo N3 address via ScriptHash
		let script_hash = H160::from_public_key(public_key)
			.map_err(|e| WalletError::LedgerError(format!("Failed to derive address: {e}")))?;

		Ok(script_hash.to_address())
	}

	fn parse_signature_response(
		response: &coins_ledger::common::APDUAnswer,
	) -> Result<p256::ecdsa::Signature, WalletError> {
		if response.retcode() != 0x9000 {
			return Err(WalletError::LedgerError(format!(
				"Ledger error: {:x}",
				response.retcode()
			)));
		}

		let data = response
			.data()
			.ok_or_else(|| WalletError::LedgerError("No data in response".to_string()))?;
		if data.len() != 64 {
			return Err(WalletError::LedgerError("Invalid signature length".to_string()));
		}

		p256::ecdsa::Signature::from_slice(data)
			.map_err(|e| WalletError::LedgerError(format!("Failed to create signature: {e}")))
	}

	/// Signs a transaction using the Ledger device.
	pub async fn sign_transaction<'a, P: JsonRpcProvider + 'static>(
		&self,
		tx: &Transaction<'a, P>,
	) -> Result<p256::ecdsa::Signature, WalletError> {
		let path = self.derivation_path.to_vec();

		// Get the transaction hash
		let expected =
			self.network.map(u32::try_from).transpose().map_err(|_| {
				WalletError::AccountState("N3 network magic must fit in u32".into())
			})?;
		let tx_hash = tx.checked_signing_data(expected).await?;

		// Create the APDU command
		let command = apdu::sign_tx(&path, &tx_hash).map_err(WalletError::LedgerError)?;

		// Send the command to the Ledger device
		let response =
			self.ledger.exchange(&command).await.map_err(|e| {
				WalletError::LedgerError(format!("Failed to sign transaction: {e}"))
			})?;

		Self::parse_signature_response(&response)
	}

	/// Signs a message using the Ledger device.
	pub async fn sign_message(
		&self,
		message: &[u8],
	) -> Result<p256::ecdsa::Signature, WalletError> {
		let path = self.derivation_path.to_vec();

		// Hash the message using SHA-256
		let message_hash = sha2::Sha256::digest(message);

		// Create the APDU command
		let command = apdu::sign_message(&path, &message_hash).map_err(WalletError::LedgerError)?;

		// Send the command to the Ledger device
		let response = self
			.ledger
			.exchange(&command)
			.await
			.map_err(|e| WalletError::LedgerError(format!("Failed to sign message: {e}")))?;

		Self::parse_signature_response(&response)
	}
}

// Implement Debug for LedgerWallet
impl<T: LedgerAsync> fmt::Debug for LedgerWallet<T> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("LedgerWallet")
			.field("derivation_path", &self.derivation_path)
			.field("address", &self.address)
			.field("network", &self.network)
			.finish()
	}
}

#[cfg(test)]
mod tests {
	#[test]
	fn p256_ecdsa_signature_from_slice_parses_64_byte_raw_signature() {
		let mut raw = [0u8; 64];
		raw[31] = 1;
		raw[63] = 2;
		let sig = p256::ecdsa::Signature::from_slice(&raw).expect("valid P-256 scalars");
		assert_eq!(sig.to_bytes().as_slice(), &raw);
	}
}
