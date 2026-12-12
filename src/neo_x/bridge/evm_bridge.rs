use alloy::primitives::{Address, U256};
use alloy::providers::RootProvider;
use alloy::sol;
use std::sync::Arc;

use crate::neo_contract::ContractError;

// sol! binding for the Neo X EVM Bridge Contract.
// (alloy::sol! is the maintained successor to ethers::contract::abigen!.)
sol! {
	#[sol(rpc)]
	interface NeoXBridgeEVM {
		struct State {
			uint256 nonce;
			bytes32 root;
		}
		struct NativeConfig {
			uint256 fee;
			uint256 minAmount;
			uint256 maxAmount;
			uint256 maxDeposits;
			uint256 decimalScalingFactor;
		}
		function nativeBridge() external view returns (bool paused, State memory deposits, State memory withdrawals, NativeConfig memory config);
		function withdrawNative(address recipient, uint256 maxFee) external payable;
		// Retain the original bindings for custom contracts.
		function withdraw(address token, uint256 amount, string memory destination) external payable;
		function getFee(address token) external view returns (uint256);
	}
}

/// A wrapper around the Neo X bridge contract on the EVM side.
/// Used to bridge assets from Neo X back to Neo N3.
pub struct NeoXBridgeContractEVM {
	contract: NeoXBridgeEVM::NeoXBridgeEVMInstance<Arc<RootProvider>>,
}

impl NeoXBridgeContractEVM {
	/// Creates a new NeoXBridgeContractEVM instance with an explicit contract address.
	pub fn new(address: Address, provider: Arc<RootProvider>) -> Self {
		let contract = NeoXBridgeEVM::new(address, provider);
		Self { contract }
	}

	/// Creates an instance using `NEOX_BRIDGE_EVM_ADDRESS`.
	pub fn default_bridge(provider: Arc<RootProvider>) -> Result<Self, ContractError> {
		let configured = std::env::var("NEOX_BRIDGE_EVM_ADDRESS").map_err(|_| {
			ContractError::InvalidStateError(
				"NEOX_BRIDGE_EVM_ADDRESS must be set to the deployed Neo X bridge contract address"
					.to_string(),
			)
		})?;
		let address: Address = configured.parse().map_err(|e| {
			ContractError::InvalidArgError(format!(
				"Invalid NEOX_BRIDGE_EVM_ADDRESS '{}': {}",
				configured, e
			))
		})?;
		if address == Address::ZERO {
			return Err(ContractError::InvalidArgError(
				"NEOX_BRIDGE_EVM_ADDRESS must not be the zero address".to_string(),
			));
		}
		Ok(Self::new(address, provider))
	}

	/// Returns the on-chain address of the bridge contract.
	pub fn address(&self) -> Address {
		*self.contract.address()
	}

	/// Read the version 3 native bridge state and bounds in Neo X base units.
	pub async fn native_config(&self) -> Result<NeoXBridgeEVM::NativeConfig, ContractError> {
		let state = self.contract.nativeBridge().call().await.map_err(|err| {
			ContractError::InvalidStateError(format!("Neo X native bridge configuration: {err}"))
		})?;
		if state.paused {
			return Err(ContractError::InvalidStateError("Neo X native bridge is paused".into()));
		}
		Ok(state.config)
	}

	/// Query a custom bridge implementing the original getFee method.
	/// For the v3 native bridge use [Self::native_config].
	pub async fn get_fee(&self, token: Address) -> Result<U256, alloy::contract::Error> {
		self.contract.getFee(token).call().await
	}
}
