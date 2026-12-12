use async_trait::async_trait;
use num_bigint::{BigInt, Sign};
use primitive_types::H160;

use crate::{
	builder::{AccountSigner, TransactionBuilder},
	neo_clients::JsonRpcProvider,
	neo_contract::{ContractError, SmartContractTrait},
	neo_protocol::Account,
	neo_types::{ContractParameter, NNSName, StackItem},
};

// Token metadata and balances must be non-negative VM integers. Avoid the
// general-purpose as_int coercions of booleans and pointers, and keep the
// full width until conversion to the caller's requested type.
pub(crate) async fn token_integer<'a, T>(
	contract: &(impl SmartContractTrait<'a> + ?Sized),
	method: &str,
	params: Vec<ContractParameter>,
) -> Result<T, ContractError>
where
	T: TryFrom<i64> + TryFrom<BigInt>,
{
	let item = contract.call_function_returning_item(method, params).await?;
	decode_token_integer(&item, method)
}

pub(crate) fn decode_token_integer<T>(item: &StackItem, method: &str) -> Result<T, ContractError>
where
	T: TryFrom<i64> + TryFrom<BigInt>,
{
	let invalid =
		|| ContractError::InvalidResponse(format!("{method} is outside the supported range"));
	let negative = || ContractError::InvalidResponse(format!("{method} cannot be negative"));
	match item {
		StackItem::Integer(value) if *value >= 0 => T::try_from(*value).map_err(|_| invalid()),
		StackItem::BigInteger(bytes) if bytes.len() <= 32 => {
			let value = BigInt::from_signed_bytes_le(bytes);
			if value.sign() == Sign::Minus {
				return Err(negative());
			}
			T::try_from(value).map_err(|_| invalid())
		},
		StackItem::Integer(_) => Err(negative()),
		StackItem::BigInteger(_) => Err(invalid()),
		_ => Err(ContractError::UnexpectedReturnType(format!("{method} must return an integer"))),
	}
}

pub(crate) fn decode_token_symbol(item: &StackItem) -> Result<&str, ContractError> {
	let (StackItem::ByteString(bytes) | StackItem::Buffer(bytes)) = item else {
		return Err(ContractError::UnexpectedReturnType("symbol must return text".into()));
	};
	let text = std::str::from_utf8(bytes)
		.map_err(|_| ContractError::InvalidResponse("Invalid UTF-8 token symbol".into()))?;
	if text.is_empty() || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
		return Err(ContractError::InvalidResponse("Invalid token symbol".into()));
	}
	Ok(text)
}

pub(crate) fn with_sender<'a, P: JsonRpcProvider>(
	builder: TransactionBuilder<'a, P>,
	from: &Account,
) -> Result<TransactionBuilder<'a, P>, ContractError> {
	let signer = AccountSigner::called_by_entry(from)
		.map_err(|err| ContractError::RuntimeError(err.to_string()))?;
	builder
		.set_signers(vec![signer.into()])
		.map_err(|err| ContractError::RuntimeError(err.to_string()))
}

pub(crate) fn is_valid_transfer_amount(amount: &BigInt) -> bool {
	amount.sign() != Sign::Minus && amount.bits() <= 255
}

pub(super) fn validate_exact_transfer_amount(amount: &BigInt) -> Result<(), ContractError> {
	if !is_valid_transfer_amount(amount) {
		return Err(ContractError::InvalidArgError(
			"Transfer amount must fit a non-negative Neo VM integer".into(),
		));
	}
	Ok(())
}

pub(super) fn validate_transfer_amount(amount: i64) -> Result<(), ContractError> {
	if amount < 0 {
		return Err(ContractError::InvalidArgError(
			"The amount must be greater than or equal to 0.".into(),
		));
	}
	Ok(())
}

#[async_trait]
pub trait TokenTrait<'a, P: JsonRpcProvider>: SmartContractTrait<'a, P = P> {
	const TOTAL_SUPPLY: &'static str = "totalSupply";
	const SYMBOL: &'static str = "symbol";
	const DECIMALS: &'static str = "decimals";

	fn total_supply(&self) -> Option<u64>;

	fn set_total_supply(&mut self, total_supply: u64);

	fn decimals(&self) -> Option<u8>;

	fn set_decimals(&mut self, decimals: u8);

	fn symbol(&self) -> Option<String>;

	fn set_symbol(&mut self, symbol: String);

	async fn get_total_supply(&mut self) -> Result<u64, ContractError> {
		if let Some(supply) = &self.total_supply() {
			return Ok(*supply);
		}

		let supply = token_integer(self, Self::TOTAL_SUPPLY, vec![]).await?;
		self.set_total_supply(supply);
		Ok(supply)
	}

	/// Fetch the current total supply in base units at full VM precision.
	/// Unlike [Self::get_total_supply], this always queries the contract.
	async fn get_total_supply_exact(&self) -> Result<BigInt, ContractError> {
		token_integer(self, Self::TOTAL_SUPPLY, vec![]).await
	}

	async fn get_decimals(&mut self) -> Result<u8, ContractError> {
		if let Some(decimals) = &self.decimals() {
			return Ok(*decimals);
		}

		let decimals = token_integer(self, Self::DECIMALS, vec![]).await?;
		self.set_decimals(decimals);
		Ok(decimals)
	}

	// Other methods

	async fn get_symbol(&mut self) -> Result<String, ContractError> {
		if let Some(symbol) = self.symbol() {
			return Ok(symbol);
		}

		let result = self.call_function_value(Self::SYMBOL, vec![]).await?;
		let [item] = result.stack.as_slice() else {
			return Err(ContractError::InvalidResponse(format!(
				"Expected one symbol result, received {}",
				result.stack.len()
			)));
		};
		let symbol = decode_token_symbol(item)?.to_owned();

		self.set_symbol(symbol.clone());
		Ok(symbol)
	}

	fn to_fractions(&self, amount: u64, decimals: u32) -> Result<i64, ContractError> {
		if amount == 0 {
			return Ok(0);
		}
		let multiplier = 10_u64
			.checked_pow(decimals)
			.ok_or_else(|| ContractError::RuntimeError("Decimals exponent overflow".to_string()))?;

		let scaled = (amount as u128)
			.checked_mul(multiplier as u128)
			.filter(|value| *value <= i64::MAX as u128)
			.ok_or_else(|| {
				ContractError::RuntimeError(
					"Amount is too large to fit into i64 fractions".to_string(),
				)
			})?;

		i64::try_from(scaled).map_err(|_| {
			ContractError::RuntimeError("Amount is too large to fit into i64 fractions".to_string())
		})
	}

	/// Resolve the recipient through the client's NeoNS contract. Only a valid
	/// N3 address in the TXT record can be used as a transfer destination.
	async fn resolve_nns_text_record(&self, name: &NNSName) -> Result<H160, ContractError> {
		crate::neo_contract::NeoNameService::new(self.provider())?
			.resolve_address(name.name())
			.await
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		neo_clients::{MockProvider, RpcClient},
		neo_contract::{
			FungibleTokenContract, FungibleTokenTrait, GasToken, NeoToken, NftContract,
			NonFungibleTokenTrait,
		},
		neo_wallets::Wallet,
	};
	use serde_json::{Value, json};

	fn result(item: Value) -> Value {
		json!({"state":"HALT","script":"","gasconsumed":"0","stack":[item]})
	}

	fn integer(value: impl ToString) -> Value {
		result(json!({"type":"Integer","value":value.to_string()}))
	}

	fn wallet() -> Wallet {
		Wallet::from_accounts(vec![
			Account::from(H160::repeat_byte(1)),
			Account::from(H160::repeat_byte(2)),
		])
		.unwrap()
	}

	#[tokio::test]
	async fn token_amount_exact_queries_and_scripts_preserve_large_values() {
		use crate::neo_builder::{ScriptBuilder, ScriptBuilderExt};
		use crate::neo_types::ContractParameterExt;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut ft = FungibleTokenContract::new(&H160::repeat_byte(5), Some(&client));
		let from = H160::repeat_byte(3);
		let to = H160::repeat_byte(4);
		let amount = (BigInt::from(1) << 160usize) + 321u32;
		provider.push_result("invokefunction", integer(&amount));
		assert_eq!(ft.get_balance_of_exact(&from).await.unwrap(), amount);
		assert_eq!(ft.get_total_supply_exact().await.unwrap(), amount);
		assert_eq!(ft.get_total_balance_exact(&wallet()).await.unwrap(), &amount * 2);
		assert!(ft.get_balance_of(&from).await.is_err());
		assert!(ft.get_total_supply().await.is_err());
		assert_eq!(ft.total_supply(), None);
		assert_eq!(ft.to_fractions(0, 255).unwrap(), 0);

		for units in [BigInt::from(u64::MAX), amount] {
			let data = ContractParameter::string("memo".into());
			let script = ft
				.build_transfer_script_exact(&from, &to, units.clone(), Some(data.clone()))
				.await
				.unwrap();
			let expected = ScriptBuilder::new()
				.contract_call(
					&ft.script_hash(),
					"transfer",
					&[
						ContractParameter::h160(&from),
						ContractParameter::h160(&to),
						ContractParameter::integer(units),
						data,
					],
					None,
				)
				.unwrap()
				.to_bytes();
			assert_eq!(script, expected);
		}
	}

	#[tokio::test]
	async fn token_symbols_reject_lossy_decoding_and_only_cache_valid_text() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut ft = FungibleTokenContract::new(&H160::repeat_byte(5), Some(&client));
		for item in [
			json!({"type":"ByteString","value":"/w=="}),
			json!({"type":"ByteString","value":"QQpC"}),
			json!({"type":"Boolean","value":true}),
		] {
			provider.push_result("invokefunction", result(item));
			assert!(ft.get_symbol().await.is_err());
			assert_eq!(ft.symbol(), None);
		}
		provider.push_result("invokefunction", result(json!({"type":"ByteString","value":"QUJD"})));
		assert_eq!(ft.get_symbol().await.unwrap(), "ABC");
		assert_eq!(ft.get_symbol().await.unwrap(), "ABC");
		assert_eq!(provider.take_requests().len(), 4);
	}

	#[tokio::test]
	async fn token_amount_wallet_sum_reports_overflow() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let token = GasToken::new(Some(&client));
		provider.push_result("invokefunction", integer(i64::MAX));
		assert!(matches!(
			token.get_total_balance(&wallet()).await,
			Err(ContractError::InvalidResponse(_))
		));
	}

	#[tokio::test]
	async fn token_amount_supply_uses_the_entire_unsigned_range() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut token = FungibleTokenContract::new(&H160::repeat_byte(5), Some(&client));
		provider.push_result("invokefunction", integer(u64::MAX));
		assert_eq!(token.get_total_supply().await.unwrap(), u64::MAX);
		assert_eq!(token.total_supply(), Some(u64::MAX));
	}

	#[tokio::test]
	async fn token_amount_rejects_noninteger_and_negative_balances() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let ft = GasToken::new(Some(&client));
		let mut nft = NftContract::new(&H160::repeat_byte(6), Some(&client));
		nft.set_decimals(2);
		for reply in [integer(-1), result(json!({"type":"Boolean","value":true}))] {
			provider.push_result("invokefunction", reply);
			assert!(ft.get_balance_of(&H160::zero()).await.is_err());
			assert!(nft.balance_of(H160::zero()).await.is_err());
			assert!(nft.balance_of_divisible(H160::zero(), vec![1]).await.is_err());
		}
	}

	#[tokio::test]
	async fn token_amount_retargeting_invalidates_cached_metadata_only_on_change() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let a = H160::repeat_byte(1);
		let b = H160::repeat_byte(2);
		let mut ft = FungibleTokenContract::new(&a, Some(&client));
		provider.push_result("invokefunction", integer(2));
		assert_eq!(ft.get_decimals().await.unwrap(), 2);
		ft.set_total_supply(4242);
		ft.set_symbol("old".into());
		ft.set_script_hash(a);
		assert_eq!(ft.get_decimals().await.unwrap(), 2);
		provider.push_result("invokefunction", integer(8));
		ft.set_script_hash(b);
		assert_eq!(ft.get_decimals().await.unwrap(), 8);
		assert_eq!(ft.total_supply(), None);
		assert_eq!(ft.symbol(), None);
		assert_eq!(provider.take_requests().len(), 2);

		let mut nft = NftContract::new(&a, Some(&client));
		nft.set_decimals(1);
		nft.set_script_hash(b);
		assert_eq!(nft.decimals(), None);
		let mut neo = NeoToken::new(Some(&client));
		neo.set_script_hash(b);
		assert_eq!(neo.total_supply(), None);
		let mut gas = GasToken::new(Some(&client));
		gas.set_script_hash(b);
		assert_eq!(gas.symbol(), None);
	}

	#[tokio::test]
	async fn token_amount_negative_transfers_fail_before_network_calls() {
		use crate::neo_types::ScriptHashExtension;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let from = H160::repeat_byte(3);
		let to = H160::repeat_byte(5);
		let ft = GasToken::new(Some(&client));
		let mut nft = NftContract::new(&H160::repeat_byte(6), Some(&client));
		assert!(matches!(
			ft.build_transfer_script(&from, &to, -1, None).await,
			Err(ContractError::InvalidArgError(_))
		));
		assert!(matches!(
			nft.transfer_divisible_from_hashes(&from, &to, -1, vec![1], None).await,
			Err(ContractError::InvalidArgError(_))
		));
		assert!(matches!(
			nft.build_divisible_transfer_script(
				from.to_address(),
				to.to_address(),
				-1,
				vec![1],
				None
			)
			.await,
			Err(ContractError::InvalidArgError(_))
		));
		assert!(provider.take_requests().is_empty());
		assert!(ft.build_transfer_script(&from, &to, 0, None).await.is_ok());
		nft.set_decimals(2);
		assert!(nft.transfer_divisible_from_hashes(&from, &to, 0, vec![1], None).await.is_ok());
	}
}
