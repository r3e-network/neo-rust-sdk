use async_trait::async_trait;
use num_bigint::BigInt;
use primitive_types::H160;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::{
	neo_builder::TransactionBuilder,
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::{
		ContractError, NeoIterator, decode_token_integer, token_integer,
		traits::{FungibleTokenTrait, SmartContractTrait},
	},
	neo_crypto::Secp256r1PublicKey,
	neo_protocol::Account,
	neo_types::{
		ContractParameter, ContractParameterExt, ScriptHash, StackItem, StackValueExt,
		serde_with_utils::{deserialize_script_hash, serialize_script_hash},
	},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeoToken<'a, P: JsonRpcProvider> {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	script_hash: ScriptHash,
	#[serde(skip_serializing_if = "Option::is_none")]
	total_supply: Option<u64>,
	#[serde(skip_serializing_if = "Option::is_none")]
	decimals: Option<u8>,
	symbol: Option<String>,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
}

impl<'a, P: JsonRpcProvider + 'static> NeoToken<'a, P> {
	pub const NAME: &'static str = "NeoToken";
	pub const DECIMALS: u8 = 0;
	pub const SYMBOL: &'static str = "NEO";
	pub const TOTAL_SUPPLY: u64 = 100_000_000;

	/// N3 permits issuing up to 10 GAS per block, expressed in base units.
	pub const MAX_GAS_PER_BLOCK: i64 = 1_000_000_000;

	pub fn new(provider: Option<&'a RpcClient<P>>) -> Self {
		Self {
			script_hash: Self::calc_native_contract_hash_unchecked(Self::NAME),
			total_supply: Some(Self::TOTAL_SUPPLY),
			decimals: Some(Self::DECIMALS),
			symbol: Some(Self::SYMBOL.to_string()),
			provider,
		}
	}

	// Unclaimed Gas

	pub async fn unclaimed_gas(
		&self,
		account: &Account,
		block_height: u32,
	) -> Result<i64, ContractError> {
		self.unclaimed_gas_contract(&account.get_script_hash(), block_height).await
	}

	pub async fn unclaimed_gas_contract(
		&self,
		script_hash: &H160,
		block_height: u32,
	) -> Result<i64, ContractError> {
		token_integer(
			self,
			"unclaimedGas",
			vec![
				ContractParameter::h160(script_hash),
				ContractParameter::integer(block_height.into()),
			],
		)
		.await
	}

	// Candidate Registration

	pub async fn register_candidate(
		&self,
		candidate_key: &Secp256r1PublicKey,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.invoke_function(
			"registerCandidate",
			vec![ContractParameter::public_key(candidate_key)],
		)
		.await
	}

	pub async fn unregister_candidate(
		&self,
		candidate_key: &Secp256r1PublicKey,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.invoke_function(
			"unregisterCandidate",
			vec![ContractParameter::public_key(candidate_key)],
		)
		.await
	}

	// Committee and Candidates Information

	pub async fn get_committee(&self) -> Result<Vec<Secp256r1PublicKey>, ContractError> {
		self.call_function_returning_list_of_public_keys("getCommittee").await
	}

	/// Return the next block validators in the order reported by NeoToken.
	pub async fn get_next_block_validators(
		&self,
	) -> Result<Vec<Secp256r1PublicKey>, ContractError> {
		self.call_function_returning_list_of_public_keys("getNextBlockValidators").await
	}

	/// Return the native `getCandidates` snapshot. Nodes may cap this
	/// list at 256 entries. For enumeration use [Self::get_all_candidates].
	pub async fn get_candidates(&self) -> Result<Vec<Candidate>, ContractError> {
		let StackItem::Array(items) =
			self.call_function_returning_item("getCandidates", vec![]).await?
		else {
			return Err(ContractError::UnexpectedReturnType(
				"getCandidates must return an array".into(),
			));
		};
		items.into_iter().map(Candidate::from_stack_item).collect()
	}

	/// Open the native `getAllCandidates` iterator over eligible candidates.
	/// Use [NeoIterator::collect_all] or [NeoIterator::collect_up_to] to close it.
	pub async fn get_all_candidates(&self) -> Result<NeoIterator<'_, Candidate, P>, ContractError> {
		self.call_function_returning_iterator(
			"getAllCandidates",
			vec![],
			Arc::new(Candidate::from_stack_item),
		)
		.await
	}

	/// Collect a bounded candidate list in node order. A bare interop object
	/// without a session or inline values is checked by a bounded VM script.
	pub async fn get_all_candidates_up_to(
		&self,
		limit: usize,
		batch_size: usize,
	) -> Result<Vec<Candidate>, ContractError> {
		super::iterator::collect_read_only_prefix(
			limit,
			batch_size,
			self.get_all_candidates(),
			async |n| self.get_all_candidates_expanded(n).await,
		)
		.await
	}

	/// Read at most `limit` candidates with one script and no iterator session.
	pub async fn get_all_candidates_expanded(
		&self,
		limit: usize,
	) -> Result<Vec<Candidate>, ContractError> {
		self.call_function_and_unwrap_iterator(
			"getAllCandidates",
			vec![],
			limit,
			Candidate::from_stack_item,
		)
		.await
	}

	/// Check registration directly, including candidates with zero votes.
	/// Eligibility for enumeration also depends on the network's block list.
	pub async fn is_candidate(
		&self,
		public_key: &Secp256r1PublicKey,
	) -> Result<bool, ContractError> {
		Ok(self.get_candidate_vote(public_key).await? >= 0)
	}

	// Voting

	fn vote_parameters(
		voter: &H160,
		candidate: Option<&Secp256r1PublicKey>,
	) -> Vec<ContractParameter> {
		let target = candidate.map_or_else(ContractParameter::any, ContractParameter::public_key);
		vec![ContractParameter::h160(voter), target]
	}

	pub async fn vote(
		&self,
		voter: &H160,
		candidate: Option<&Secp256r1PublicKey>,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.invoke_function("vote", Self::vote_parameters(voter, candidate)).await
	}

	pub async fn cancel_vote(
		&self,
		voter: &H160,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.vote(voter, None).await
	}

	pub async fn build_vote_script(
		&self,
		voter: &H160,
		candidate: Option<&Secp256r1PublicKey>,
	) -> Result<Vec<u8>, ContractError> {
		self.build_invoke_function_script("vote", Self::vote_parameters(voter, candidate))
			.await
	}

	// Network Settings

	/// Read the issuance per block in GAS base units. Zero pauses issuance.
	pub async fn get_gas_per_block(&self) -> Result<i64, ContractError> {
		let amount = token_integer(self, "getGasPerBlock", vec![]).await?;
		if amount > Self::MAX_GAS_PER_BLOCK {
			return Err(ContractError::InvalidResponse("getGasPerBlock exceeds 10 GAS".into()));
		}
		Ok(amount)
	}

	/// Prepare a committee change to the issuance per block, in GAS base units.
	pub async fn set_gas_per_block(
		&self,
		gas_per_block: i64,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		if !(0..=Self::MAX_GAS_PER_BLOCK).contains(&gas_per_block) {
			return Err(ContractError::InvalidArgError(format!(
				"GAS per block must be between 0 and {} base units",
				Self::MAX_GAS_PER_BLOCK
			)));
		}
		self.invoke_function(
			"setGasPerBlock",
			vec![ContractParameter::integer(gas_per_block.into())],
		)
		.await
	}

	/// Read the positive candidate registration fee in GAS base units.
	pub async fn get_register_price(&self) -> Result<i64, ContractError> {
		let price = token_integer(self, "getRegisterPrice", vec![]).await?;
		if price == 0 {
			return Err(ContractError::InvalidResponse(
				"Candidate registration fee must be positive".into(),
			));
		}
		Ok(price)
	}

	/// Prepare a committee change to the registration fee, in GAS base units.
	pub async fn set_register_price(
		&self,
		register_price: i64,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		if register_price <= 0 {
			return Err(ContractError::InvalidArgError(
				"Candidate registration fee must be positive".into(),
			));
		}
		self.invoke_function(
			"setRegisterPrice",
			vec![ContractParameter::integer(register_price.into())],
		)
		.await
	}

	/// Gets the committee multi-sig address.
	///
	/// This method returns the script hash of the committee's multi-signature account.
	/// Available after HF_Cockatrice.
	///
	/// # Returns
	///
	/// The script hash of the committee's multi-signature address.
	pub async fn get_committee_address(&self) -> Result<H160, ContractError> {
		self.call_function_returning_script_hash("getCommitteeAddress", vec![]).await
	}

	/// Gets the votes for a specific candidate.
	///
	/// # Arguments
	///
	/// * `pubkey` - The public key of the candidate.
	///
	/// # Returns
	///
	/// The number of votes for the candidate, or -1 if not found.
	pub async fn get_candidate_vote(
		&self,
		pubkey: &Secp256r1PublicKey,
	) -> Result<i64, ContractError> {
		let votes = self
			.call_function_returning_int(
				"getCandidateVote",
				vec![ContractParameter::public_key(pubkey)],
			)
			.await?;
		if votes < -1 {
			return Err(ContractError::InvalidResponse(
				"getCandidateVote returned a value below -1".into(),
			));
		}
		Ok(votes)
	}

	/// Read an account's native NEO state without narrowing the accumulated
	/// GAS per vote. `None` indicates that the node returned VM null.
	pub async fn get_account_state_exact(
		&self,
		account: &H160,
	) -> Result<Option<NeoAccountState>, ContractError> {
		let item = self
			.call_function_returning_item("getAccountState", vec![ContractParameter::h160(account)])
			.await?;
		if matches!(item, StackItem::Null) {
			return Ok(None);
		}
		NeoAccountState::from_stack_item(&item).map(Some)
	}

	/// Read a legacy account snapshot. Missing accounts have a zero balance.
	/// For a reward accumulator beyond `i64` use [Self::get_account_state_exact].
	pub async fn get_account_state(&self, account: &H160) -> Result<AccountState, ContractError> {
		match self.get_account_state_exact(account).await? {
			None => Ok(AccountState::with_no_balance()),
			Some(state) => state.try_into(),
		}
	}

	pub async fn call_function_returning_list_of_public_keys(
		&self,
		function: &str,
	) -> Result<Vec<Secp256r1PublicKey>, ContractError> {
		let StackItem::Array(array) = self.call_function_returning_item(function, vec![]).await?
		else {
			return Err(ContractError::UnexpectedReturnType(format!(
				"{function} must return an array"
			)));
		};
		array
			.iter()
			.enumerate()
			.map(|(i, item)| {
				item.as_public_key().ok_or_else(|| {
					ContractError::InvalidResponse(format!("Invalid public key at {function}[{i}]"))
				})
			})
			.collect()
	}
}

crate::neo_contract::traits::impl_token_trait!(NeoToken);
crate::neo_contract::traits::impl_smart_contract_trait!(NeoToken, cached_token);

#[async_trait]
impl<'a, P: JsonRpcProvider> FungibleTokenTrait<'a, P> for NeoToken<'a, P> {}

/// Registered NEO candidate with its current vote total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Candidate {
	/// Candidate's secp256r1 public key.
	#[serde(serialize_with = "crate::serialize_public_key")]
	pub public_key: Secp256r1PublicKey,
	/// Nonnegative number of votes.
	pub votes: i64,
}

impl Candidate {
	fn from_stack_item(item: StackItem) -> Result<Self, ContractError> {
		let Some([key, votes]) = item.as_array_ref() else {
			return Err(ContractError::InvalidResponse(
				"Expected a candidate public key and vote count".into(),
			));
		};
		let public_key = key
			.as_public_key()
			.ok_or_else(|| ContractError::InvalidResponse("Invalid candidate public key".into()))?;
		Ok(Self { public_key, votes: decode_token_integer(votes, "candidate votes")? })
	}
}

/// Native NEO balance and voting state with the full VM reward accumulator.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NeoAccountState {
	/// Whole NEO held by the account.
	pub balance: i64,
	/// Height at which the balance last changed.
	pub balance_height: u32,
	/// Voting target, absent for an account with no vote.
	#[serde(serialize_with = "crate::serialize_public_key_option")]
	pub public_key: Option<Secp256r1PublicKey>,
	/// Raw accumulated GAS per vote, absent for legacy three-field responses.
	/// This is not the account's claimable GAS.
	#[serde_as(as = "Option<serde_with::DisplayFromStr>")]
	pub last_gas_per_vote: Option<BigInt>,
}

impl NeoAccountState {
	fn from_stack_item(item: &StackItem) -> Result<Self, ContractError> {
		let Some([balance, height, vote, rest @ ..]) = item.as_array_ref() else {
			return Err(ContractError::InvalidResponse(
				"Expected a NEO account state with at least three fields".into(),
			));
		};
		let public_key = match vote {
			StackItem::Null => None,
			_ => Some(vote.as_public_key().ok_or_else(|| {
				ContractError::InvalidResponse("Invalid account voting key".into())
			})?),
		};
		Ok(Self {
			balance: decode_token_integer(balance, "NEO balance")?,
			balance_height: decode_token_integer(height, "NEO balance height")?,
			public_key,
			last_gas_per_vote: rest
				.first()
				.map(|value| decode_token_integer(value, "last GAS per vote"))
				.transpose()?,
		})
	}
}

impl TryFrom<NeoAccountState> for AccountState {
	type Error = ContractError;
	fn try_from(state: NeoAccountState) -> Result<Self, Self::Error> {
		let last_gas_per_vote =
			state.last_gas_per_vote.map(i64::try_from).transpose().map_err(|_| {
				ContractError::InvalidResponse(
					"Last GAS per vote exceeds i64. Use get_account_state_exact".into(),
				)
			})?;
		Ok(Self {
			balance: state.balance,
			balance_height: Some(state.balance_height.into()),
			public_key: state.public_key,
			last_gas_per_vote,
		})
	}
}

/// Represents the account state for NEO token holders.
///
/// The account state tracks the NEO balance, the block height when the balance was last updated,
/// the voting target (if any), and the last gas per vote value for reward calculations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountState {
	/// The NEO balance of the account.
	pub balance: i64,
	/// The block height when the balance was last changed.
	pub balance_height: Option<i64>,
	/// The public key of the candidate the account is voting for (if any).
	pub public_key: Option<Secp256r1PublicKey>,
	/// The last calculated gas per vote value (used for reward calculations).
	pub last_gas_per_vote: Option<i64>,
}

impl AccountState {
	pub fn with_no_balance() -> Self {
		Self { balance: 0, balance_height: None, public_key: None, last_gas_per_vote: None }
	}
}

#[cfg(test)]
#[path = "neo_token_tests.rs"]
mod tests;
