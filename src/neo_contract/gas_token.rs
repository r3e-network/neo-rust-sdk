use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::traits::{FungibleTokenTrait, SmartContractTrait},
	neo_types::{
		ScriptHash,
		serde_with_utils::{deserialize_script_hash, serialize_script_hash},
	},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GasToken<'a, P: JsonRpcProvider> {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	script_hash: ScriptHash,
	#[serde(skip_serializing_if = "Option::is_none")]
	total_supply: Option<u64>,
	#[serde(skip_serializing_if = "Option::is_none")]
	decimals: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	symbol: Option<String>,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
}

impl<'a, P: JsonRpcProvider> GasToken<'a, P> {
	pub const NAME: &'static str = "GasToken";
	pub const DECIMALS: u8 = 8;
	pub const SYMBOL: &'static str = "GAS";

	pub fn new(provider: Option<&'a RpcClient<P>>) -> Self {
		Self {
			script_hash: Self::calc_native_contract_hash_unchecked(Self::NAME),
			total_supply: None,
			decimals: Some(Self::DECIMALS),
			symbol: Some(Self::SYMBOL.to_string()),
			provider,
		}
	}
}

crate::neo_contract::traits::impl_token_trait!(GasToken);
crate::neo_contract::traits::impl_smart_contract_trait!(GasToken, cached_token);

#[async_trait]
impl<'a, P: JsonRpcProvider> FungibleTokenTrait<'a, P> for GasToken<'a, P> {}
