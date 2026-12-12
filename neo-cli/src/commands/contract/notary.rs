use super::{account_hash, contract_read_error};
use crate::{
	commands::{format_gas_units, output_json, validate_transfer_result, wallet::CliState},
	errors::CliError,
};
use neo3::{
	neo_builder::{AccountSigner, TransactionBuilder},
	neo_clients::JsonRpcProvider,
	neo_contract::{NotaryContract, SmartContractTrait},
	neo_types::StackItem,
	sdk::DecimalAmount,
};
use primitive_types::H160;
use serde_json::json;

struct Simulation {
	script_hex: String,
	gas_consumed: Option<String>,
}

impl Simulation {
	fn print_cost(&self) {
		println!(
			"Execution cost (GAS): {}",
			self.gas_consumed.as_deref().unwrap_or("not reported")
		);
	}
}

async fn simulate<P: JsonRpcProvider + 'static>(
	contract: &NotaryContract<'_, P>,
	sender: H160,
	builder: &TransactionBuilder<'_, P>,
	method: &str,
) -> Result<Simulation, CliError> {
	let script = builder
		.script()
		.as_deref()
		.ok_or_else(|| CliError::Contract("Missing Notary script".into()))?;
	let signer = AccountSigner::called_by_entry_hash160(sender)?;
	let result = contract
		.call_script_value(script, &[signer.into()])
		.await
		.map_err(contract_read_error)?;
	if method == "transfer" {
		validate_transfer_result(&result)?;
	} else {
		match result.stack.as_slice() {
			[StackItem::Boolean(true)] => {},
			[StackItem::Boolean(false)] => {
				return Err(CliError::TransactionFailed(format!("Notary {method} returned false")));
			},
			_ => return Err(CliError::Rpc(format!("Expected one Boolean from Notary {method}"))),
		}
	}
	Ok(Simulation {
		script_hex: hex::encode(script),
		gas_consumed: result.gas_consumed_units()?.map(format_gas_units).transpose()?,
	})
}

pub(super) async fn status(state: &CliState, account: &str) -> Result<(), CliError> {
	let owner = account_hash(account)?;
	let contract = NotaryContract::new(Some(state.checked_rpc_client().await?));
	let deposit = contract.get_deposit(&owner).await.map_err(contract_read_error)?;
	let gas = format_gas_units(&deposit.amount)?;
	let minimum = deposit.minimum_amount();
	let minimum_gas = format_gas_units(minimum)?;
	if state.json_output {
		return output_json(
			state,
			&json!({
				"account":owner,"block_height":deposit.block_height,
				"base_units":deposit.amount.to_string(),"gas":gas,
				"till":deposit.till,"exists":deposit.exists(),"unlocked":deposit.is_unlocked(),
				"minimum_till":deposit.minimum_till(),"minimum_base_units":minimum.to_string(),
				"minimum_gas":minimum_gas, "fee_per_key":deposit.fee_per_key,
				"max_not_valid_before_delta":deposit.max_not_valid_before_delta
			}),
		);
	}
	println!("Notary account: {owner:#x}");
	println!("Block height: {}", deposit.block_height);
	println!("Balance: {gas} GAS");
	if deposit.exists() {
		println!("Expiration block: {}", deposit.till);
		println!("Unlocked: {}", deposit.is_unlocked());
	} else {
		println!("No existing deposit");
	}
	println!("Minimum payment: {minimum_gas} GAS");
	match deposit.minimum_till() {
		Some(till) => println!("Earliest lock argument: {till}"),
		None => println!("No representable lock height"),
	}
	println!("Fee per key: {} datoshi", deposit.fee_per_key);
	println!("Maximum NotValidBefore delta: {} blocks", deposit.max_not_valid_before_delta);
	Ok(())
}

pub(super) async fn preview(
	state: &CliState,
	account: &str,
	beneficiary: Option<&str>,
	amount: &str,
	till: u32,
) -> Result<(), CliError> {
	let sender = account_hash(account)?;
	let beneficiary = beneficiary.map(account_hash).transpose()?;
	let owner = beneficiary.unwrap_or(sender);
	let amount = DecimalAmount::parse(amount, 8)
		.map_err(|e| CliError::Input(format!("Invalid GAS amount: {e}")))?;
	let units = amount
		.raw_vm_integer()
		.ok_or_else(|| CliError::Input("GAS amount exceeds the Neo VM integer range".into()))?;
	let contract = NotaryContract::new(Some(state.checked_rpc_client().await?));
	let deposit = contract.get_deposit(&owner).await.map_err(contract_read_error)?;
	let estimated_till = deposit
		.check_payment(&sender, &units, till)
		.map_err(|e| CliError::Input(e.to_string()))?;
	let builder = contract
		.deposit(&sender, beneficiary.as_ref(), units, till)
		.await
		.map_err(contract_read_error)?;
	let sim = simulate(&contract, sender, &builder, "transfer").await?;
	let gas = format_gas_units(amount.raw())?;
	if state.json_output {
		return output_json(
			state,
			&json!({
				"payer":sender,"beneficiary":owner,"base_units":amount.raw(),"gas":gas,
				"block_height":deposit.block_height,"requested_till":till,"estimated_till":estimated_till,
				"gas_consumed":sim.gas_consumed,"script_hex":sim.script_hex,"simulated":true
			}),
		);
	}
	println!("Simulation succeeded. No transaction submitted.");
	println!("Payer: {sender:#x}");
	println!("Beneficiary: {owner:#x}");
	println!("Payment: {gas} GAS");
	println!("Requested expiration: {till}");
	println!("Estimated expiration at block {}: {estimated_till}", deposit.block_height);
	sim.print_cost();
	Ok(())
}

pub(super) async fn preview_lock(
	state: &CliState,
	account: &str,
	till: u32,
) -> Result<(), CliError> {
	let owner = account_hash(account)?;
	let contract = NotaryContract::new(Some(state.checked_rpc_client().await?));
	let deposit = contract.get_deposit(&owner).await.map_err(contract_read_error)?;
	deposit.check_lock(till).map_err(|e| CliError::Input(e.to_string()))?;
	let builder = contract.lock_deposit_until(&owner, till).await.map_err(contract_read_error)?;
	let sim = simulate(&contract, owner, &builder, "lockDepositUntil").await?;
	if state.json_output {
		return output_json(
			state,
			&json!({
				"account":owner,"block_height":deposit.block_height,"previous_till":deposit.till,
				"requested_till":till,"gas_consumed":sim.gas_consumed,"script_hex":sim.script_hex,
				"simulated":true
			}),
		);
	}
	println!("Simulation succeeded. No transaction submitted.");
	println!("Owner: {owner:#x}");
	println!("Expiration block: {} -> {till}", deposit.till);
	sim.print_cost();
	Ok(())
}

pub(super) async fn preview_withdraw(
	state: &CliState,
	account: &str,
	to: Option<&str>,
) -> Result<(), CliError> {
	let owner = account_hash(account)?;
	let to = to.map(account_hash).transpose()?;
	let contract = NotaryContract::new(Some(state.checked_rpc_client().await?));
	let deposit = contract.get_deposit(&owner).await.map_err(contract_read_error)?;
	if !deposit.exists() {
		return Err(CliError::Input("No Notary deposit to withdraw".into()));
	}
	if !deposit.is_unlocked() {
		return Err(CliError::Input(format!(
			"Notary deposit locked until block {}. Current height is {}",
			deposit.till, deposit.block_height
		)));
	}
	let builder = contract.withdraw(&owner, to.as_ref()).await.map_err(contract_read_error)?;
	let sim = simulate(&contract, owner, &builder, "withdraw").await?;
	let recipient = to.unwrap_or(owner);
	let gas = format_gas_units(&deposit.amount)?;
	if state.json_output {
		return output_json(
			state,
			&json!({
				"account":owner,"to":recipient,"block_height":deposit.block_height,
				"base_units":deposit.amount.to_string(),"gas":gas,
				"gas_consumed":sim.gas_consumed,"script_hex":sim.script_hex,"simulated":true
			}),
		);
	}
	println!("Simulation succeeded. No transaction submitted.");
	println!("Owner: {owner:#x}");
	println!("Recipient: {recipient:#x}");
	println!("Withdrawal at block {}: {gas} GAS", deposit.block_height);
	sim.print_cost();
	Ok(())
}
