use super::token::{
	token_integer, validate_exact_transfer_amount, validate_transfer_amount, with_sender,
};
use crate::{
	Bytes, ContractParameter, ContractParameterExt, NNSName, ScriptHash,
	builder::TransactionBuilder,
	neo_clients::JsonRpcProvider,
	neo_contract::{ContractError, TokenTrait},
	neo_protocol::Account,
	neo_wallets::Wallet,
};
use async_trait::async_trait;
use num_bigint::BigInt;
use primitive_types::H160;

pub(crate) fn transfer_builder<P: JsonRpcProvider>(
	provider: Option<&crate::neo_clients::RpcClient<P>>,
	script: Bytes,
) -> TransactionBuilder<'_, P> {
	let builder = match provider {
		Some(provider) => TransactionBuilder::with_client(provider),
		None => TransactionBuilder::new(),
	};
	builder.set_script(Some(script))
}

#[async_trait]
pub trait FungibleTokenTrait<'a, P: JsonRpcProvider>: TokenTrait<'a, P> {
	const BALANCE_OF: &'static str = "balanceOf";
	const TRANSFER: &'static str = "transfer";

	async fn get_balance_of(&self, script_hash: &ScriptHash) -> Result<i64, ContractError> {
		self.get_balance_of_hash160(script_hash).await
	}

	async fn get_balance_of_hash160(&self, script_hash: &H160) -> Result<i64, ContractError> {
		token_integer(self, Self::BALANCE_OF, vec![ContractParameter::h160(script_hash)]).await
	}

	/// Return the balance in base units without narrowing it to i64.
	async fn get_balance_of_exact(
		&self,
		script_hash: &ScriptHash,
	) -> Result<BigInt, ContractError> {
		token_integer(self, Self::BALANCE_OF, vec![ContractParameter::h160(script_hash)]).await
	}

	/// Sum account balances, returning an error if the total exceeds i64.
	async fn get_total_balance(&self, wallet: &Wallet) -> Result<i64, ContractError> {
		let mut sum = 0i64;
		for account in wallet.accounts.values() {
			let balance = self.get_balance_of(&account.get_script_hash()).await?;
			sum = sum.checked_add(balance).ok_or_else(|| {
				ContractError::InvalidResponse(
					"Wallet balance exceeds i64. Use get_total_balance_exact".into(),
				)
			})?;
		}
		Ok(sum)
	}

	/// Sum wallet balances exactly, even when the aggregate exceeds i64.
	async fn get_total_balance_exact(&self, wallet: &Wallet) -> Result<BigInt, ContractError> {
		let mut sum = BigInt::default();
		for account in wallet.accounts.values() {
			sum += self.get_balance_of_exact(&account.get_script_hash()).await?;
		}
		Ok(sum)
	}

	/// Build a NEP-17 transfer in exact base units with a CalledByEntry signer.
	async fn transfer_from_account_exact(
		&self,
		from: &Account,
		to: &ScriptHash,
		amount: BigInt,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		let builder = self
			.transfer_from_hash160_exact(&from.get_script_hash(), to, amount, data)
			.await?;
		with_sender(builder, from)
	}

	async fn transfer_from_account(
		&self,
		from: &Account,
		to: &ScriptHash,
		amount: i64,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		let builder = self.transfer_from_hash160(&from.get_script_hash(), to, amount, data).await?;
		with_sender(builder, from)
	}

	/// Build a NEP-17 transfer in exact base units without adding a signer.
	async fn transfer_from_hash160_exact(
		&self,
		from: &ScriptHash,
		to: &ScriptHash,
		amount: BigInt,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		let script = self.build_transfer_script_exact(from, to, amount, data).await?;
		Ok(transfer_builder(self.provider(), script))
	}

	async fn transfer_from_hash160(
		&self,
		from: &ScriptHash,
		to: &ScriptHash,
		amount: i64,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		validate_transfer_amount(amount)?;
		let transfer_script = self.build_transfer_script(from, to, amount, data).await?;
		Ok(transfer_builder(self.provider(), transfer_script))
	}

	async fn build_transfer_script(
		&self,
		from: &ScriptHash,
		to: &ScriptHash,
		amount: i64,
		data: Option<ContractParameter>,
	) -> Result<Bytes, ContractError> {
		self.build_transfer_script_exact(from, to, amount.into(), data).await
	}

	/// Build an unsigned NEP-17 script from an exact number of base units.
	/// The value must fit a non-negative, signed 256-bit VM integer.
	async fn build_transfer_script_exact(
		&self,
		from: &ScriptHash,
		to: &ScriptHash,
		amount: BigInt,
		data: Option<ContractParameter>,
	) -> Result<Bytes, ContractError> {
		validate_exact_transfer_amount(&amount)?;
		self.build_invoke_function_script(
			Self::TRANSFER,
			vec![
				ContractParameter::h160(from),
				ContractParameter::h160(to),
				ContractParameter::integer(amount),
				data.unwrap_or_else(ContractParameter::any),
			],
		)
		.await
	}

	// MARK: Transfer using NNS

	/// Resolve a NeoNS name and prepare an exact transfer with a CalledByEntry signer.
	async fn transfer_from_account_to_nns_exact(
		&self,
		from: &Account,
		to: &NNSName,
		amount: BigInt,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		let builder = self
			.transfer_from_hash160_to_nns_exact(&from.get_script_hash(), to, amount, data)
			.await?;
		with_sender(builder, from)
	}

	async fn transfer_from_account_to_nns(
		&self,
		from: &Account,
		to: &NNSName,
		amount: i64,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		let builder = self
			.transfer_from_hash160_to_nns(&from.get_script_hash(), to, amount, data)
			.await?;
		with_sender(builder, from)
	}

	/// Resolve a NeoNS name and prepare an exact transfer without adding a signer.
	async fn transfer_from_hash160_to_nns_exact(
		&self,
		from: &ScriptHash,
		to: &NNSName,
		amount: BigInt,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		validate_exact_transfer_amount(&amount)?;
		let hash = self.resolve_nns_text_record(to).await?;
		self.transfer_from_hash160_exact(from, &hash, amount, data).await
	}

	async fn transfer_from_hash160_to_nns(
		&self,
		from: &ScriptHash,
		to: &NNSName,
		amount: i64,
		data: Option<ContractParameter>,
	) -> Result<TransactionBuilder<P>, ContractError> {
		validate_transfer_amount(amount)?;
		let script_hash = self.resolve_nns_text_record(to).await?;
		self.transfer_from_hash160(from, &script_hash, amount, data).await
	}
}
