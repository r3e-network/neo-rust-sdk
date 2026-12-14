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
#[path = "nft_tests.rs"]
mod tests;
