use alloy::primitives::{Address as AlloyAddress, U256};
use alloy::sol_types::SolCall;

use crate::neo_clients::HttpProvider as N3HttpProvider;
use crate::neo_error::unified::{ErrorRecovery, NeoError};
use crate::neo_types::{ScriptHash, ScriptHashExtension, TxHash};
use crate::neo_wallets::WalletTrait;
use crate::neo_wallets::wallet::Wallet as N3Wallet;
use crate::neo_x::NeoXBridgeEVM;
use crate::neo_x::bridge::bridge_contract::NeoXBridgeContract;
use crate::neo_x::bridge::evm_bridge::NeoXBridgeContractEVM;
use crate::neo_x::evm::provider::NeoXProvider;
use crate::neo_x::evm::transaction::NeoXTransaction;
use crate::neo_x::evm::wallet::{NEOX_RECEIPT_TIMEOUT, NeoXClient, NeoXWallet};
use crate::sdk::{DecimalAmount, Token};
use std::str::FromStr;

/// Build a [`NeoError::Validation`] for a malformed amount field.
fn amount_validation_error<E: std::fmt::Display>(amount: &str, err: E) -> NeoError {
	NeoError::Validation {
		message: err.to_string(),
		field: "amount".into(),
		value: Some(amount.to_string()),
		recovery: ErrorRecovery::new()
			.suggest("Provide a non-negative decimal value")
			.suggest("Check the token's decimals scale"),
	}
}

/// Gas limit for simple Neo X native token transfers.
const NEOX_TRANSFER_GAS_LIMIT: u64 = 21_000;

/// Gas limit for Neo X bridge contract interactions.
const NEOX_BRIDGE_GAS_LIMIT: u64 = 200_000;

/// Number of decimals for the GAS token on Neo N3.
const GAS_DECIMALS: u8 = 8;

/// Number of decimals for the native token on the Neo X EVM side
/// (18, matching the Ethereum convention the EVM layer follows).
const NEOX_NATIVE_DECIMALS: u8 = 18;

/// Parse a human-readable decimal amount on the given scale into base units.
fn parse_amount_base_units(amount: &str, decimals: u8) -> Result<U256, NeoError> {
	let parsed =
		DecimalAmount::parse(amount, decimals).map_err(|e| amount_validation_error(amount, e))?;
	U256::from_str(parsed.raw()).map_err(|e| amount_validation_error(amount, e))
}

fn bridge_withdrawal_data(
	recipient: ScriptHash,
	total: U256,
	config: &NeoXBridgeEVM::NativeConfig,
) -> Result<Vec<u8>, NeoError> {
	if config.decimalScalingFactor != U256::from(NEOX_NATIVE_DECIMALS - GAS_DECIMALS) {
		return Err(NeoError::transaction(
			"Neo X native bridge",
			"unexpected decimal scaling factor",
		));
	}
	let net = total.checked_sub(config.fee).filter(|v| !v.is_zero()).ok_or_else(|| {
		NeoError::validation(
			"amount",
			Some(total.to_string()),
			"Withdrawal must exceed the bridge fee",
		)
	})?;
	if net < config.minAmount || net > config.maxAmount {
		return Err(NeoError::validation(
			"amount",
			Some(total.to_string()),
			"Net withdrawal outside bridge limits",
		));
	}
	if net % U256::from(10_000_000_000u64) != U256::ZERO {
		return Err(NeoError::validation(
			"amount",
			Some(total.to_string()),
			"Net withdrawal exceeds N3 GAS precision",
		));
	}
	// The SDK stores script hashes in display order, as expected by Solidity.
	Ok(NeoXBridgeEVM::withdrawNativeCall {
		recipient: AlloyAddress::from(recipient.0),
		maxFee: config.fee,
	}
	.abi_encode())
}

fn check_bridge_fee(fee: U256, limit: Option<U256>) -> Result<(), NeoError> {
	if limit.is_some_and(|cap| fee > cap) {
		return Err(NeoError::validation(
			"max_fee",
			limit.map(|v| v.to_string()),
			"Current bridge fee exceeds the specified maximum",
		));
	}
	Ok(())
}

/// Unified Ecosystem Client that pairs a Provider with a Wallet for either Neo N3 or Neo X.
/// Uses the SDK's native Neo N3 APIs and Alloy-backed Neo X APIs behind one interface.
pub enum EcosystemClient<'a> {
	/// N3 Network Client
	N3 {
		/// High-level Neo N3 RPC + transaction client.
		provider: crate::sdk::Neo,
		/// Wallet holding the signing key for outbound N3 transactions.
		wallet: N3Wallet,
	},
	/// Neo X EVM Network Client
	NeoX {
		/// EVM client paired with a Neo X wallet.
		client: NeoXClient<'a, N3HttpProvider>,
	},
}

impl<'a> EcosystemClient<'a> {
	/// Creates a new N3 client
	pub fn new_n3(provider: crate::sdk::Neo, wallet: N3Wallet) -> Self {
		Self::N3 { provider, wallet }
	}

	/// Creates a new Neo X EVM client using standard RPC
	pub fn new_neox(wallet: NeoXWallet, provider: NeoXProvider<'a, N3HttpProvider>) -> Self {
		let client = NeoXClient::new(wallet, provider);
		Self::NeoX { client }
	}

	/// Connects to Neo X through the configured third-party protected RPC endpoint.
	///
	/// Protection characteristics are determined by the endpoint operator; routing through this
	/// endpoint does not guarantee prevention of front-running or sandwich attacks.
	pub fn new_neox_anti_mev(wallet: NeoXWallet) -> Self {
		let provider = NeoXProvider::new_anti_mev(None);
		let client = NeoXClient::new(wallet, provider);
		Self::NeoX { client }
	}

	/// Gets the native gas/token balance of the configured wallet.
	///
	/// Returns a human-readable decimal string on both chains, using each
	/// chain's native scale (8 decimals on Neo N3, 18 on Neo X).
	pub async fn get_balance(&self) -> Result<String, NeoError> {
		match self {
			Self::N3 { provider, wallet } => {
				let address = wallet
					.default_account()
					.ok_or_else(crate::sdk::no_default_account_error)?
					.address_or_scripthash
					.address();
				let balance = provider.get_balance(&address).await?;
				Ok(balance.gas.to_string())
			},
			Self::NeoX { client } => {
				let bal = client
					.get_balance()
					.await
					.map_err(|e| NeoError::network("Neo X balance lookup", e))?;
				// Normalize raw Wei to the same human-decimal form the N3 arm
				// returns, instead of leaking base units to callers.
				let amount = DecimalAmount::try_from_raw(bal.to_string(), NEOX_NATIVE_DECIMALS)
					.map_err(|e| NeoError::Other {
						message: format!("Invalid Neo X balance response: {e}"),
						source: None,
						recovery: ErrorRecovery::new()
							.suggest("Inspect the raw balance returned by the EVM provider"),
					})?;
				Ok(amount.to_fixed_string())
			},
		}
	}

	/// Transfers the native asset (GAS) from the active wallet to the target address.
	///
	/// `amount` is a human-readable decimal string in the native token's scale
	/// on both chains: 8 decimals on Neo N3, 18 decimals on Neo X
	/// For example, "1.5" sends 1.5 GAS on either chain.
	/// N3 returns after broadcast. Neo X waits for a matching successful receipt.
	pub async fn transfer(&self, to: &str, amount: &str) -> Result<TxHash, NeoError> {
		match self {
			Self::N3 { provider, wallet } => {
				let parsed = DecimalAmount::parse(amount, GAS_DECIMALS)
					.map_err(|e| amount_validation_error(amount, e))?;
				let units = parsed.raw_vm_integer().ok_or_else(|| {
					amount_validation_error(amount, "Amount exceeds the N3 VM integer range")
				})?;
				provider.transfer_exact(wallet, to, units, Token::GAS).await
			},
			Self::NeoX { client } => {
				let to_addr = primitive_types::H160::from_str(to).map_err(|e| {
					NeoError::validation("to", Some(to.to_string()), &e.to_string())
				})?;
				let value = parse_amount_base_units(amount, NEOX_NATIVE_DECIMALS)?;

				let gas_price = client
					.provider
					.get_gas_price_exact()
					.await
					.map_err(|err| NeoError::network("Neo X gas price", err))?;
				let request = NeoXTransaction::build_legacy_request(
					Some(to_addr),
					vec![],
					value,
					NEOX_TRANSFER_GAS_LIMIT,
					gas_price,
				);
				let receipt =
					client.send_transaction_request_checked(request, NEOX_RECEIPT_TIMEOUT).await?;
				Ok(primitive_types::H256(receipt.transaction_hash.0))
			},
		}
	}

	/// Submit a native GAS bridge transaction using the current bridge fee.
	///
	/// The human-readable amount is the total source-chain budget including
	/// the bridge fee. Network fees are separate. The destination receives the
	/// remainder. Success on the source chain does not confirm destination delivery.
	/// Use [Self::bridge_with_max_fee] to bound the fee before signing.
	pub async fn bridge_to_other_chain(
		&self,
		destination_address: &str,
		amount: &str,
	) -> Result<String, NeoError> {
		let hash = self.bridge_native(destination_address, amount, None).await?;
		let direction = match self {
			Self::N3 { .. } => "N3 -> Neo X",
			Self::NeoX { .. } => "Neo X -> N3",
		};
		Ok(format!("{direction} Bridge Transaction Sent: {hash:#x}"))
	}

	/// Submit a native bridge transaction with a user-specified bridge fee limit.
	/// Both amounts are decimal GAS on the source chain. Returns the source
	/// transaction hash. The total includes the bridge fee and excludes network fees.
	pub async fn bridge_with_max_fee(
		&self,
		destination_address: &str,
		amount: &str,
		max_fee: &str,
	) -> Result<TxHash, NeoError> {
		self.bridge_native(destination_address, amount, Some(max_fee)).await
	}

	async fn bridge_native(
		&self,
		destination_address: &str,
		amount: &str,
		max_fee: Option<&str>,
	) -> Result<TxHash, NeoError> {
		let decimals = match self {
			Self::N3 { .. } => GAS_DECIMALS,
			Self::NeoX { .. } => NEOX_NATIVE_DECIMALS,
		};
		let total = parse_amount_base_units(amount, decimals)?;
		if total.is_zero() {
			return Err(amount_validation_error(amount, "Bridge amount must be positive"));
		}
		let limit = max_fee
			.map(|text| {
				parse_amount_base_units(text, decimals)
					.map_err(|err| NeoError::validation("max_fee", Some(text), err.message()))
			})
			.transpose()?;
		let invalid_destination = || {
			NeoError::validation(
				"destination_address",
				Some(destination_address),
				"Invalid or zero destination on the receiving chain",
			)
		};
		match self {
			Self::N3 { provider, wallet } => {
				let to = destination_address
					.parse::<ScriptHash>()
					.ok()
					.filter(|h| !h.is_zero())
					.ok_or_else(invalid_destination)?;
				let total =
					u64::try_from(total).map_err(|err| amount_validation_error(amount, err))?;
				let account =
					wallet.default_account().ok_or_else(crate::sdk::no_default_account_error)?;
				let rpc = provider.client();
				let magic = rpc
					.get_node_version()
					.await
					.map_err(|err| NeoError::provider("query bridge network", err))?
					.protocol
					.network;
				let expected = match provider.network() {
					super::Network::MainNet => neo3_primitives::constants::MAINNET_MAGIC,
					super::Network::TestNet => neo3_primitives::constants::TESTNET_MAGIC,
					super::Network::Custom(_) => magic,
				};
				if magic != expected
					|| rpc
						.signing_network(super::wallet_network(wallet)?)
						.await
						.map_err(|err| NeoError::provider("check signing network", err))?
						!= magic
				{
					return Err(NeoError::validation(
						"network",
						Some(magic.to_string()),
						"Bridge endpoint and signing network disagree",
					));
				}
				let bridge = NeoXBridgeContract::for_network(magic, Some(rpc))
					.map_err(|e| NeoError::transaction("Select N3 bridge", e))?;
				let fee = bridge
					.native_deposit_fee()
					.await
					.map_err(|e| NeoError::transaction("Read native deposit fee", e))?;
				check_bridge_fee(U256::from(fee), limit)?;
				let net = total.checked_sub(fee).filter(|&v| v > 0).ok_or_else(|| {
					amount_validation_error(amount, "Deposit must exceed the bridge fee")
				})?;
				let builder = bridge
					.deposit_native(to, net, fee, account)
					.await
					.map_err(|e| NeoError::transaction("Neo X native deposit", e))?;
				let mut tx = builder
					.prepare_signing()
					.map_err(|e| NeoError::transaction("Prepare bridge deposit", e))?
					.sign_with_checks(magic, false, |_, _| Ok(()))
					.await
					.map_err(|e| NeoError::transaction("Sign bridge deposit", e))?;
				let result = super::send_tx_with_retry(
					&mut tx,
					1,
					std::time::Duration::ZERO,
					"Send bridge deposit",
				)
				.await;
				let response = provider.finish_submission(result).await?;
				Ok(response.hash)
			},
			Self::NeoX { client } => {
				let recipient = ScriptHash::from_address(destination_address)
					.ok()
					.filter(|h| !h.is_zero())
					.ok_or_else(invalid_destination)?;
				let evm =
					client.provider.evm_provider().ok_or_else(|| NeoError::Configuration {
						message: "No EVM provider configured".into(),
						field: Some("evm_provider".into()),
						recovery: ErrorRecovery::new()
							.suggest("Configure an HTTP or HTTPS endpoint"),
					})?;
				let bridge = NeoXBridgeContractEVM::default_bridge(evm).map_err(|e| {
					NeoError::contract(
						"Bind Neo X bridge",
						Some("NeoXBridgeEVM".into()),
						Some("default_bridge".into()),
						e,
					)
				})?;
				let config = bridge.native_config().await.map_err(|e| {
					NeoError::transaction("Read native withdrawal configuration", e)
				})?;
				check_bridge_fee(config.fee, limit)?;
				let data = bridge_withdrawal_data(recipient, total, &config)?;
				let gas_price = client
					.provider
					.get_gas_price_exact()
					.await
					.map_err(|err| NeoError::network("Neo X gas price", err))?;
				let request = NeoXTransaction::build_legacy_request(
					Some(ScriptHash::from(bridge.address().into_array())),
					data,
					total,
					NEOX_BRIDGE_GAS_LIMIT,
					gas_price,
				);
				let receipt =
					client.send_transaction_request_checked(request, NEOX_RECEIPT_TIMEOUT).await?;
				Ok(TxHash::from(receipt.transaction_hash.0))
			},
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parse_amount_uses_chain_specific_scale() {
		// Neo X native token: 18 decimals — "1.5" means 1.5 GAS, not 1.5 Wei.
		let neox = parse_amount_base_units("1.5", NEOX_NATIVE_DECIMALS).unwrap();
		assert_eq!(neox, U256::from(1_500_000_000_000_000_000u64));

		// Whole numbers and zero parse cleanly.
		assert_eq!(parse_amount_base_units("0", NEOX_NATIVE_DECIMALS).unwrap(), U256::ZERO);
	}

	#[test]
	fn parse_amount_rejects_invalid_and_over_precise_input() {
		// More than 18 fractional digits cannot be represented exactly.
		assert!(parse_amount_base_units("0.1234567890123456789", NEOX_NATIVE_DECIMALS).is_err());
		// Negative and non-numeric inputs are rejected.
		assert!(parse_amount_base_units("-1", NEOX_NATIVE_DECIMALS).is_err());
		assert!(parse_amount_base_units("abc", NEOX_NATIVE_DECIMALS).is_err());
		assert!(parse_amount_base_units("", NEOX_NATIVE_DECIMALS).is_err());
	}

	#[test]
	fn neox_withdrawal_keeps_address_order_and_uses_the_quoted_fee() {
		let hash = ScriptHash::from_str("1234567890abcdef1234567890abcdef12345678").unwrap();
		let unit = U256::from(10_000_000_000u64);
		let mut cfg = NeoXBridgeEVM::NativeConfig {
			fee: unit,
			minAmount: unit,
			maxAmount: unit * U256::from(2),
			maxDeposits: U256::from(100),
			decimalScalingFactor: U256::from(10),
		};
		let data = bridge_withdrawal_data(hash, unit + unit, &cfg).unwrap();
		assert_eq!(data.len(), 68);
		assert_eq!(
			&data[..4],
			&alloy::primitives::keccak256("withdrawNative(address,uint256)")[..4]
		);
		assert_eq!(&data[4..16], &[0u8; 12]);
		assert_eq!(&data[16..36], hash.as_bytes());
		assert_eq!(&data[36..], &unit.to_be_bytes::<32>());
		assert!(check_bridge_fee(unit, Some(unit)).is_ok());
		assert!(check_bridge_fee(unit, Some(U256::ZERO)).is_err());
		for total in [unit, unit + unit + U256::from(1), unit * U256::from(4)] {
			assert!(bridge_withdrawal_data(hash, total, &cfg).is_err());
		}
		cfg.decimalScalingFactor = U256::from(9);
		assert!(bridge_withdrawal_data(hash, unit + unit, &cfg).is_err());
	}

	#[test]
	fn neox_balance_formats_as_human_decimal() {
		// The NeoX get_balance arm converts raw Wei into a fixed decimal string.
		let bal = U256::from(1_500_000_000_000_000_000u64);
		let amount = DecimalAmount::try_from_raw(bal.to_string(), NEOX_NATIVE_DECIMALS).unwrap();
		assert_eq!(amount.to_fixed_string(), "1.500000000000000000");
	}
}
