//! Native oracle pricing. A deployed contract must initiate an oracle
//! request so the network can identify the callback contract.

use async_trait::async_trait;
use primitive_types::H160;

use crate::{
	neo_builder::TransactionBuilder,
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::{ContractError, SmartContractTrait, token_integer},
	neo_types::ContractParameter,
};

/// Read the N3 oracle request fee or prepare a committee price change.
#[derive(Debug, Clone)]
pub struct OracleContract<'a, P: JsonRpcProvider> {
	provider: Option<&'a RpcClient<P>>,
	script_hash: H160,
}

impl<'a, P: JsonRpcProvider + 'static> OracleContract<'a, P> {
	/// Native contract name used to derive the script hash.
	pub const NAME: &'static str = "OracleContract";

	/// Use `None` for offline script construction.
	pub fn new(provider: Option<&'a RpcClient<P>>) -> Self {
		Self { provider, script_hash: Self::calc_native_contract_hash_unchecked(Self::NAME) }
	}

	/// Current request fee in GAS base units, excluding response execution.
	pub async fn get_price(&self) -> Result<i64, ContractError> {
		let price: i64 = token_integer(self, "getPrice", vec![]).await?;
		if price == 0 {
			return Err(ContractError::InvalidResponse(
				"Oracle request price must be positive".into(),
			));
		}
		Ok(price)
	}

	/// Prepare an unsigned `setPrice` call in GAS base units.
	/// The native contract requires committee authorization for execution.
	pub async fn set_price(&self, price: i64) -> Result<TransactionBuilder<'_, P>, ContractError> {
		if price <= 0 {
			return Err(ContractError::InvalidArgError(
				"Oracle request price must be positive".into(),
			));
		}
		self.invoke_function("setPrice", vec![ContractParameter::integer(price.into())])
			.await
	}
}

#[async_trait]
impl<'a, P: JsonRpcProvider> SmartContractTrait<'a> for OracleContract<'a, P> {
	type P = P;

	fn script_hash(&self) -> H160 {
		self.script_hash
	}

	fn provider(&self) -> Option<&RpcClient<P>> {
		self.provider
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::MockProvider;
	use serde_json::json;

	#[tokio::test]
	async fn request_fee_checks_native_hash_units_and_shape() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let oracle = OracleContract::new(Some(&client));
		let hash = "fe924b7cfe89ddd271abaf7210a80a7e11178758";
		assert_eq!(hex::encode(oracle.script_hash()), hash);
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[{"type":"Integer","value":"50000000"}]}),
		);
		assert_eq!(oracle.get_price().await.unwrap(), 50_000_000);
		provider
			.assert_request("invokefunction", json!([hash, "getPrice", [], []]))
			.unwrap();
		for value in ["0", "-1", "9223372036854775808"] {
			provider.push_result(
				"invokefunction",
				json!({"state":"HALT","stack":[{"type":"Integer","value":value}]}),
			);
			assert!(oracle.get_price().await.is_err());
		}
	}

	#[tokio::test]
	async fn setting_a_positive_price_only_builds_the_committee_script() {
		let oracle = OracleContract::<MockProvider>::new(None);
		assert!(matches!(oracle.get_price().await, Err(ContractError::ProviderNotSet(_))));
		assert!(oracle.set_price(0).await.is_err());
		assert!(oracle.set_price(-1).await.is_err());
		let tx = oracle.set_price(1).await.unwrap();
		assert!(tx.signers().is_empty());
		assert_eq!(
			hex::encode(tx.script().as_ref().unwrap()),
			"1111c01f0c0873657450726963650c14588717117e0aa81072afab71d2dd89fe7c4b92fe41627d5b52"
		);
	}
}
