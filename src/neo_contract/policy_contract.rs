//! Policy native contract for Neo N3.
//!
//! The Policy contract manages system policies including fees, blocked accounts,
//! and various network parameters.
//!
//! Updated for Neo 3.9 with support for:
//! - Milliseconds per block (HF_Echidna)
//! - Max valid until block increment (HF_Echidna)
//! - Max traceable blocks (HF_Echidna)
//! - Attribute fees (HF_Echidna)
//! - Execution fee factor with decimals (HF_Faun)
//! - Whitelist fee contracts (HF_Faun)
//! - Fund recovery from blocked accounts (HF_Faun)
//!
//! Updated for Neo 3.11.2 (HF_Huyao groundwork) with support for:
//! - On-chain hardfork activation query (`getHardforkActivationHeight`)
//! - Committee hardfork activation via `activateHardfork` (HF_Huyao and later)
//! - Temporary storage TTL policy (`getTemporaryStorageMaxTTL`)

mod snapshot;
pub use snapshot::PolicySnapshot;

use async_trait::async_trait;
use primitive_types::H160;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::{
	ScriptHashExtension,
	neo_builder::TransactionBuilder,
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::{ContractError, NeoIterator, checked_vm_integer, traits::SmartContractTrait},
	neo_types::{
		ContractParameter, ContractParameterExt, ScriptHash, StackItem, StackValueExt,
		WhitelistedContract,
		serde_with_utils::{deserialize_script_hash, serialize_script_hash},
	},
};

/// A native getter and the range permitted for its returned VM integer.
#[derive(Clone, Copy)]
struct PolicyField {
	method: &'static str,
	min: i64,
	max: i64,
}

impl PolicyField {
	fn decode<T: TryFrom<i64>>(self, item: &StackItem) -> Result<T, ContractError> {
		let value = crate::neo_contract::decode_vm_integer(item, self.method)?;
		if !(self.min..=self.max).contains(&value) {
			return Err(ContractError::InvalidResponse(format!(
				"{} returned {value}, expected {}..={}",
				self.method, self.min, self.max
			)));
		}
		checked_vm_integer(value, self.method)
	}
}

fn check_policy_arg<T: PartialOrd + std::fmt::Display>(
	name: &str,
	value: T,
	min: T,
	max: T,
) -> Result<(), ContractError> {
	if value < min || value > max {
		return Err(ContractError::InvalidArgError(format!(
			"{name} must be in {min}..={max}, got {value}"
		)));
	}
	Ok(())
}

/// The Policy native contract for managing system policies.
///
/// This contract controls network parameters such as fees, blocked accounts,
/// and various protocol settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyContract<'a, P: JsonRpcProvider> {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	script_hash: ScriptHash,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
}

impl<'a, P: JsonRpcProvider + 'static> PolicyContract<'a, P> {
	/// The name of the Policy contract.
	pub const NAME: &'static str = "PolicyContract";

	/// The default execution fee factor.
	pub const DEFAULT_EXEC_FEE_FACTOR: u32 = 30;

	/// The default storage price.
	pub const DEFAULT_STORAGE_PRICE: u32 = 100000;

	/// The default network fee per byte (in datoshi, 1 datoshi = 1e-8 GAS).
	pub const DEFAULT_FEE_PER_BYTE: u32 = 1000;

	/// The default fee for transaction attributes.
	pub const DEFAULT_ATTRIBUTE_FEE: u32 = 0;

	/// The default fee for NotaryAssisted attribute (in datoshi).
	pub const DEFAULT_NOTARY_ASSISTED_ATTRIBUTE_FEE: u32 = 10_000_000;

	/// Maximum fee per transaction byte in GAS base units.
	pub const MAX_FEE_PER_BYTE: i64 = 100_000_000;

	/// Number of picoGAS in a GAS base unit.
	pub const EXEC_FEE_FACTOR_MULTIPLIER: u64 = 10_000;

	/// Maximum raw execution fee factor since HF_Faun.
	pub const MAX_EXEC_PICO_FEE_FACTOR: u64 =
		Self::MAX_EXEC_FEE_FACTOR * Self::EXEC_FEE_FACTOR_MULTIPLIER;

	/// The maximum whole execution fee factor before HF_Faun.
	pub const MAX_EXEC_FEE_FACTOR: u64 = 100;

	/// The maximum fee for transaction attributes.
	pub const MAX_ATTRIBUTE_FEE: u32 = 1_000_000_000;

	/// The maximum storage price.
	pub const MAX_STORAGE_PRICE: u32 = 10_000_000;

	/// The maximum block generation time in milliseconds.
	pub const MAX_MILLISECONDS_PER_BLOCK: u32 = 30_000;

	/// The maximum MaxValidUntilBlockIncrement value (1 day of 1-second blocks).
	pub const MAX_MAX_VALID_UNTIL_BLOCK_INCREMENT: u32 = 86400;

	/// The maximum MaxTraceableBlocks value (1 year of 15-second blocks).
	pub const MAX_MAX_TRACEABLE_BLOCKS: u32 = 2_102_400;

	/// The maximum TemporaryStorageMaxTTL value the committee can set
	/// (365 days in milliseconds). Introduced with HF_Huyao (Neo v3.11.x).
	pub const MAX_TEMPORARY_STORAGE_MAX_TTL: u64 = 365 * 24 * 60 * 60 * 1_000;

	const FEE: PolicyField =
		PolicyField { method: "getFeePerByte", min: 0, max: Self::MAX_FEE_PER_BYTE };
	const EXEC: PolicyField =
		PolicyField { method: "getExecFeeFactor", min: 0, max: Self::MAX_EXEC_FEE_FACTOR as i64 };
	const PICO: PolicyField = PolicyField {
		method: "getExecPicoFeeFactor",
		min: 1,
		max: Self::MAX_EXEC_PICO_FEE_FACTOR as i64,
	};
	const STORAGE: PolicyField =
		PolicyField { method: "getStoragePrice", min: 1, max: Self::MAX_STORAGE_PRICE as i64 };
	// Genesis configuration can exceed the bounds on subsequent committee changes.
	const BLOCK_MS: PolicyField =
		PolicyField { method: "getMillisecondsPerBlock", min: 1, max: u32::MAX as i64 };
	const VUB: PolicyField =
		PolicyField { method: "getMaxValidUntilBlockIncrement", min: 1, max: u32::MAX as i64 };
	const TRACEABLE: PolicyField =
		PolicyField { method: "getMaxTraceableBlocks", min: 1, max: u32::MAX as i64 };
	const TTL: PolicyField = PolicyField {
		method: "getTemporaryStorageMaxTTL",
		min: 0,
		max: Self::MAX_TEMPORARY_STORAGE_MAX_TTL as i64,
	};
	const ATTRIBUTE: PolicyField =
		PolicyField { method: "getAttributeFee", min: 0, max: Self::MAX_ATTRIBUTE_FEE as i64 };

	async fn read_policy_field<T: TryFrom<i64>>(
		&self,
		field: PolicyField,
		params: Vec<ContractParameter>,
	) -> Result<T, ContractError> {
		let item = self.call_function_returning_item(field.method, params).await?;
		field.decode(&item)
	}

	/// Creates a new PolicyContract instance.
	pub fn new(provider: Option<&'a RpcClient<P>>) -> Self {
		Self { script_hash: Self::calc_native_contract_hash_unchecked(Self::NAME), provider }
	}

	// ========== Basic Policy Methods ==========

	/// Gets the network fee per transaction byte (in datoshi).
	pub async fn get_fee_per_byte(&self) -> Result<i64, ContractError> {
		self.read_policy_field(Self::FEE, vec![]).await
	}

	/// Gets the execution fee factor.
	///
	/// This is a multiplier used to calculate system fees for transactions.
	/// After HF_Faun, this returns the factor without decimals (use `get_exec_pico_fee_factor`
	/// for the full precision value).
	pub async fn get_exec_fee_factor(&self) -> Result<u32, ContractError> {
		self.read_policy_field(Self::EXEC, vec![]).await
	}

	/// Gets the execution fee factor in pico-GAS (1 pico-GAS = 1e-12 GAS).
	///
	/// This method is available after HF_Faun and returns the fee factor with full decimal precision.
	pub async fn get_exec_pico_fee_factor(&self) -> Result<i64, ContractError> {
		self.read_policy_field(Self::PICO, vec![]).await
	}

	/// Gets the storage price (cost per byte of storage).
	pub async fn get_storage_price(&self) -> Result<u32, ContractError> {
		self.read_policy_field(Self::STORAGE, vec![]).await
	}

	// ========== Block Time and Limits (HF_Echidna) ==========

	/// Gets the block generation time in milliseconds.
	///
	/// This method is available after HF_Echidna.
	pub async fn get_milliseconds_per_block(&self) -> Result<u32, ContractError> {
		self.read_policy_field(Self::BLOCK_MS, vec![]).await
	}

	/// Sets the block generation time in milliseconds.
	///
	/// This method requires committee approval.
	/// Value must be between 1 and MAX_MILLISECONDS_PER_BLOCK (30,000).
	///
	/// Available after HF_Echidna.
	pub async fn set_milliseconds_per_block(
		&self,
		value: u32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		check_policy_arg("setMillisecondsPerBlock", value, 1, Self::MAX_MILLISECONDS_PER_BLOCK)?;
		self.invoke_function(
			"setMillisecondsPerBlock",
			vec![ContractParameter::integer(value.into())],
		)
		.await
	}

	/// Gets the maximum ValidUntilBlock increment for transactions.
	///
	/// This method is available after HF_Echidna.
	pub async fn get_max_valid_until_block_increment(&self) -> Result<u32, ContractError> {
		self.read_policy_field(Self::VUB, vec![]).await
	}

	/// Sets the maximum ValidUntilBlock increment.
	///
	/// This method requires committee approval.
	/// Value must be between 1 and MAX_MAX_VALID_UNTIL_BLOCK_INCREMENT (86,400)
	/// and less than MaxTraceableBlocks.
	///
	/// Available after HF_Echidna.
	pub async fn set_max_valid_until_block_increment(
		&self,
		value: u32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		check_policy_arg(
			"setMaxValidUntilBlockIncrement",
			value,
			1,
			Self::MAX_MAX_VALID_UNTIL_BLOCK_INCREMENT,
		)?;
		self.invoke_function(
			"setMaxValidUntilBlockIncrement",
			vec![ContractParameter::integer(value.into())],
		)
		.await
	}

	/// Gets the maximum number of blocks accessible to smart contracts.
	///
	/// This method is available after HF_Echidna.
	pub async fn get_max_traceable_blocks(&self) -> Result<u32, ContractError> {
		self.read_policy_field(Self::TRACEABLE, vec![]).await
	}

	/// Sets the maximum number of traceable blocks.
	///
	/// This method requires committee approval.
	/// Value must be between 1 and MAX_MAX_TRACEABLE_BLOCKS (2,102,400),
	/// cannot be increased, and must be greater than MaxValidUntilBlockIncrement.
	///
	/// Available after HF_Echidna.
	pub async fn set_max_traceable_blocks(
		&self,
		value: u32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		check_policy_arg("setMaxTraceableBlocks", value, 1, Self::MAX_MAX_TRACEABLE_BLOCKS)?;
		self.invoke_function(
			"setMaxTraceableBlocks",
			vec![ContractParameter::integer(value.into())],
		)
		.await
	}

	// ========== Attribute Fees (HF_Echidna) ==========

	/// Gets the fee for a specific transaction attribute type.
	///
	/// Available after HF_Echidna.
	///
	/// # Arguments
	///
	/// * `attribute_type` - The transaction attribute type (as a byte value).
	pub async fn get_attribute_fee(&self, attribute_type: u8) -> Result<u32, ContractError> {
		self.read_policy_field(
			Self::ATTRIBUTE,
			vec![ContractParameter::integer(attribute_type.into())],
		)
		.await
	}

	/// Sets the fee for a specific transaction attribute type.
	///
	/// This method requires committee approval.
	///
	/// Available after HF_Echidna.
	///
	/// # Arguments
	///
	/// * `attribute_type` - The transaction attribute type (as a byte value).
	/// * `value` - The fee value (must be <= MAX_ATTRIBUTE_FEE).
	pub async fn set_attribute_fee(
		&self,
		attribute_type: u8,
		value: u32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		check_policy_arg("setAttributeFee", value, 0, Self::MAX_ATTRIBUTE_FEE)?;
		self.invoke_function(
			"setAttributeFee",
			vec![
				ContractParameter::integer(attribute_type.into()),
				ContractParameter::integer(value.into()),
			],
		)
		.await
	}

	// ========== Account Blocking ==========

	/// Checks if the specified account is blocked.
	pub async fn is_blocked(&self, script_hash: &H160) -> Result<bool, ContractError> {
		self.call_function_returning_bool("isBlocked", vec![ContractParameter::h160(script_hash)])
			.await
	}

	/// Gets blocked accounts as an iterator.
	///
	/// Available after HF_Faun.
	pub async fn get_blocked_accounts(&self) -> Result<NeoIterator<'_, H160, P>, ContractError> {
		self.call_function_returning_iterator(
			"getBlockedAccounts",
			vec![],
			Arc::new(Self::blocked_hash),
		)
		.await
	}

	fn blocked_hash(item: StackItem) -> Result<H160, ContractError> {
		item.as_hash160().ok_or_else(|| {
			ContractError::UnexpectedReturnType("Expected a blocked account Hash160".into())
		})
	}

	/// Read up to `limit` entries in node order and close any iterator session.
	/// A bare iterator without a session or inline results is checked by one VM script.
	pub async fn get_blocked_accounts_up_to(
		&self,
		limit: usize,
		batch_size: usize,
	) -> Result<Vec<H160>, ContractError> {
		super::iterator::collect_read_only_prefix(
			limit,
			batch_size,
			self.get_blocked_accounts(),
			async |n| self.get_blocked_accounts_expanded(n).await,
		)
		.await
	}

	/// Read a bounded prefix in a single VM script without an iterator session.
	pub async fn get_blocked_accounts_expanded(
		&self,
		limit: usize,
	) -> Result<Vec<H160>, ContractError> {
		self.call_function_and_unwrap_iterator(
			"getBlockedAccounts",
			vec![],
			limit,
			Self::blocked_hash,
		)
		.await
	}

	/// Gets all blocked accounts by fully unwrapping the iterator.
	///
	/// Available after HF_Faun.
	pub async fn get_blocked_accounts_all(&self) -> Result<Vec<H160>, ContractError> {
		self.get_blocked_accounts_all_with_batch(
			<Self as SmartContractTrait>::DEFAULT_ITERATOR_COUNT,
		)
		.await
	}

	/// Gets all blocked accounts using a custom batch size.
	///
	/// Available after HF_Faun.
	pub async fn get_blocked_accounts_all_with_batch(
		&self,
		batch_size: usize,
	) -> Result<Vec<H160>, ContractError> {
		super::iterator::checked_iterator_batch_size(batch_size)?;
		let iterator = self.get_blocked_accounts().await?;
		iterator.collect_all(batch_size).await
	}

	/// Blocks an account.
	///
	/// This method requires committee approval.
	/// After HF_Faun, blocking an account will also clear its votes.
	pub async fn block_account(
		&self,
		account: &H160,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.invoke_function("blockAccount", vec![ContractParameter::h160(account)])
			.await
	}

	/// Blocks an account by address.
	///
	/// This method requires committee approval.
	pub async fn block_account_address(
		&self,
		address: &str,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		let account = ScriptHash::from_address(address)
			.map_err(|_| ContractError::InvalidAccount("Invalid address".to_string()))?;
		self.block_account(&account).await
	}

	/// Unblocks an account.
	///
	/// This method requires committee approval.
	pub async fn unblock_account(
		&self,
		account: &H160,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.invoke_function("unblockAccount", vec![ContractParameter::h160(account)])
			.await
	}

	/// Unblocks an account by address.
	///
	/// This method requires committee approval.
	pub async fn unblock_account_address(
		&self,
		address: &str,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		let account = ScriptHash::from_address(address)
			.map_err(|_| ContractError::InvalidAccount("Invalid address".to_string()))?;
		self.unblock_account(&account).await
	}

	// ========== Fee Factor and Price Setters ==========

	/// Sets the network fee per byte.
	///
	/// This method requires committee approval.
	/// Value must be between 0 and 100,000,000.
	pub async fn set_fee_per_byte(
		&self,
		fee: i64,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		check_policy_arg("setFeePerByte", fee, 0, Self::MAX_FEE_PER_BYTE)?;
		self.invoke_function("setFeePerByte", vec![ContractParameter::integer(fee.into())])
			.await
	}

	/// Sets the execution fee factor.
	///
	/// This method requires committee approval.
	/// Pass the raw network value. Before HF_Faun the range is 1..=100.
	/// From HF_Faun it is 1..=1,000,000 picoGAS. The builder checks the
	/// wider range offline and leaves fork-specific checks to the network.
	pub async fn set_exec_fee_factor(
		&self,
		fee: u64,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		check_policy_arg("setExecFeeFactor", fee, 1, Self::MAX_EXEC_PICO_FEE_FACTOR)?;
		self.invoke_function("setExecFeeFactor", vec![ContractParameter::integer(fee.into())])
			.await
	}

	/// Sets the storage price.
	///
	/// This method requires committee approval.
	/// Value must be between 1 and MAX_STORAGE_PRICE (10,000,000).
	pub async fn set_storage_price(
		&self,
		price: u32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		check_policy_arg("setStoragePrice", price, 1, Self::MAX_STORAGE_PRICE)?;
		self.invoke_function("setStoragePrice", vec![ContractParameter::integer(price.into())])
			.await
	}

	// ========== Whitelist Fee Contracts (HF_Faun) ==========

	/// Gets whitelisted fee contracts as an iterator.
	///
	/// Available after HF_Faun.
	pub async fn get_whitelist_fee_contracts(
		&self,
	) -> Result<NeoIterator<'_, WhitelistedContract, P>, ContractError> {
		self.call_function_returning_iterator(
			"getWhitelistFeeContracts",
			vec![],
			Arc::new(Self::whitelist_record),
		)
		.await
	}

	fn whitelist_record(item: StackItem) -> Result<WhitelistedContract, ContractError> {
		WhitelistedContract::from_stack_item(&item).map_err(|err| {
			ContractError::UnexpectedReturnType(format!("WhitelistedContract: {err}"))
		})
	}

	/// Read up to `limit` entries in node order and close any iterator session.
	/// A bare iterator without a session or inline results is checked by one VM script.
	pub async fn get_whitelist_fee_contracts_up_to(
		&self,
		limit: usize,
		batch_size: usize,
	) -> Result<Vec<WhitelistedContract>, ContractError> {
		super::iterator::collect_read_only_prefix(
			limit,
			batch_size,
			self.get_whitelist_fee_contracts(),
			async |n| self.get_whitelist_fee_contracts_expanded(n).await,
		)
		.await
	}

	/// Read a bounded prefix in a single VM script without an iterator session.
	pub async fn get_whitelist_fee_contracts_expanded(
		&self,
		limit: usize,
	) -> Result<Vec<WhitelistedContract>, ContractError> {
		self.call_function_and_unwrap_iterator(
			"getWhitelistFeeContracts",
			vec![],
			limit,
			Self::whitelist_record,
		)
		.await
	}

	/// Gets all whitelisted fee contracts by fully unwrapping the iterator.
	///
	/// Available after HF_Faun.
	pub async fn get_whitelist_fee_contracts_all(
		&self,
	) -> Result<Vec<WhitelistedContract>, ContractError> {
		self.get_whitelist_fee_contracts_all_with_batch(
			<Self as SmartContractTrait>::DEFAULT_ITERATOR_COUNT,
		)
		.await
	}

	/// Gets all whitelisted fee contracts using a custom batch size.
	///
	/// Available after HF_Faun.
	pub async fn get_whitelist_fee_contracts_all_with_batch(
		&self,
		batch_size: usize,
	) -> Result<Vec<WhitelistedContract>, ContractError> {
		super::iterator::checked_iterator_batch_size(batch_size)?;
		let iterator = self.get_whitelist_fee_contracts().await?;
		iterator.collect_all(batch_size).await
	}

	/// Sets a whitelisted contract method for fee exemption.
	///
	/// When a contract method is whitelisted, invocations use the specified fixed fee
	/// instead of the calculated execution fee.
	///
	/// This method requires committee approval.
	/// Available after HF_Faun.
	///
	/// # Arguments
	///
	/// * `contract_hash` - The contract to whitelist.
	/// * `method` - The method name.
	/// * `arg_count` - The method arity, or -1 for a wildcard lookup.
	/// * `fixed_fee` - The nonnegative fixed fee in GAS base units.
	pub async fn set_whitelist_fee_contract(
		&self,
		contract_hash: &H160,
		method: &str,
		arg_count: i32,
		fixed_fee: i64,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		WhitelistedContract::validate_fields(method, arg_count, fixed_fee)
			.map_err(ContractError::InvalidArgError)?;
		self.invoke_function(
			"setWhitelistFeeContract",
			vec![
				ContractParameter::h160(contract_hash),
				ContractParameter::string(method.into()),
				ContractParameter::integer(arg_count.into()),
				ContractParameter::integer(fixed_fee.into()),
			],
		)
		.await
	}

	/// Removes a whitelisted contract method.
	///
	/// This method requires committee approval.
	/// Available after HF_Faun.
	///
	/// # Arguments
	///
	/// * `contract_hash` - The contract to remove from whitelist.
	/// * `method` - The method name.
	/// * `arg_count` - The method arity, or -1 for a wildcard lookup.
	pub async fn remove_whitelist_fee_contract(
		&self,
		contract_hash: &H160,
		method: &str,
		arg_count: i32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		WhitelistedContract::validate_fields(method, arg_count, 0)
			.map_err(ContractError::InvalidArgError)?;
		self.invoke_function(
			"removeWhitelistFeeContract",
			vec![
				ContractParameter::h160(contract_hash),
				ContractParameter::string(method.into()),
				ContractParameter::integer(arg_count.into()),
			],
		)
		.await
	}

	// ========== Fund Recovery (HF_Faun) ==========

	/// Recovers funds from a blocked account.
	///
	/// This method requires almost full committee approval and can only be called
	/// after the account has been blocked for at least 1 year.
	///
	/// Available after HF_Faun.
	///
	/// # Arguments
	///
	/// * `account` - The blocked account to recover funds from.
	/// * `token` - The token contract to recover (must implement NEP-17).
	pub async fn recover_fund(
		&self,
		account: &H160,
		token: &H160,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.invoke_function(
			"recoverFund",
			vec![ContractParameter::h160(account), ContractParameter::h160(token)],
		)
		.await
	}

	// ========== Hardfork Activation (HF_Huyao, Neo v3.11.x) ==========

	/// Gets the block height at which a hardfork was activated via a committee
	/// transaction, or `None` if the hardfork is unknown or not scheduled on-chain.
	///
	/// The hardfork name must be the raw Policy name (case-sensitive), e.g.
	/// `"Iara"`, `"Jackalope"` — not `"HF_Iara"`. Use
	/// [`crate::neo_types::Hardfork::raw_name`] to convert an enum value.
	///
	/// Available after HF_Huyao (introduced in Neo v3.11.x).
	///
	/// # Arguments
	///
	/// * `hardfork` - The raw hardfork name (e.g. `"Iara"`).
	pub async fn get_hardfork_activation_height(
		&self,
		hardfork: &str,
	) -> Result<Option<u32>, ContractError> {
		let item = self
			.call_function_returning_item(
				"getHardforkActivationHeight",
				vec![ContractParameter::string(hardfork.into())],
			)
			.await?;

		match item {
			StackItem::Null => Ok(None),
			_ => crate::neo_contract::decode_token_integer(&item, "hardfork activation height")
				.map(Some),
		}
	}

	/// Builds a committee invocation that activates a hardfork on-chain.
	///
	/// Activation takes effect `activation_delay` blocks after the persisting
	/// block that includes this call. Only hardforks after HF_Huyao (e.g.
	/// `"Iara"`, `"Jackalope"`) may be activated this way; config-managed
	/// hardforks are rejected by the contract.
	///
	/// This method requires committee approval.
	/// Available after HF_Huyao (introduced in Neo v3.11.x).
	///
	/// # Arguments
	///
	/// * `hardfork` - The raw hardfork name to activate (e.g. `"Iara"`).
	/// * `activation_delay` - The number of blocks to pass before activation (must be positive).
	pub async fn activate_hardfork(
		&self,
		hardfork: &str,
		activation_delay: u32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		if activation_delay == 0 {
			return Err(ContractError::InvalidArgError(
				"Hardfork activation delay should be positive".to_string(),
			));
		}
		self.invoke_function(
			"activateHardfork",
			vec![
				ContractParameter::string(hardfork.into()),
				ContractParameter::integer(activation_delay.into()),
			],
		)
		.await
	}

	// ========== Temporary Storage Policy (HF_Huyao, Neo v3.11.x) ==========

	/// Gets the maximum allowed TTL value (in milliseconds) for key-value
	/// records in the native TemporaryStorage contract.
	///
	/// Available after HF_Huyao (introduced in Neo v3.11.x).
	pub async fn get_temporary_storage_max_ttl(&self) -> Result<u64, ContractError> {
		self.read_policy_field(Self::TTL, vec![]).await
	}

	/// Builds a committee invocation that sets the maximum allowed TTL value
	/// (in milliseconds) for key-value records in the native TemporaryStorage
	/// contract. The value must not exceed `MAX_TEMPORARY_STORAGE_MAX_TTL`.
	///
	/// This method requires committee approval.
	/// Available after HF_Huyao (introduced in Neo v3.11.x).
	///
	/// # Arguments
	///
	/// * `value` - The TemporaryStorageMaxTTL value in milliseconds.
	pub async fn set_temporary_storage_max_ttl(
		&self,
		value: u64,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		check_policy_arg(
			"setTemporaryStorageMaxTTL",
			value,
			0,
			Self::MAX_TEMPORARY_STORAGE_MAX_TTL,
		)?;
		self.invoke_function(
			"setTemporaryStorageMaxTTL",
			vec![ContractParameter::integer(value.into())],
		)
		.await
	}
}

#[async_trait]
impl<'a, P: JsonRpcProvider> SmartContractTrait<'a> for PolicyContract<'a, P> {
	type P = P;

	fn script_hash(&self) -> H160 {
		self.script_hash
	}

	fn set_script_hash(&mut self, script_hash: H160) {
		self.script_hash = script_hash;
	}

	fn provider(&self) -> Option<&RpcClient<P>> {
		self.provider
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		neo_clients::{MockProvider, RpcClient},
		neo_types::{InvocationResult, StackItem},
	};
	use neo3_vm::VmState;
	use serde_json::json;

	fn iterator_invocation_result(session_id: &str, iterator_id: &str) -> InvocationResult {
		InvocationResult::new(
			String::new(),
			VmState::Halt,
			"0".to_string(),
			None,
			vec![],
			None,
			vec![StackItem::Interop(0)],
			None,
			Some(session_id.to_string()),
		)
		.with_iterator_ids(vec![Some(iterator_id.to_string())])
	}

	#[tokio::test]
	async fn offline_policy_proposals_check_bounds_before_script_generation() {
		let p = PolicyContract::<MockProvider>::new(None);
		macro_rules! check_range {
			($method:ident, $min:expr, $max:expr) => {{
				for n in [$min, $max] {
					let tx = p.$method(n).await.unwrap();
					assert!(tx.signers().is_empty());
					assert!(tx.script().is_some());
				}
				for n in [$min - 1, $max + 1] {
					assert!(
						matches!(p.$method(n).await, Err(ContractError::InvalidArgError(_))),
						"{}({n})",
						stringify!($method)
					);
				}
			}};
		}
		check_range!(set_fee_per_byte, 0, 100_000_000);
		check_range!(set_exec_fee_factor, 1, 1_000_000);
		check_range!(set_storage_price, 1, 10_000_000);
		check_range!(set_milliseconds_per_block, 1, 30_000);
		check_range!(set_max_valid_until_block_increment, 1, 86_400);
		check_range!(set_max_traceable_blocks, 1, 2_102_400);
		for n in [0, 1_000_000_000] {
			p.set_attribute_fee(1, n).await.unwrap();
		}
		assert!(p.set_attribute_fee(1, 1_000_000_001).await.is_err());
	}

	#[tokio::test]
	async fn policy_fee_queries_reject_impossible_values_without_rounding_fractional_factors() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let p = PolicyContract::new(Some(&client));
		let reply = |n| {
			provider.push_result(
				"invokefunction",
				json!({"state":"HALT","stack":[StackItem::Integer(n)]}),
			)
		};
		reply(0);
		assert_eq!(p.get_exec_fee_factor().await.unwrap(), 0);
		reply(1);
		assert_eq!(p.get_exec_pico_fee_factor().await.unwrap(), 1);
		for n in [0, 1_000_001] {
			reply(n);
			assert!(p.get_exec_pico_fee_factor().await.is_err());
		}
		reply(101);
		assert!(p.get_exec_fee_factor().await.is_err());
		reply(100_000_001);
		assert!(p.get_fee_per_byte().await.is_err());
		reply(0);
		assert!(p.get_storage_price().await.is_err());
		reply(1_000_000_001);
		assert!(p.get_attribute_fee(1).await.is_err());
	}

	#[tokio::test]
	async fn fixed_fee_builders_allow_wildcard_arity_and_zero_fee_but_reject_invalid_parameters() {
		let p = PolicyContract::<MockProvider>::new(None);
		let h = H160::repeat_byte(1);
		p.set_whitelist_fee_contract(&h, "transfer", -1, 0).await.unwrap();
		p.remove_whitelist_fee_contract(&h, "transfer", -1).await.unwrap();
		assert!(p.set_whitelist_fee_contract(&h, "transfer", 4, -1).await.is_err());
		for (name, count) in [("", 0), ("transfer", -2)] {
			assert!(p.set_whitelist_fee_contract(&h, name, count, 0).await.is_err());
			assert!(p.remove_whitelist_fee_contract(&h, name, count).await.is_err());
		}
	}

	#[test]
	fn test_policy_contract_constants() {
		assert_eq!(PolicyContract::<MockProvider>::DEFAULT_EXEC_FEE_FACTOR, 30);
		assert_eq!(PolicyContract::<MockProvider>::DEFAULT_STORAGE_PRICE, 100000);
		assert_eq!(PolicyContract::<MockProvider>::DEFAULT_FEE_PER_BYTE, 1000);
		assert_eq!(PolicyContract::<MockProvider>::MAX_MILLISECONDS_PER_BLOCK, 30_000);
		assert_eq!(PolicyContract::<MockProvider>::MAX_MAX_VALID_UNTIL_BLOCK_INCREMENT, 86400);
		assert_eq!(PolicyContract::<MockProvider>::MAX_MAX_TRACEABLE_BLOCKS, 2_102_400);
		// Neo v3.11.2 (HF_Huyao): 365 days in milliseconds.
		assert_eq!(PolicyContract::<MockProvider>::MAX_TEMPORARY_STORAGE_MAX_TTL, 31_536_000_000);
	}

	fn simple_invocation_result(stack: Vec<StackItem>) -> InvocationResult {
		InvocationResult::new(
			String::new(),
			VmState::Halt,
			"0".to_string(),
			None,
			vec![],
			None,
			stack,
			None,
			None,
		)
	}

	#[tokio::test]
	async fn get_hardfork_activation_height_returns_none_for_unscheduled() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));

		provider.push_result(
			"invokefunction",
			serde_json::to_value(simple_invocation_result(vec![StackItem::Null])).unwrap(),
		);

		let result = contract.get_hardfork_activation_height("Iara").await.unwrap();
		assert_eq!(result, None);
	}

	#[tokio::test]
	async fn get_hardfork_activation_height_returns_scheduled_height() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));

		provider.push_result(
			"invokefunction",
			serde_json::to_value(simple_invocation_result(vec![StackItem::Integer(13_000_000)]))
				.unwrap(),
		);

		let result = contract.get_hardfork_activation_height("Iara").await.unwrap();
		assert_eq!(result, Some(13_000_000));
	}

	#[tokio::test]
	async fn activate_hardfork_rejects_zero_delay_without_rpc() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));

		let result = contract.activate_hardfork("Iara", 0).await;

		assert!(matches!(result, Err(ContractError::InvalidArgError(_))));
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn activate_hardfork_builds_invocation_script() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));

		let builder = contract.activate_hardfork("Iara", 1_000).await.unwrap();
		// Sanity: a builder was produced for the caller to sign and relay.
		let _ = builder;
		// Local script construction only: no RPC round-trip should have happened.
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn set_temporary_storage_max_ttl_rejects_out_of_range_values() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));

		let result = contract
			.set_temporary_storage_max_ttl(
				PolicyContract::<MockProvider>::MAX_TEMPORARY_STORAGE_MAX_TTL + 1,
			)
			.await;

		assert!(matches!(result, Err(ContractError::InvalidArgError(_))));
		assert!(provider.take_requests().is_empty());
	}

	#[test]
	fn test_policy_contract_name() {
		assert_eq!(PolicyContract::<MockProvider>::NAME, "PolicyContract");
	}

	#[tokio::test]
	async fn policy_prefixes_validate_limits_and_expand_only_unavailable_iterators() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let p = PolicyContract::new(Some(&client));
		assert!(p.get_blocked_accounts_up_to(0, 0).await.unwrap().is_empty());
		assert!(p.get_whitelist_fee_contracts_up_to(2, 0).await.is_err());
		assert!(provider.take_requests().is_empty());

		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[{"type":"InteropInterface"}]}),
		);
		provider.push_result("invokescript",json!({"state":"HALT","gasconsumed":"1","stack":[StackItem::Array(vec![StackItem::ByteString(vec![9;20])])]}));
		assert_eq!(p.get_blocked_accounts_up_to(1, 2).await.unwrap(), [H160::repeat_byte(9)]);
		let calls = provider.take_requests();
		assert_eq!(calls.len(), 2);
		assert_eq!(calls[0].1[1], "getBlockedAccounts");
		assert_eq!(calls[1].0, "invokescript");
	}

	#[tokio::test]
	async fn policy_iterators_reject_multiple_results_and_close_session_before_returning() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let p = PolicyContract::new(Some(&client));
		provider.push_result("invokefunction",json!({"state":"HALT","session":"s","stack":[{"type":"InteropInterface","id":"it"},StackItem::Integer(1)]}));
		provider.push_result("terminatesession", json!(true));
		assert!(matches!(
			p.get_whitelist_fee_contracts_up_to(1, 2).await,
			Err(ContractError::InvalidResponse(_))
		));
		let calls = provider.take_requests();
		assert_eq!(calls.len(), 2);
		assert_eq!(calls[1], ("terminatesession".into(), json!(["s"])));
	}

	#[tokio::test]
	async fn expanded_iterator_reads_inline_without_an_rpc_session() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));
		for values in
			[vec![], vec![StackItem::Integer(1), StackItem::Integer(2), StackItem::Integer(3)]]
		{
			provider.push_result(
				"invokefunction",
				json!({"state":"HALT","stack":[
					{"type":"InteropInterface","iterator":values}
				]}),
			);
			let iter = contract
				.call_function_returning_iterator("items", vec![], std::sync::Arc::new(Ok))
				.await
				.unwrap();
			assert_eq!(iter.collect_all(2).await.unwrap(), values);
			assert_eq!(provider.take_requests().len(), 1);
		}
	}

	#[tokio::test]
	async fn expanded_iterator_preserves_session_prefix_and_remaining_limit() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));
		provider.push_result("invokefunction",json!({"state":"HALT","session":"s","stack":[
			{"type":"InteropInterface","interface":"IIterator","id":"it","iterator":[StackItem::Integer(1),StackItem::Integer(2)]}
		]}));
		provider.push_result("traverseiterator", json!([StackItem::Integer(3)]));
		provider.push_result("terminatesession", json!(true));
		let iter = contract
			.call_function_returning_iterator("items", vec![], std::sync::Arc::new(Ok))
			.await
			.unwrap();
		let values = iter.collect_up_to(3, 10).await.unwrap();
		assert_eq!(values, [StackItem::Integer(1), StackItem::Integer(2), StackItem::Integer(3)]);
		let requests = provider.take_requests();
		assert_eq!(requests.len(), 3);
		assert_eq!(requests[1], ("traverseiterator".into(), json!(["s", "it", 1])));
		assert_eq!(requests[2], ("terminatesession".into(), json!(["s"])));
	}

	#[tokio::test]
	async fn expanded_iterator_truncation_is_not_exhaustion() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[
				{"type":"InteropInterface","iterator":[StackItem::Integer(7)],"truncated":true}
			]}),
		);
		for limit in [1, 2, usize::MAX] {
			let iter = contract
				.call_function_returning_iterator("items", vec![], std::sync::Arc::new(Ok))
				.await
				.unwrap();
			assert!(!iter.has_session());
			assert!(iter.is_truncated());
			assert!(iter.traverse(0).await.unwrap().is_empty());
			let result = iter.collect_up_to(limit, 2).await;
			if limit == 1 {
				assert_eq!(result.unwrap(), [StackItem::Integer(7)]);
			} else {
				assert!(matches!(result, Err(ContractError::IteratorTruncated)));
			}
			assert_eq!(provider.take_requests().len(), 1);
		}
	}

	#[tokio::test]
	async fn expanded_iterator_prefix_can_satisfy_a_limit_without_traversal() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","session":"s","stack":[
				{"type":"InteropInterface","id":"i","iterator":[StackItem::Integer(1),StackItem::Integer(2)]}
			]}),
		);
		provider.push_result("terminatesession", json!(true));
		let iter = contract
			.call_function_returning_iterator("items", vec![], std::sync::Arc::new(Ok))
			.await
			.unwrap();
		assert!(iter.has_session());
		assert!(!iter.is_truncated());
		assert_eq!(iter.collect_up_to(1, 32).await.unwrap(), [StackItem::Integer(1)]);
		let requests = provider.take_requests();
		assert_eq!(requests.len(), 2);
		assert_eq!(requests[1], ("terminatesession".into(), json!(["s"])));
	}

	#[tokio::test]
	async fn expanded_iterator_invalid_data_closes_session_even_if_cleanup_fails() {
		for (values, truncated) in [
			(json!("bad"), json!(false)),
			(json!([]), json!("true")),
			(json!([{"type":"invalid"}]), json!(false)),
		] {
			let provider = MockProvider::new();
			let client = RpcClient::new(provider.clone());
			let contract = PolicyContract::new(Some(&client));
			provider.push_result(
				"invokefunction",
				json!({"state":"HALT","session":"s","stack":[
					{"type":"InteropInterface","id":"i","iterator":values,"truncated":truncated}
				]}),
			);
			provider.push_result("terminatesession", json!(false));
			let err = contract.get_blocked_accounts().await.unwrap_err();
			assert!(err.to_string().contains("stack[0]"), "{err}");
			let requests = provider.take_requests();
			assert_eq!(requests.len(), 2);
			assert_eq!(requests[1], ("terminatesession".into(), json!(["s"])));
		}
	}

	#[tokio::test]
	async fn invalid_iterator_response_closes_the_open_session() {
		for id in [None, Some(""), Some("  ")] {
			let provider = MockProvider::new();
			let client = RpcClient::new(provider.clone());
			let contract = PolicyContract::new(Some(&client));
			let result = iterator_invocation_result("session", "id")
				.with_iterator_ids(vec![id.map(str::to_owned)]);
			provider.push_result("invokefunction", serde_json::to_value(result).unwrap());
			provider.push_result("terminatesession", json!(true));
			assert!(matches!(
				contract.get_blocked_accounts().await,
				Err(ContractError::InvalidResponse(_))
			));
			let requests = provider.take_requests();
			assert_eq!(requests.len(), 2);
			assert_eq!(requests[1], ("terminatesession".into(), json!(["session"])));
		}
	}

	#[tokio::test]
	async fn unwrap_iterator_respects_the_limit_before_mapping() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));
		let empty = contract
			.call_function_and_unwrap_iterator("items", vec![], 0, Ok)
			.await
			.unwrap();
		assert!(empty.is_empty());
		assert!(provider.take_requests().is_empty());
		provider.push_result(
			"invokescript",
			json!({
				"state":"HALT", "gasconsumed":"1", "stack":[StackItem::Array(vec![StackItem::Integer(1),StackItem::Integer(2)])]
			}),
		);
		let result = contract.call_function_and_unwrap_iterator("items", vec![], 1, Ok).await;
		assert!(matches!(result, Err(ContractError::InvalidResponse(_))));
	}

	#[tokio::test]
	async fn test_get_blocked_accounts_iterator_rejects_invalid_items() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));
		let hash = contract.script_hash();

		provider.push_result_with_params(
			"invokefunction",
			json!([hash.to_hex(), "getBlockedAccounts", [], []]),
			serde_json::to_value(iterator_invocation_result("session-1", "iter-1")).unwrap(),
		);
		provider.push_result_with_params(
			"traverseiterator",
			json!(["session-1", "iter-1", 1]),
			serde_json::to_value(vec![StackItem::Integer(7)]).unwrap(),
		);

		let iterator = contract.get_blocked_accounts().await.unwrap();
		let result = iterator.traverse(1).await;
		assert!(matches!(
			result,
			Err(ContractError::UnexpectedReturnType(message))
				if message.contains("Hash160")
		));
	}

	#[tokio::test]
	async fn test_get_whitelist_fee_contracts_iterator_rejects_invalid_items() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let contract = PolicyContract::new(Some(&client));
		let hash = contract.script_hash();

		provider.push_result_with_params(
			"invokefunction",
			json!([hash.to_hex(), "getWhitelistFeeContracts", [], []]),
			serde_json::to_value(iterator_invocation_result("session-2", "iter-2")).unwrap(),
		);
		provider.push_result_with_params(
			"traverseiterator",
			json!(["session-2", "iter-2", 1]),
			serde_json::to_value(vec![StackItem::Integer(11)]).unwrap(),
		);

		let iterator = contract.get_whitelist_fee_contracts().await.unwrap();
		let result = iterator.traverse(1).await;
		assert!(matches!(
			result,
			Err(ContractError::UnexpectedReturnType(message))
				if message.contains("WhitelistedContract")
		));
	}

	#[tokio::test]
	async fn blocked_accounts_reject_invalid_batch_sizes_before_opening_iterator() {
		for batch_size in [0, i32::MAX as usize + 1] {
			let provider = MockProvider::new();
			let client = RpcClient::new(provider.clone());
			let contract = PolicyContract::new(Some(&client));

			let result = contract.get_blocked_accounts_all_with_batch(batch_size).await;

			assert!(matches!(result, Err(ContractError::InvalidArgError(_))));
			assert!(provider.take_requests().is_empty());
		}
	}

	#[tokio::test]
	async fn whitelist_rejects_invalid_batch_sizes_before_opening_iterator() {
		for batch_size in [0, i32::MAX as usize + 1] {
			let provider = MockProvider::new();
			let client = RpcClient::new(provider.clone());
			let contract = PolicyContract::new(Some(&client));

			let result = contract.get_whitelist_fee_contracts_all_with_batch(batch_size).await;

			assert!(matches!(result, Err(ContractError::InvalidArgError(_))));
			assert!(provider.take_requests().is_empty());
		}
	}
}
