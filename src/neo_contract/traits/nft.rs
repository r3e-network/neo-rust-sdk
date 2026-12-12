use std::{collections::HashMap, sync::Arc};

use crate::{
	Address, Bytes, ContractParameter, ContractParameterExt, NNSName, ScriptHash,
	ScriptHashExtension, StackItem, StackValueExt,
	builder::TransactionBuilder,
	neo_clients::JsonRpcProvider,
	neo_contract::{ContractError, NeoIterator, NftContract, TokenTrait},
	neo_protocol::Account,
};
use async_trait::async_trait;
use num_bigint::BigInt;
use primitive_types::H160;

use super::token::{token_integer, validate_exact_transfer_amount, with_sender};

pub(crate) fn decode_nft_properties(
	stack: Vec<StackItem>,
) -> Result<HashMap<String, StackItem>, ContractError> {
	let Ok([item]): Result<[StackItem; 1], _> = stack.try_into() else {
		return Err(ContractError::InvalidResponse("Expected one NFT properties map".into()));
	};
	let StackItem::Map(entries) = item else {
		return Err(ContractError::UnexpectedReturnType("Map".into()));
	};
	let mut properties = HashMap::with_capacity(entries.len());
	for (key, value) in entries {
		let name = decode_vm_text(key, "NFT property name")?;
		if properties.insert(name, value).is_some() {
			return Err(ContractError::InvalidResponse("Duplicate NFT property name".into()));
		}
	}
	Ok(properties)
}

pub(crate) fn decode_vm_text(item: StackItem, field: &str) -> Result<String, ContractError> {
	match item {
		StackItem::ByteString(bytes) | StackItem::Buffer(bytes) => String::from_utf8(bytes)
			.map_err(|_| ContractError::InvalidResponse(format!("Invalid UTF-8 in {field}"))),
		_ => {
			Err(ContractError::UnexpectedReturnType(format!("Expected a byte string for {field}")))
		},
	}
}

fn token_id_bytes(item: StackItem) -> Result<Bytes, ContractError> {
	match item {
		StackItem::ByteString(bytes) | StackItem::Buffer(bytes) => Ok(bytes),
		_ => Err(ContractError::UnexpectedReturnType("ByteString".into())),
	}
}

fn parse_nft_address(address: &str, role: &str) -> Result<H160, ContractError> {
	H160::from_address(address).map_err(|e| {
		ContractError::InvalidArgError(format!("Invalid {role} address '{address}': {e}"))
	})
}

fn require_divisible(decimals: u8) -> Result<(), ContractError> {
	if decimals == 0 {
		return Err(ContractError::InvalidStateError(
			"This method is only intended for divisible NFTs.".to_string(),
		));
	}
	Ok(())
}

// Reject invalid VM integers before any RPC, and invalid shares before
// resolving a name. 10^77 exceeds the largest positive VM integer.
async fn validate_share<'a, P: JsonRpcProvider>(
	nft: &mut (impl TokenTrait<'a, P> + ?Sized),
	amount: &BigInt,
) -> Result<(), ContractError> {
	validate_exact_transfer_amount(amount)?;
	let decimals = nft.get_decimals().await?;
	require_divisible(decimals)?;
	if decimals < 77 && amount > &BigInt::from(10).pow(u32::from(decimals)) {
		return Err(ContractError::InvalidArgError(
			"A divisible NEP-11 transfer cannot exceed one whole token".into(),
		));
	}
	Ok(())
}

fn divisible_args(
	from: &ScriptHash,
	to: &ScriptHash,
	amount: BigInt,
	token_id: Bytes,
	data: Option<ContractParameter>,
) -> Vec<ContractParameter> {
	vec![
		ContractParameter::h160(from),
		ContractParameter::h160(to),
		ContractParameter::integer(amount),
		ContractParameter::byte_array(token_id),
		data.unwrap_or_else(ContractParameter::any),
	]
}

#[async_trait]
pub trait NonFungibleTokenTrait<'a, P: JsonRpcProvider>: TokenTrait<'a, P> + Send {
	const OWNER_OF: &'static str = "ownerOf";
	const TOKENS_OF: &'static str = "tokensOf";
	const BALANCE_OF: &'static str = "balanceOf";
	const TRANSFER: &'static str = "transfer";
	const TOKENS: &'static str = "tokens";
	const PROPERTIES: &'static str = "properties";
	const TOKEN_URI: &'static str = "tokenURI";

	// Token methods

	/// Read the balance as i64. Use [Self::balance_of_exact] for larger balances.
	async fn balance_of(&mut self, owner: H160) -> Result<i64, ContractError> {
		token_integer(
			self,
			<NftContract<P> as NonFungibleTokenTrait<P>>::BALANCE_OF,
			vec![ContractParameter::h160(&owner)],
		)
		.await
	}

	/// Read the account's aggregate balance at full Neo VM precision.
	async fn balance_of_exact(&self, owner: H160) -> Result<BigInt, ContractError> {
		token_integer(self, Self::BALANCE_OF, vec![ContractParameter::h160(&owner)]).await
	}

	// NFT methods

	async fn tokens_of(&mut self, owner: H160) -> Result<NeoIterator<Bytes, P>, ContractError> {
		self.call_function_returning_iterator(
			<NftContract<P> as NonFungibleTokenTrait<P>>::TOKENS_OF,
			vec![ContractParameter::h160(&owner)],
			Arc::new(token_id_bytes),
		)
		.await
	}

	// Non-divisible NFT methods

	async fn transfer(
		&mut self,
		from: &Account,
		to: ScriptHash,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		with_sender(self.transfer_inner(to, token_id, data).await?, from)
	}

	async fn transfer_inner(
		&mut self,
		to: ScriptHash,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<Self::P>, ContractError> {
		self.throw_if_divisible_nft().await?;
		self.invoke_function(
			<NftContract<P> as NonFungibleTokenTrait<P>>::TRANSFER,
			vec![
				ContractParameter::h160(&to),
				ContractParameter::byte_array(token_id),
				data.unwrap_or_else(ContractParameter::any),
			],
		)
		.await
	}

	/// Transfer to an N3 address or a NeoNS name after verifying ownership.
	async fn transfer_from_name(
		&mut self,
		from: &Account,
		to: &str,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		enum Recipient {
			Hash(ScriptHash),
			Name(NNSName),
		}
		let recipient = if to.contains('.') {
			Recipient::Name(
				NNSName::new(to).map_err(|e| ContractError::InvalidNeoName(e.to_string()))?,
			)
		} else {
			Recipient::Hash(
				ScriptHash::from_address(to)
					.map_err(|_| ContractError::InvalidAccount("Invalid address".into()))?,
			)
		};
		self.throw_if_sender_is_not_owner(&from.get_script_hash(), &token_id).await?;
		let to = match recipient {
			Recipient::Hash(hash) => hash,
			Recipient::Name(name) => self.resolve_nns_text_record(&name).await?,
		};
		self.transfer(from, to, token_id, data).await
	}

	async fn transfer_to_name(
		&mut self,
		to: &str,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		self.throw_if_divisible_nft().await?;

		let name = NNSName::new(to).map_err(|e| ContractError::InvalidNeoName(e.to_string()))?;
		self.transfer_inner(self.resolve_nns_text_record(&name).await?, token_id, data)
			.await
	}

	async fn build_non_divisible_transfer_script(
		&mut self,
		to: Address,
		token_id: Bytes,
		data: ContractParameter,
	) -> Result<Bytes, ContractError> {
		self.throw_if_divisible_nft().await?;

		let to_hash = parse_nft_address(&to, "recipient")?;

		self.build_invoke_function_script(
			<NftContract<P> as NonFungibleTokenTrait<P>>::TRANSFER,
			vec![ContractParameter::h160(&to_hash), ContractParameter::byte_array(token_id), data],
		)
		.await
	}

	async fn owner_of(&mut self, token_id: Bytes) -> Result<H160, ContractError> {
		self.throw_if_divisible_nft().await?;

		self.call_function_returning_script_hash(
			<NftContract<P> as NonFungibleTokenTrait<P>>::OWNER_OF,
			vec![ContractParameter::byte_array(token_id)],
		)
		.await
	}

	async fn throw_if_divisible_nft(&mut self) -> Result<(), ContractError> {
		if self.get_decimals().await? != 0 {
			return Err(ContractError::InvalidStateError(
				"This method is only intended for non-divisible NFTs.".to_string(),
			));
		}

		Ok(())
	}

	async fn throw_if_sender_is_not_owner(
		&mut self,
		from: &ScriptHash,
		token_id: &Bytes,
	) -> Result<(), ContractError> {
		let token_owner = self.owner_of(token_id.clone()).await?;
		if token_owner != *from {
			return Err(ContractError::InvalidArgError(
				"The provided from account is not the owner of this token.".to_string(),
			));
		}

		Ok(())
	}

	// Divisible NFT methods

	/// For amounts above `i32::MAX` use [Self::transfer_divisible_exact].
	async fn transfer_divisible(
		&mut self,
		from: &Account,
		to: &ScriptHash,
		amount: i32,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		self.transfer_divisible_exact(from, to, amount.into(), token_id, data).await
	}

	/// Build a divisible NEP-11 transfer in base units with a CalledByEntry signer.
	async fn transfer_divisible_exact(
		&mut self,
		from: &Account,
		to: &ScriptHash,
		amount: BigInt,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		let builder = self
			.transfer_divisible_from_hashes_exact(
				&from.get_script_hash(),
				to,
				amount,
				token_id,
				data,
			)
			.await?;
		with_sender(builder, from)
	}

	/// For amounts above `i32::MAX` use [Self::transfer_divisible_from_hashes_exact].
	async fn transfer_divisible_from_hashes(
		&mut self,
		from: &ScriptHash,
		to: &ScriptHash,
		amount: i32,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		self.transfer_divisible_from_hashes_exact(from, to, amount.into(), token_id, data)
			.await
	}

	/// Build a divisible NEP-11 transfer in base units without adding a signer.
	async fn transfer_divisible_from_hashes_exact(
		&mut self,
		from: &ScriptHash,
		to: &ScriptHash,
		amount: BigInt,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		let params = self.divisible_transfer_parameters(from, to, amount, token_id, data).await?;
		self.invoke_function(Self::TRANSFER, params).await
	}

	/// Build the five NEP-11 parameters for a simulation or a transfer.
	/// Amounts are base units, from zero through one whole token, and must
	/// fit a signed Neo VM integer. The contract precision is cached.
	async fn divisible_transfer_parameters(
		&mut self,
		from: &ScriptHash,
		to: &ScriptHash,
		amount: BigInt,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<Vec<ContractParameter>, ContractError> {
		validate_share(self, &amount).await?;
		Ok(divisible_args(from, to, amount, token_id, data))
	}

	/// For amounts above `i32::MAX` use [Self::transfer_divisible_from_name_exact].
	async fn transfer_divisible_from_name(
		&mut self,
		from: &Account,
		to: &str,
		amount: i32,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		self.transfer_divisible_from_name_exact(from, to, amount.into(), token_id, data)
			.await
	}

	/// Resolve a NeoNS recipient and build an account transfer in exact base units.
	async fn transfer_divisible_from_name_exact(
		&mut self,
		from: &Account,
		to: &str,
		amount: BigInt,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		let builder = self
			.transfer_divisible_to_name_exact(&from.get_script_hash(), to, amount, token_id, data)
			.await?;
		with_sender(builder, from)
	}

	/// For amounts above `i32::MAX` use [Self::transfer_divisible_to_name_exact].
	async fn transfer_divisible_to_name(
		&mut self,
		from: &ScriptHash,
		to: &str,
		amount: i32,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		self.transfer_divisible_to_name_exact(from, to, amount.into(), token_id, data)
			.await
	}

	/// Resolve a NeoNS recipient and build an unsigned transfer in exact base units.
	async fn transfer_divisible_to_name_exact(
		&mut self,
		from: &ScriptHash,
		to: &str,
		amount: BigInt,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		let name = NNSName::new(to).map_err(|e| ContractError::InvalidNeoName(e.to_string()))?;
		validate_share(self, &amount).await?;
		let recipient = self.resolve_nns_text_record(&name).await?;
		let params = divisible_args(from, &recipient, amount, token_id, data);
		self.invoke_function(Self::TRANSFER, params).await
	}

	/// For amounts above `i32::MAX` use [Self::build_divisible_transfer_script_exact].
	async fn build_divisible_transfer_script(
		&self,
		from: Address,
		to: Address,
		amount: i32,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<Bytes, ContractError> {
		self.build_divisible_transfer_script_exact(from, to, amount.into(), token_id, data)
			.await
	}

	/// Build a script offline from addresses and a full-precision amount.
	/// Checks VM bounds only. Use [Self::transfer_divisible_from_hashes_exact]
	/// to also check the collection's divisibility and unit scale.
	async fn build_divisible_transfer_script_exact(
		&self,
		from: Address,
		to: Address,
		amount: BigInt,
		token_id: Bytes,
		data: Option<ContractParameter>,
	) -> Result<Bytes, ContractError> {
		validate_exact_transfer_amount(&amount)?;
		let from_hash = parse_nft_address(&from, "sender")?;
		let to_hash = parse_nft_address(&to, "recipient")?;
		let params = divisible_args(&from_hash, &to_hash, amount, token_id, data);
		self.build_invoke_function_script(Self::TRANSFER, params).await
	}

	async fn owners_of(
		&mut self,
		token_id: Bytes,
	) -> Result<NeoIterator<Address, P>, ContractError> {
		self.throw_if_non_divisible_nft().await?;

		self.call_function_returning_iterator(
			<NftContract<P> as NonFungibleTokenTrait<P>>::OWNER_OF,
			vec![ContractParameter::byte_array(token_id)],
			Arc::new(|item: StackItem| {
				item.as_address()
					.ok_or_else(|| ContractError::UnexpectedReturnType("Address".to_string()))
			}),
		)
		.await
	}

	async fn throw_if_non_divisible_nft(&mut self) -> Result<(), ContractError> {
		require_divisible(self.get_decimals().await?)
	}

	/// Read a share as i64. Use [Self::balance_of_divisible_exact] for larger balances.
	async fn balance_of_divisible(
		&mut self,
		owner: H160,
		token_id: Bytes,
	) -> Result<i64, ContractError> {
		self.throw_if_non_divisible_nft().await?;

		token_integer(
			self,
			<NftContract<P> as NonFungibleTokenTrait<P>>::BALANCE_OF,
			vec![ContractParameter::h160(&owner), ContractParameter::byte_array(token_id)],
		)
		.await
	}

	/// Read one owner's share of a divisible NFT in exact base units.
	async fn balance_of_divisible_exact(
		&mut self,
		owner: H160,
		token_id: Bytes,
	) -> Result<BigInt, ContractError> {
		self.throw_if_non_divisible_nft().await?;
		token_integer(
			self,
			Self::BALANCE_OF,
			vec![ContractParameter::h160(&owner), ContractParameter::byte_array(token_id)],
		)
		.await
	}

	// Optional methods

	async fn tokens(&mut self) -> Result<NeoIterator<Bytes, P>, ContractError> {
		self.call_function_returning_iterator(
			<NftContract<P> as NonFungibleTokenTrait<P>>::TOKENS,
			vec![],
			Arc::new(token_id_bytes),
		)
		.await
	}

	async fn token_uri(&mut self, token_id: Bytes) -> Result<String, ContractError> {
		self.throw_if_divisible_nft().await?;

		self.call_function_returning_string(
			<NftContract<P> as NonFungibleTokenTrait<P>>::TOKEN_URI,
			vec![ContractParameter::byte_array(token_id)],
		)
		.await
	}

	/// Read properties with unique UTF-8 names, preserving the original VM values.
	async fn properties(
		&mut self,
		token_id: Bytes,
	) -> Result<HashMap<String, StackItem>, ContractError> {
		self.custom_properties(token_id).await
	}

	async fn custom_properties(
		&mut self,
		token_id: Bytes,
	) -> Result<HashMap<String, StackItem>, ContractError> {
		let invocation_result = self
			.call_function_value(
				<NftContract<P> as NonFungibleTokenTrait<P>>::PROPERTIES,
				vec![ContractParameter::byte_array(token_id)],
			)
			.await?;

		decode_nft_properties(invocation_result.result.stack)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{MockProvider, RpcClient};
	use serde_json::json;

	#[tokio::test]
	async fn token_iterators_only_accept_binary_token_ids() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut nft = NftContract::new(&H160::repeat_byte(0x42), Some(&client));
		provider.push_result("invokefunction", json!({"state":"HALT","stack":[
			{"type":"InteropInterface","iterator":[StackItem::Buffer(vec![1]), StackItem::ByteString(vec![2])]}
		]}));
		assert_eq!(nft.tokens().await.unwrap().collect_all(1).await.unwrap(), [vec![1], vec![2]]);
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[
				{"type":"InteropInterface","iterator":[{"type":"Integer","value":"18446744073709551616"}]}
			]}),
		);
		let result = nft.tokens_of(H160::zero()).await.unwrap().collect_all(1).await;
		assert!(matches!(result, Err(ContractError::UnexpectedReturnType(_))), "{result:?}");
	}

	#[tokio::test]
	async fn nft_properties_reject_duplicate_or_non_text_names() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut nft = NftContract::new(&H160::repeat_byte(0x42), Some(&client));
		let name = StackItem::ByteString(b"name".to_vec());
		for bad in [
			StackItem::Buffer(b"name".to_vec()),
			name.clone(),
			StackItem::ByteString(vec![0xff]),
			StackItem::Integer(1),
		] {
			let entries = vec![(name.clone(), StackItem::Integer(1)), (bad, StackItem::Integer(2))];
			provider.push_result(
				"invokefunction",
				json!({"state":"HALT","stack":[StackItem::Map(entries)]}),
			);
			assert!(nft.properties(vec![1]).await.is_err());
		}
	}

	#[tokio::test]
	async fn nft_exact_balances_preserve_vm_integers_and_request_shapes() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut nft = NftContract::new(&H160::repeat_byte(5), Some(&client));
		let owner = H160::repeat_byte(7);
		let max = (BigInt::from(1) << 255usize) - 1u32;
		nft.set_decimals(77);
		let response =
			|value: String| json!({"state":"HALT","stack":[{"type":"Integer","value":value}]});
		provider.push_result("invokefunction", response(max.to_string()));
		assert_eq!(nft.balance_of_exact(owner).await.unwrap(), max);
		assert_eq!(nft.balance_of_divisible_exact(owner, vec![0, 255]).await.unwrap(), max);
		let calls = provider.take_requests();
		assert_eq!(calls.len(), 2);
		for (_, args) in &calls {
			assert_eq!(args[1], "balanceOf");
			assert_eq!(args[2][0], json!(ContractParameter::h160(&owner)));
		}
		assert_eq!(calls[0].1[2].as_array().unwrap().len(), 1);
		assert_eq!(calls[1].1[2][1], json!({"type":"ByteArray","value":"AP8="}));
		assert!(nft.balance_of(owner).await.is_err());
		assert!(nft.balance_of_divisible(owner, vec![0, 255]).await.is_err());
		for invalid in ["-1".to_owned(), (max + 1u32).to_string()] {
			provider.push_result("invokefunction", response(invalid));
			assert!(nft.balance_of_exact(owner).await.is_err());
			assert!(nft.balance_of_divisible_exact(owner, vec![0, 255]).await.is_err());
		}
	}

	#[tokio::test]
	async fn divisible_scripts_match_neo_go_for_zero_large_and_maximum_amounts() {
		// Generated independently with NeoGo v0.123.0 smartcontract.CreateCallScript.
		let contract =
			H160::from_slice(&hex::decode("939291908f8e8d8c8b8a89888786858483828180").unwrap());
		let from =
			H160::from_slice(&hex::decode("131211100f0e0d0c0b0a09080706050403020100").unwrap());
		let to =
			H160::from_slice(&hex::decode("535251504f4e4d4c4b4a49484746454443424140").unwrap());
		let mut nft = NftContract::<MockProvider>::new(&contract, None);
		nft.set_decimals(77);
		let account = Account::from(from);
		let max = (BigInt::from(1) << 255usize) - 1u32;
		for (units, operand) in [
			(max, "05ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f"),
			(BigInt::from(4_294_967_299u64), "030300000001000000"),
			(BigInt::from(0), "10"),
		] {
			let expected = hex::decode(format!(
				concat!(
					"0c046d656d6f0c0200ff{}",
					"0c14404142434445464748494a4b4c4d4e4f50515253",
					"0c14000102030405060708090a0b0c0d0e0f10111213",
					"15c01f0c087472616e736665720c14808182838485868788898a8b8c8d8e8f9091929341627d5b52"
				),
				operand
			))
			.unwrap();
			let data = Some(ContractParameter::string("memo".into()));
			let raw = nft
				.build_divisible_transfer_script_exact(
					from.to_address(),
					to.to_address(),
					units.clone(),
					vec![0, 255],
					data.clone(),
				)
				.await
				.unwrap();
			assert_eq!(raw, expected);
			let tx = nft
				.transfer_divisible_exact(&account, &to, units, vec![0, 255], data)
				.await
				.unwrap();
			assert_eq!(tx.script().as_ref(), Some(&expected));
			assert_eq!(tx.signers().len(), 1);
			assert_eq!(tx.signers()[0].get_signer_hash(), &from);
		}
	}

	#[tokio::test]
	async fn divisible_limits_apply_before_resolution_and_builder_creation() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut nft = NftContract::new(&H160::repeat_byte(5), Some(&client));
		let from = H160::repeat_byte(6);
		let to = H160::repeat_byte(7);
		let account = Account::from(from);
		for invalid in [BigInt::from(-1), BigInt::from(1) << 255usize] {
			assert!(matches!(
				nft.transfer_divisible_from_name_exact(
					&account,
					"neo.com",
					invalid.clone(),
					vec![2],
					None
				)
				.await,
				Err(ContractError::InvalidArgError(_))
			));
			assert!(matches!(
				nft.build_divisible_transfer_script_exact(
					from.to_address(),
					to.to_address(),
					invalid.clone(),
					vec![2],
					None
				)
				.await,
				Err(ContractError::InvalidArgError(_))
			));
			assert!(matches!(
				nft.transfer_divisible_from_hashes_exact(&from, &to, invalid, vec![2], None)
					.await,
				Err(ContractError::InvalidArgError(_))
			));
		}
		assert!(provider.take_requests().is_empty());
		nft.set_decimals(0);
		assert!(matches!(
			nft.transfer_divisible_exact(&account, &to, 1.into(), vec![2], None).await,
			Err(ContractError::InvalidStateError(_))
		));
		nft.set_decimals(2);
		assert!(
			nft.transfer_divisible_from_hashes(&from, &to, 101, vec![2], None)
				.await
				.is_err()
		);
		assert!(matches!(
			nft.transfer_divisible_to_name(&from, "neo.com", 101, vec![2], None).await,
			Err(ContractError::InvalidArgError(_))
		));
		assert!(provider.take_requests().is_empty());
		let old = nft
			.transfer_divisible_from_hashes(&from, &to, 100, vec![2], None)
			.await
			.unwrap()
			.script()
			.clone();
		let new = nft
			.transfer_divisible_from_hashes_exact(&from, &to, 100.into(), vec![2], None)
			.await
			.unwrap();
		assert_eq!(new.script(), &old);
		assert!(new.signers().is_empty());
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn nft_transfer_scripts_encode_h160_addresses() {
		let provider = MockProvider::new();
		// throw_if_divisible_nft + throw_if_non_divisible_nft call decimals()
		provider.push_result(
			"invokefunction",
			json!({ "script": "", "state": "HALT", "gasconsumed": "100", "stack": [{ "type": "Integer", "value": "0" }] }),
		);
		let client = RpcClient::new(provider);
		let mut nft = NftContract::new(&H160::repeat_byte(0x42), Some(&client));

		let recipient_hash = H160::repeat_byte(0x11);
		let recipient_addr = recipient_hash.to_address();
		let sender_hash = H160::repeat_byte(0x22);
		let sender_addr = sender_hash.to_address();

		let non_divisible = nft
			.build_non_divisible_transfer_script(
				recipient_addr.clone(),
				vec![1, 2],
				ContractParameter::any(),
			)
			.await
			.unwrap();
		assert!(non_divisible.windows(20).any(|w| w == recipient_hash.to_le_vec().as_slice()));

		let divisible = nft
			.build_divisible_transfer_script(sender_addr, recipient_addr, 5, vec![1, 2], None)
			.await
			.unwrap();
		assert!(divisible.windows(20).any(|w| w == sender_hash.to_le_vec().as_slice()));
		assert!(divisible.windows(20).any(|w| w == recipient_hash.to_le_vec().as_slice()));
	}
}
