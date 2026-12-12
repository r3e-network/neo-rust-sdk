use alloy::primitives::U256 as AlloyU256;
use alloy::providers::{Provider, RootProvider};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

use crate::{
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::ContractError,
};

/// Neo X MainNet Anti-MEV RPC endpoint.
pub const NEO_X_MAINNET_MEV_RPC: &str = "https://mainnet-1.rpc.banelabs.org";

/// Neo X EVM provider for interacting with the Neo X EVM-compatible chain.
///
/// The EVM side is powered by alloy (the maintained successor to ethers-rs).
#[derive(Debug, Clone, Serialize)]
pub struct NeoXProvider<'a, P: JsonRpcProvider> {
	rpc_url: String,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
	#[serde(skip)]
	evm_provider: Option<Arc<RootProvider>>,
}

fn http_provider(endpoint: &str) -> Option<Arc<RootProvider>> {
	let url = url::Url::parse(endpoint).ok()?;
	if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
		return None;
	}
	Some(Arc::new(RootProvider::new_http(url)))
}

// The serialized configuration contains the EVM endpoint only. Rebuild the
// transport without making a network request. The borrowed N3 client is local.
impl<'de, P: JsonRpcProvider> Deserialize<'de> for NeoXProvider<'_, P> {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		struct Config {
			rpc_url: String,
		}
		let Config { rpc_url } = Config::deserialize(deserializer)?;
		let evm_provider = http_provider(&rpc_url)
			.ok_or_else(|| serde::de::Error::custom("Expected a Neo X HTTP or HTTPS endpoint"))?;
		Ok(Self { rpc_url, provider: None, evm_provider: Some(evm_provider) })
	}
}

impl<'a, P: JsonRpcProvider + 'static> NeoXProvider<'a, P> {
	/// Creates a new NeoXProvider instance with the specified RPC URL
	///
	/// # Arguments
	///
	/// * `rpc_url` - The RPC URL for the Neo X chain
	/// * `provider` - An optional reference to an RPC client (Neo N3)
	///
	/// # Returns
	///
	/// A new NeoXProvider instance
	pub fn new(rpc_url: &str, provider: Option<&'a RpcClient<P>>) -> Self {
		let evm_provider = http_provider(rpc_url);
		Self { rpc_url: rpc_url.to_string(), provider, evm_provider }
	}

	/// Creates a provider using a third-party RPC endpoint marketed as Anti-MEV.
	///
	/// This only selects the endpoint; any MEV mitigation is service-dependent and not guaranteed.
	pub fn new_anti_mev(provider: Option<&'a RpcClient<P>>) -> Self {
		Self::new(NEO_X_MAINNET_MEV_RPC, provider)
	}

	/// Gets the RPC URL for the Neo X chain
	///
	/// # Returns
	///
	/// The RPC URL as a string
	pub fn rpc_url(&self) -> &str {
		&self.rpc_url
	}

	/// Sets the RPC URL for the Neo X chain
	///
	/// # Arguments
	///
	/// * `rpc_url` - The new RPC URL
	pub fn set_rpc_url(&mut self, rpc_url: &str) {
		self.rpc_url = rpc_url.to_string();
		self.evm_provider = http_provider(rpc_url);
	}

	/// Returns the underlying alloy provider for advanced EVM operations
	pub fn evm_provider(&self) -> Option<Arc<RootProvider>> {
		self.evm_provider.clone()
	}

	/// Gets the chain ID for the Neo X chain
	///
	/// # Returns
	///
	/// The chain ID as a u64
	///
	/// # Errors
	///
	/// Returns ContractError if the RPC call fails or if no provider is configured
	pub async fn chain_id(&self) -> Result<u64, ContractError> {
		// Prefer standard EVM RPC if evm_provider is available
		if let Some(evm) = &self.evm_provider {
			match evm.get_chain_id().await {
				Ok(id) => return Ok(id),
				Err(err) if self.provider.is_none() => {
					return Err(ContractError::InvalidStateError(format!(
						"Neo X chain ID query failed: {err}"
					)));
				},
				Err(_) => {},
			}
		}

		let provider = self.provider.ok_or_else(|| {
			ContractError::ProviderNotSet(
				"Provider is required to query Neo X chain ID".to_string(),
			)
		})?;

		let value: Value =
			provider.request("neo_chainId", ()).await.map_err(ContractError::from)?;

		Self::parse_chain_id_value(value)
	}

	/// Gets the native balance for an EVM address via the alloy provider.
	pub async fn get_balance(
		&self,
		address: alloy::primitives::Address,
	) -> Result<AlloyU256, ContractError> {
		let evm = self.evm_provider.as_ref().ok_or_else(|| {
			ContractError::ProviderNotSet("EVM provider required for balance query".to_string())
		})?;
		evm.get_balance(address).await.map_err(|e| {
			ContractError::InvalidStateError(format!("alloy balance query failed: {e}"))
		})
	}

	/// Gets the current gas price in wei. Returns an error on overflow.
	/// Use [Self::get_gas_price_exact] for the full provider value.
	pub async fn get_gas_price(&self) -> Result<u64, ContractError> {
		u64::try_from(self.get_gas_price_exact().await?)
			.map_err(|_| ContractError::InvalidStateError("Neo X gas price exceeds u64".into()))
	}

	/// Returns the full gas price in wei supplied by the EVM provider.
	pub async fn get_gas_price_exact(&self) -> Result<u128, ContractError> {
		let evm = self.evm_provider.as_ref().ok_or_else(|| {
			ContractError::ProviderNotSet("EVM provider required for gas price query".to_string())
		})?;
		evm.get_gas_price().await.map_err(|e| {
			ContractError::InvalidStateError(format!("alloy gas price query failed: {e}"))
		})
	}

	fn parse_chain_id_value(value: Value) -> Result<u64, ContractError> {
		match value {
			Value::String(raw) => {
				let trimmed = raw.trim();
				if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X"))
				{
					u64::from_str_radix(hex, 16).map_err(|_| {
						ContractError::InvalidArgError(format!(
							"Invalid Neo X chain ID hex value: {}",
							trimmed
						))
					})
				} else {
					trimmed.parse::<u64>().map_err(|_| {
						ContractError::InvalidArgError(format!(
							"Invalid Neo X chain ID value: {}",
							trimmed
						))
					})
				}
			},
			Value::Number(number) => number.as_u64().ok_or_else(|| {
				ContractError::InvalidArgError(
					"Neo X chain ID number is not representable as u64".to_string(),
				)
			}),
			other => Err(ContractError::InvalidArgError(format!(
				"Unexpected Neo X chain ID response: {}",
				other
			))),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{MockProvider, RpcClient};

	#[tokio::test]
	async fn chain_id_queries_provider() {
		let provider = MockProvider::new();
		provider.push_result("neo_chainId", Value::String("0xba93".to_string()));
		let client = RpcClient::new(provider);
		let provider = NeoXProvider::new("invalid://url", Some(&client));

		let chain_id = provider.chain_id().await.unwrap();
		assert_eq!(chain_id, 47763);
	}

	#[tokio::test]
	async fn chain_id_requires_provider() {
		let provider: NeoXProvider<'_, MockProvider> = NeoXProvider::new("invalid://url", None);

		let err = provider.chain_id().await.unwrap_err();
		assert!(
			matches!(err, ContractError::ProviderNotSet(message) if message.contains("chain ID"))
		);
	}

	#[test]
	fn parse_chain_id_value_rejects_invalid_strings() {
		let err =
			NeoXProvider::<MockProvider>::parse_chain_id_value(Value::String("wat".to_string()))
				.unwrap_err();
		assert!(
			matches!(err, ContractError::InvalidArgError(message) if message.contains("Invalid Neo X chain ID"))
		);
	}
}
