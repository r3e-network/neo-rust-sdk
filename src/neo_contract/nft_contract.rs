use async_trait::async_trait;
use primitive_types::H160;

use crate::{
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::traits::NonFungibleTokenTrait,
};

#[derive(Debug)]
pub struct NftContract<'a, P: JsonRpcProvider> {
	script_hash: H160,
	total_supply: Option<u64>,
	decimals: Option<u8>,
	symbol: Option<String>,
	provider: Option<&'a RpcClient<P>>,
}

impl<'a, P: JsonRpcProvider> NftContract<'a, P> {
	pub fn new(script_hash: &H160, provider: Option<&'a RpcClient<P>>) -> Self {
		Self {
			script_hash: *script_hash,
			total_supply: None,
			decimals: None,
			symbol: None,
			provider,
		}
	}
}

crate::neo_contract::traits::impl_token_trait!(NftContract);
crate::neo_contract::traits::impl_smart_contract_trait!(NftContract, cached_token);

#[async_trait]
impl<'a, P: JsonRpcProvider> NonFungibleTokenTrait<'a, P> for NftContract<'a, P> {}
