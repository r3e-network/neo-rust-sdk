use super::{IteratorOptions, NodeRole};
use crate::commands::parse_account_hash;
use crate::{errors::CliError, print_info, print_success};
use neo3::{
	neo_clients::APITrait,
	neo_contract::{ContractManagement, NeoToken, PolicyContract, RoleManagement},
	neo_crypto::Secp256r1PublicKeyExt,
};

pub(super) fn contract_read_error(err: neo3::neo_contract::ContractError) -> CliError {
	match err {
		neo3::neo_contract::ContractError::IteratorTruncated => CliError::Contract(
			"Node truncated the iterator. Use --expand or a node with iterator sessions".into(),
		),
		other => CliError::Contract(other.to_string()),
	}
}

pub(super) async fn designated(
	state: &crate::commands::wallet::CliState,
	role: NodeRole,
	height: Option<u32>,
) -> Result<(), CliError> {
	let roles = RoleManagement::new(Some(state.checked_rpc_client().await?));
	let row = roles.get_designation(role.into(), height).await.map_err(contract_read_error)?;
	let keys: Vec<_> = row.public_keys.iter().map(|key| key.get_encoded_compressed_hex()).collect();
	if state.json_output {
		return crate::commands::output_json(
			state,
			&serde_json::json!({
				"role":role,"block_index":row.block_index,"public_keys":keys
			}),
		);
	}
	println!("{:?} at block {} ({} keys)", row.role, row.block_index, keys.len());
	for key in keys {
		println!("{key}");
	}
	Ok(())
}

pub(super) async fn neo_account(
	state: &crate::commands::wallet::CliState,
	account: &str,
) -> Result<(), CliError> {
	let hash = parse_account_hash(account)?;
	let neo = NeoToken::new(Some(state.checked_rpc_client().await?));
	let result = neo.get_account_state_exact(&hash).await.map_err(contract_read_error)?;
	if state.json_output {
		return crate::commands::output_json(state, &result);
	}
	let Some(info) = result else {
		println!("No NEO account state for {hash:#x}");
		return Ok(());
	};
	println!("Balance: {} NEO", info.balance);
	println!("Balance height: {}", info.balance_height);
	println!(
		"Voting target: {}",
		info.public_key
			.map(|key| key.get_encoded_compressed_hex())
			.unwrap_or_else(|| "none".into())
	);
	println!(
		"Last GAS per vote (raw): {}",
		info.last_gas_per_vote
			.map(|n| n.to_string())
			.unwrap_or_else(|| "not reported".into())
	);
	Ok(())
}

pub(super) async fn list_candidates(
	state: &crate::commands::wallet::CliState,
	opts: IteratorOptions,
) -> Result<(), CliError> {
	let neo = NeoToken::new(Some(state.checked_rpc_client().await?));
	let limit = opts.limit as usize;
	let rows = if opts.expand {
		neo.get_all_candidates_expanded(limit).await
	} else {
		neo.get_all_candidates_up_to(limit, opts.batch_size as usize).await
	}
	.map_err(contract_read_error)?;
	if state.json_output {
		return crate::commands::output_json(state, &rows);
	}
	println!("Public key\tVotes");
	for row in &rows {
		println!("{}\t{}", row.public_key.get_encoded_compressed_hex(), row.votes);
	}
	if rows.len() == limit {
		println!("Limit reached. Increase --limit to request more candidates.");
	}
	Ok(())
}

pub(super) async fn list_contracts(
	state: &crate::commands::wallet::CliState,
	opts: IteratorOptions,
) -> Result<(), CliError> {
	let limit = opts.limit as usize;
	let client = state.checked_rpc_client().await?;
	let management = ContractManagement::new(Some(client));
	let rows = if opts.expand {
		management.get_contract_hashes_expanded(limit).await
	} else {
		management.get_contract_hashes_up_to(limit, opts.batch_size as usize).await
	}
	.map_err(contract_read_error)?;
	if state.json_output {
		return crate::commands::output_json(state, &rows);
	}
	println!("ID\tScript hash");
	for row in &rows {
		println!("{}\t{:#x}", row.id, row.hash);
	}
	if rows.len() == limit {
		println!("Limit reached. Increase --limit to request more contracts.");
	}
	Ok(())
}

pub(super) async fn list_native_contracts(
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let native_contracts = state
		.checked_rpc_client()
		.await?
		.get_native_contracts()
		.await
		.map_err(|e| CliError::Network(format!("Failed to get native contracts: {}", e)))?;

	if state.json_output {
		return crate::commands::output_json(state, &native_contracts);
	}
	print_info("Native contracts:");
	for (i, contract) in native_contracts.iter().enumerate() {
		println!(
			"{}. {} ({:#x}) ID {}",
			i + 1,
			contract.manifest().name,
			contract.hash(),
			contract.id
		);
		println!("  Supported Standards: {:?}", contract.manifest().supported_standards);
		println!();
	}

	print_success("Native contracts retrieved successfully");
	Ok(())
}

pub(super) async fn list_blocked_accounts(
	state: &crate::commands::wallet::CliState,
	opts: IteratorOptions,
) -> Result<(), CliError> {
	let policy = PolicyContract::new(Some(state.checked_rpc_client().await?));
	let limit = opts.limit as usize;
	let rows = if opts.expand {
		policy.get_blocked_accounts_expanded(limit).await
	} else {
		policy.get_blocked_accounts_up_to(limit, opts.batch_size as usize).await
	}
	.map_err(contract_read_error)?;
	if state.json_output {
		return crate::commands::output_json(state, &rows);
	}
	println!("Blocked script hashes");
	for hash in &rows {
		println!("{hash:#x}");
	}
	if rows.len() == limit {
		println!("Limit reached. Increase --limit to request more accounts.");
	}
	Ok(())
}

pub(super) async fn list_whitelist_fees(
	state: &crate::commands::wallet::CliState,
	opts: IteratorOptions,
) -> Result<(), CliError> {
	let policy = PolicyContract::new(Some(state.checked_rpc_client().await?));
	let limit = opts.limit as usize;
	let rows = if opts.expand {
		policy.get_whitelist_fee_contracts_expanded(limit).await
	} else {
		policy.get_whitelist_fee_contracts_up_to(limit, opts.batch_size as usize).await
	}
	.map_err(contract_read_error)?;
	if state.json_output {
		// String fees retain precision in JSON consumers with binary64 numbers.
		let output: Vec<_> = rows
			.iter()
			.map(|row| {
				serde_json::json!({
					"contract_hash":row.contract_hash,"method":row.method,"arg_count":row.arg_count,
					"fixed_fee":row.fixed_fee.to_string()
				})
			})
			.collect();
		return crate::commands::output_json(state, &output);
	}
	println!("Contract\tMethod\tArguments\tFixed fee (datoshi)");
	for row in &rows {
		println!(
			"{:#x}\t{:?}\t{}\t{}",
			row.contract_hash, row.method, row.arg_count, row.fixed_fee
		);
	}
	if rows.len() == limit {
		println!("Limit reached. Increase --limit to request more methods.");
	}
	Ok(())
}

pub(super) async fn show_policy(state: &crate::commands::wallet::CliState) -> Result<(), CliError> {
	let policy = PolicyContract::new(Some(state.checked_rpc_client().await?));
	let values = policy.get_snapshot().await.map_err(contract_read_error)?;
	if state.json_output {
		return crate::commands::output_json(state, &values);
	}
	fn optional(value: Option<impl std::fmt::Display>, unit: &str) -> String {
		value.map(|n| format!("{n}{unit}")).unwrap_or_else(|| "Not supported".into())
	}
	println!("Fee per byte: {} datoshi", values.fee_per_byte);
	println!("Execution fee factor: {}", values.exec_fee_factor);
	println!("Storage price: {} datoshi", values.storage_price);
	println!("Exact execution fee factor: {}", optional(values.exec_pico_fee_factor, " picoGAS"));
	println!("Block interval: {}", optional(values.milliseconds_per_block, " ms"));
	println!(
		"Max valid until block increment: {}",
		optional(values.max_valid_until_block_increment, " blocks")
	);
	println!("Max traceable blocks: {}", optional(values.max_traceable_blocks, ""));
	println!("Temporary storage max TTL: {}", optional(values.temporary_storage_max_ttl, " ms"));
	Ok(())
}
