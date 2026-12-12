use super::NotaryContract;
use crate::{
	neo_builder::{CallFlags, ScriptBuilder, ScriptBuilderExt, TransactionBuilder},
	neo_clients::JsonRpcProvider,
	neo_contract::{
		ContractError, FungibleTokenTrait, GasToken, PolicyContract, SmartContractTrait,
		decode_token_integer, is_valid_transfer_amount, transfer_builder, with_sender,
	},
	neo_protocol::Account,
	neo_types::{ContractParameter, ContractParameterExt, StackItem},
};
use num_bigint::BigInt;
use primitive_types::H160;
use serde::Serialize;

/// One account's Notary deposit and the policy used to evaluate it.
/// All fields are read in the same VM invocation.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotaryDepositSnapshot {
	/// Deposit owner.
	pub account: H160,
	/// Deposited GAS base units, serialized as a decimal string.
	#[serde_as(as = "serde_with::DisplayFromStr")]
	pub amount: BigInt,
	/// Expiration block, or zero when the deposit does not exist.
	pub till: u32,
	/// Last persisted block at read time.
	pub block_height: u32,
	/// NotaryAssisted attribute fee in GAS base units.
	pub fee_per_key: u32,
	/// Current maximum NotValidBefore delta, in blocks.
	pub max_not_valid_before_delta: u32,
}

impl NotaryDepositSnapshot {
	/// A zero balance alone does not imply that the deposit is absent.
	pub fn exists(&self) -> bool {
		self.till != 0
	}

	/// Whether the deposit lock has expired. Withdrawal still needs an owner witness.
	pub fn is_unlocked(&self) -> bool {
		self.exists() && self.block_height >= self.till
	}

	/// Minimum GAS base units required for a payment at the observed height.
	pub fn minimum_amount(&self) -> u64 {
		if self.exists() { 0 } else { 2 * u64::from(self.fee_per_key) }
	}

	/// Earliest allowed lock argument. Returns `None` if the height would overflow.
	pub fn minimum_till(&self) -> Option<u32> {
		self.block_height.checked_add(2).map(|next| next.max(self.till))
	}

	/// Check an owner's proposed extension against the current lock and height.
	pub fn check_lock(&self, till: u32) -> Result<(), ContractError> {
		if !self.exists() {
			return Err(ContractError::InvalidArgError("No Notary deposit to lock".into()));
		}
		self.check_height(till)
	}

	fn check_height(&self, till: u32) -> Result<(), ContractError> {
		let earliest = self.minimum_till().ok_or_else(expiration_overflow)?;
		if till < earliest {
			return Err(ContractError::InvalidArgError(format!(
				"Notary expiration must be at least {earliest} at block {}",
				self.block_height
			)));
		}
		Ok(())
	}

	/// Check a GAS payment against this snapshot and estimate the resulting expiration.
	///
	/// `sender` is the transaction's first signer. Only the deposit owner can
	/// change the lock. Other senders get the native default for a new deposit
	/// and preserve an existing lock. The node rechecks at execution time.
	pub fn check_payment(
		&self,
		sender: &H160,
		amount: &BigInt,
		till: u32,
	) -> Result<u32, ContractError> {
		if !is_valid_transfer_amount(amount) {
			return Err(ContractError::InvalidArgError(
				"Notary payment must fit a nonnegative VM integer".into(),
			));
		}
		let minimum = self.minimum_amount();
		if amount < &BigInt::from(minimum) {
			return Err(ContractError::InvalidArgError(format!(
				"First Notary deposit requires at least {minimum} GAS base units"
			)));
		}
		self.check_height(till)?;
		if *sender == self.account {
			Ok(till)
		} else if self.exists() {
			Ok(self.till)
		} else {
			self.block_height
				.checked_add(DEFAULT_LOCK_BLOCKS)
				.ok_or_else(expiration_overflow)
		}
	}
}

fn expiration_overflow() -> ContractError {
	ContractError::InvalidArgError("Notary expiration exceeds the block height range".into())
}

pub(super) const DEFAULT_LOCK_BLOCKS: u32 = 5760;
const NOTARY_ASSISTED: u8 = 0x22;

impl<P: JsonRpcProvider + 'static> NotaryContract<'_, P> {
	/// Read the deposit, block height, attribute fee and Notary delta in one request.
	pub async fn get_deposit(
		&self,
		account: &H160,
	) -> Result<NotaryDepositSnapshot, ContractError> {
		let policy = PolicyContract::<P>::new(None).script_hash();
		let ledger = Self::calc_native_contract_hash_unchecked("LedgerContract");
		let mut script = ScriptBuilder::new();
		let owner = [ContractParameter::h160(account)];
		let attribute = [ContractParameter::integer(NOTARY_ASSISTED.into())];
		for (contract, method, params) in [
			(self.script_hash, "balanceOf", owner.as_slice()),
			(self.script_hash, "expirationOf", owner.as_slice()),
			(ledger, "currentIndex", &[]),
			(policy, "getAttributeFee", attribute.as_slice()),
			(self.script_hash, "getMaxNotValidBeforeDelta", &[]),
		] {
			script
				.contract_call(&contract, method, params, Some(CallFlags::READ_ONLY))
				.map_err(|e| {
					ContractError::RuntimeError(format!("Cannot build Notary query: {e}"))
				})?;
		}
		let result = self.call_script_value(&script.to_bytes(), &[]).await?;
		Self::decode_deposit(*account, &result.stack)
	}

	fn decode_deposit(
		account: H160,
		stack: &[StackItem],
	) -> Result<NotaryDepositSnapshot, ContractError> {
		let [amount, till, height, fee, delta] = stack else {
			return Err(ContractError::InvalidResponse(format!(
				"Expected five Notary results, received {}",
				stack.len()
			)));
		};
		let amount: BigInt = decode_token_integer(amount, "Notary balance")?;
		let till = decode_token_integer(till, "Notary expiration")?;
		if till == 0 && amount != BigInt::default() {
			return Err(ContractError::InvalidResponse(
				"Nonzero Notary balance without an expiration".into(),
			));
		}
		let fee_per_key = decode_token_integer(fee, "NotaryAssisted fee")?;
		if fee_per_key > PolicyContract::<P>::MAX_ATTRIBUTE_FEE {
			return Err(ContractError::InvalidResponse(
				"NotaryAssisted fee exceeds policy maximum".into(),
			));
		}
		Ok(NotaryDepositSnapshot {
			account,
			amount,
			till,
			block_height: decode_token_integer(height, "Ledger height")?,
			fee_per_key,
			max_not_valid_before_delta: Self::checked_delta(decode_token_integer(
				delta,
				"Notary delta",
			)?)
			.map_err(ContractError::InvalidResponse)?,
		})
	}

	/// Build a GAS transfer to Notary without signing, broadcasting or querying a node.
	///
	/// `amount` is in GAS base units. `None` credits `from`. Use
	/// [NotaryDepositSnapshot::check_payment] to validate the amount and
	/// absolute lock height against fresh network state. Check the boolean
	/// transfer result during simulation.
	pub async fn deposit(
		&self,
		from: &H160,
		beneficiary: Option<&H160>,
		amount: impl Into<BigInt>,
		till: u32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		Self::check_till(till)?;
		let data = ContractParameter::array(vec![
			beneficiary.map_or_else(ContractParameter::any, ContractParameter::h160),
			ContractParameter::integer(till.into()),
		]);
		let script = GasToken::<P>::new(None)
			.build_transfer_script_exact(from, &self.script_hash, amount.into(), Some(data))
			.await?;
		Ok(transfer_builder(self.provider(), script))
	}

	/// Prepare a Notary deposit with the payer as a CalledByEntry signer.
	/// The returned transaction is unsigned.
	pub async fn deposit_from_account(
		&self,
		from: &Account,
		beneficiary: Option<&H160>,
		amount: impl Into<BigInt>,
		till: u32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		let tx = self.deposit(&from.get_script_hash(), beneficiary, amount, till).await?;
		with_sender(tx, from)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_builder::{SignerTrait, WitnessScope};
	use crate::neo_clients::{MockProvider, RpcClient};
	use StackItem::Integer as I;
	use serde_json::json;

	#[tokio::test]
	async fn exact_balances_and_deposits_preserve_the_entire_native_integer() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let n = NotaryContract::new(Some(&client));
		let h = H160::repeat_byte(9);
		let amount = BigInt::from(1) << 130usize;
		let big = StackItem::BigInteger(amount.to_signed_bytes_le());
		provider.push_result("invokefunction", json!({"state":"HALT","stack":[big]}));
		assert_eq!(n.balance_of_exact(&h).await.unwrap(), amount);
		assert!(n.balance_of(&h).await.is_err());
		provider.take_requests();
		provider.push_result(
			"invokescript",
			json!({"state":"HALT","gasconsumed":"1","stack":[big,I(50),I(50),I(7),I(140)]}),
		);
		let deposit = n.get_deposit(&h).await.unwrap();
		assert_eq!(deposit.account, h);
		assert_eq!(deposit.amount, amount);
		assert_eq!(serde_json::to_value(&deposit).unwrap()["amount"], amount.to_string());
		assert!(deposit.exists() && deposit.is_unlocked());
		assert_eq!(deposit.minimum_till(), Some(52));
		assert_eq!(provider.take_requests().len(), 1);
	}

	#[test]
	fn payment_rules_follow_owner_height_and_current_fee() {
		let owner = H160::repeat_byte(9);
		let other = H160::repeat_byte(3);
		let mut snapshot = NotaryContract::<MockProvider>::decode_deposit(
			owner,
			&[I(0), I(0), I(50), I(7), I(140)],
		)
		.unwrap();
		assert!(!snapshot.exists() && !snapshot.is_unlocked());
		assert_eq!(snapshot.minimum_amount(), 14);
		assert!(snapshot.check_lock(52).is_err());
		assert!(snapshot.check_payment(&owner, &13.into(), 52).is_err());
		assert!(snapshot.check_payment(&owner, &14.into(), 51).is_err());
		assert_eq!(snapshot.check_payment(&owner, &14.into(), 52).unwrap(), 52);
		assert_eq!(snapshot.check_payment(&other, &14.into(), 52).unwrap(), 5810);
		snapshot.till = 99;
		assert!(snapshot.exists() && !snapshot.is_unlocked());
		assert!(snapshot.check_lock(98).is_err());
		assert!(snapshot.check_lock(99).is_ok());
		assert_eq!(snapshot.minimum_amount(), 0);
		assert!(snapshot.check_payment(&owner, &1.into(), 98).is_err());
		assert_eq!(snapshot.check_payment(&owner, &1.into(), 100).unwrap(), 100);
		assert_eq!(snapshot.check_payment(&other, &1.into(), 100).unwrap(), 99);
		snapshot.block_height = 99;
		assert!(snapshot.is_unlocked());
		assert_eq!(snapshot.check_payment(&other, &1.into(), 101).unwrap(), 99);
		snapshot.till = 0;
		snapshot.block_height = u32::MAX - 2;
		assert_eq!(snapshot.minimum_till(), Some(u32::MAX));
		assert!(snapshot.check_payment(&other, &14.into(), u32::MAX).is_err());
		snapshot.block_height += 1;
		assert_eq!(snapshot.minimum_till(), None);
		assert!(snapshot.check_payment(&owner, &14.into(), u32::MAX).is_err());
	}

	#[tokio::test]
	async fn failed_deposit_queries_close_unexpected_sessions() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let n = NotaryContract::new(Some(&client));
		for state in ["FAULT", "HALT"] {
			provider.push_result(
				"invokescript",
				json!({"state":state,"session":"s","gasconsumed":"42","stack":[]}),
			);
			provider.push_result("terminatesession", json!(true));
			assert!(n.get_deposit(&H160::zero()).await.is_err());
			let calls = provider.take_requests();
			assert_eq!(calls.len(), 2);
			assert_eq!(calls[1], ("terminatesession".to_owned(), json!(["s"])));
		}
	}

	#[test]
	fn deposit_record_rejects_invalid_or_contradictory_fields() {
		let parse = |items: &[StackItem]| {
			NotaryContract::<MockProvider>::decode_deposit(H160::zero(), items)
		};
		let record = [I(1), I(2), I(0), I(0), I(1)];
		assert!(parse(&record).is_ok());
		assert!(parse(&record[..4]).is_err());
		for (i, bad) in
			[(0, I(-1)), (1, I(0)), (2, I(1_i64 << 32)), (3, I(1_000_000_001)), (4, I(0))]
		{
			let mut items = record.clone();
			items[i] = bad;
			assert!(parse(&items).is_err());
			items[i] = StackItem::Boolean(true);
			assert!(parse(&items).is_err());
		}
	}

	#[tokio::test]
	async fn offline_deposit_binds_the_signer_and_encodes_the_beneficiary() {
		let n = NotaryContract::<MockProvider>::new(None);
		let payer = H160::repeat_byte(1);
		let owner = H160::repeat_byte(2);
		let account = Account::from(payer);
		let tx = n.deposit_from_account(&account, Some(&owner), 20_000_000, 100).await.unwrap();
		assert_eq!(tx.signers().len(), 1);
		assert_eq!(tx.signers()[0].get_signer_hash(), &payer);
		assert_eq!(tx.signers()[0].get_scope(), WitnessScope::CALLED_BY_ENTRY);
		let unsigned = n.deposit(&payer, Some(&owner), 20_000_000, 100).await.unwrap();
		assert_eq!(unsigned.script(), tx.script());
		assert!(unsigned.signers().is_empty());
		assert_ne!(n.deposit(&payer, None, 20_000_000, 100).await.unwrap().script(), tx.script());
		assert!(n.deposit(&payer, None, 1, 1).await.is_err());
		assert!(n.deposit(&payer, None, -1, 2).await.is_err());
		assert!(n.deposit(&payer, None, BigInt::from(1) << 255usize, 2).await.is_err());
	}
}
