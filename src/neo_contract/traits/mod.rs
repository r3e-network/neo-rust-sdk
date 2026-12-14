pub use fungible_token::*;
pub use nft::*;
pub use smart_contract::*;
pub use token::*;

mod fungible_token;
mod nft;
mod smart_contract;
mod token;

macro_rules! impl_smart_contract_trait {
	($ty:ident) => {
		impl<'a, P: crate::neo_clients::JsonRpcProvider> crate::neo_contract::SmartContractTrait<'a>
			for $ty<'a, P>
		{
			type P = P;

			fn script_hash(&self) -> primitive_types::H160 {
				self.script_hash
			}

			fn set_script_hash(&mut self, script_hash: primitive_types::H160) {
				self.script_hash = script_hash;
			}

			fn provider(&self) -> Option<&crate::neo_clients::RpcClient<P>> {
				self.provider
			}
		}
	};
	($ty:ident, cached_token) => {
		impl<'a, P: crate::neo_clients::JsonRpcProvider> crate::neo_contract::SmartContractTrait<'a>
			for $ty<'a, P>
		{
			type P = P;

			fn script_hash(&self) -> primitive_types::H160 {
				self.script_hash
			}

			fn set_script_hash(&mut self, script_hash: primitive_types::H160) {
				if self.script_hash != script_hash {
					self.script_hash = script_hash;
					self.total_supply = None;
					self.decimals = None;
					self.symbol = None;
				}
			}

			fn provider(&self) -> Option<&crate::neo_clients::RpcClient<P>> {
				self.provider
			}
		}
	};
}

macro_rules! impl_token_trait {
	($ty:ident) => {
		#[async_trait::async_trait]
		impl<'a, P: crate::neo_clients::JsonRpcProvider> crate::neo_contract::TokenTrait<'a, P>
			for $ty<'a, P>
		{
			fn total_supply(&self) -> Option<u64> {
				self.total_supply
			}

			fn set_total_supply(&mut self, total_supply: u64) {
				self.total_supply = Some(total_supply);
			}

			fn decimals(&self) -> Option<u8> {
				self.decimals
			}

			fn set_decimals(&mut self, decimals: u8) {
				self.decimals = Some(decimals);
			}

			fn symbol(&self) -> Option<String> {
				self.symbol.clone()
			}

			fn set_symbol(&mut self, symbol: String) {
				self.symbol = Some(symbol);
			}
		}
	};
}

pub(crate) use {impl_smart_contract_trait, impl_token_trait};
