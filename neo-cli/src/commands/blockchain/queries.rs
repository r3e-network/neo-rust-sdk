use crate::commands::{output_json, parse_h160, parse_h256, strip_hex_prefix};
use crate::{
	errors::CliError,
	utils_core::{print_info, print_success},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use neo3::{
	neo_clients::{APITrait, BlockId},
	neo_protocol::NeoBlock,
};

pub(super) async fn show_status(
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;

	let (version, block_count, header_count, best_hash, mempool, connections) = tokio::join!(
		rpc_client.get_node_info(),
		rpc_client.get_block_count(),
		rpc_client.get_block_header_count(),
		rpc_client.get_best_block_hash(),
		rpc_client.get_raw_mem_pool(),
		rpc_client.get_connection_count(),
	);
	let neo3::neo_protocol::NodeInfo { version, application } =
		version.map_err(|e| CliError::Network(format!("Failed to get node version: {e}")))?;
	if let Some(network) = &state.current_network {
		crate::commands::network::check_chain_id(network, version.protocol.network)?;
	}
	let block_count =
		block_count.map_err(|e| CliError::Network(format!("Failed to get block count: {e}")))?;
	let header_count =
		header_count.map_err(|e| CliError::Network(format!("Failed to get header count: {e}")))?;
	let best_hash =
		best_hash.map_err(|e| CliError::Network(format!("Failed to get best block hash: {e}")))?;
	let mempool_count = mempool.ok().map(|entries| entries.len());
	let connections = connections.ok();
	let network = state.get_network_type_string();
	if state.json_output {
		return output_json(
			state,
			&serde_json::json!({
				"network":network, "network_magic": version.protocol.network, "node":version.user_agent,
				"best_block_hash":best_hash,"block_count":block_count, "header_count":header_count,
				"mempool_transactions":mempool_count,"connections":connections,"application":application,
			}),
		);
	}
	println!("Network: {network}");
	println!("Node: {}", version.user_agent);
	println!("Best Block Hash: {best_hash:#x}");
	println!("Block Count: {block_count}");
	println!("Header Count: {header_count}");
	println!(
		"Mempool Transactions: {}",
		mempool_count.map_or_else(|| "Unavailable".into(), |n| n.to_string())
	);
	println!(
		"Connections: {}",
		connections.map_or_else(|| "Unavailable".into(), |n| n.to_string())
	);
	let settings = application.unwrap_or_default();
	for (label, value) in [
		("Save Invocations", settings.save_invocations),
		("Keep Only Latest State", settings.keep_only_latest_state),
		("Remove Untraceable Blocks", settings.remove_untraceable_blocks),
	] {
		println!(
			"{label}: {}",
			match value {
				Some(true) => "Yes",
				Some(false) => "No",
				None => "Not reported",
			}
		);
	}
	Ok(())
}

pub(super) async fn show_block(
	identifier: BlockId,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	if !state.json_output {
		print_info(&format!("Fetching block: {identifier}"));
	}
	let block = match identifier {
		BlockId::Hash(hash) => client.get_block(hash, true).await,
		BlockId::Index(index) => client.get_block_by_index(index, true).await,
	}
	.map_err(|e| CliError::Rpc(format!("Failed to get block {identifier}: {e}")))?;
	if state.json_output {
		return output_json(state, &block);
	}
	display_block(block)
}

pub(super) async fn show_header(
	identifier: BlockId,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	let header = match identifier {
		BlockId::Hash(hash) => client.get_block_header(hash).await,
		BlockId::Index(index) => client.get_block_header_by_index(index).await,
	}
	.map_err(|e| CliError::Rpc(format!("Failed to get header {identifier}: {e}")))?;
	output_json(state, &header)
}

pub(super) async fn show_raw_block(
	identifier: BlockId,
	header_only: bool,
	hex: bool,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	let raw = match (header_only, hex, identifier) {
		(true, true, _) => client.get_block_header_bytes(identifier).await.map(hex::encode),
		(false, true, _) => client.get_block_bytes(identifier).await.map(hex::encode),
		(true, false, BlockId::Hash(hash)) => client.get_raw_block_header(hash).await,
		(true, false, BlockId::Index(index)) => client.get_raw_block_header_by_index(index).await,
		(false, false, BlockId::Hash(hash)) => client.get_raw_block(hash).await,
		(false, false, BlockId::Index(index)) => client.get_raw_block_by_index(index).await,
	}
	.map_err(|e| CliError::Rpc(format!("Failed to fetch raw data for block {identifier}: {e}")))?;
	if state.json_output {
		return output_json(state, &raw);
	}
	println!("{raw}");
	Ok(())
}

pub(super) fn display_block(block: NeoBlock) -> Result<(), CliError> {
	// Display block information
	println!("Block Hash: {:#x}", block.hash);
	println!("Block Index: {}", block.index);
	println!("Block Time: {}", block.time);
	println!("Block Size: {}", block.size);
	println!("Transaction Count: {}", block.transactions.as_ref().map_or(0, |tx| tx.len()));
	println!("Merkle Root: {:#x}", block.merkle_root_hash);
	println!("Previous Block: {:#x}", block.prev_block_hash);
	println!("Next Consensus: {}", block.next_consensus);

	// Show transactions if there are any
	if let Some(transactions) = &block.transactions
		&& !transactions.is_empty()
	{
		println!("\nTransactions:");
		for (i, tx) in transactions.iter().enumerate() {
			println!("  {}. Hash: {:#x}", i + 1, tx.hash);
		}
	}

	print_success("Block information retrieved successfully");
	Ok(())
}

pub(super) async fn show_transaction(
	hash: String,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	if !state.json_output {
		print_info(&format!("Fetching transaction information for: {hash}"));
	}
	let rpc_client = state.get_rpc_client()?;

	let hash = parse_h256(&hash, "transaction hash")?;
	let tx = rpc_client
		.get_transaction(hash)
		.await
		.map_err(|e| CliError::Rpc(format!("Failed to retrieve transaction: {}", e)))?;

	let script = STANDARD
		.decode(&tx.script)
		.map_err(|error| CliError::Rpc(format!("Invalid Base64 transaction script: {error}")))?;
	if state.json_output {
		return output_json(state, &tx);
	}

	// Display transaction information
	println!("Transaction Hash: {:#x}", tx.hash);
	match tx.version {
		0 => println!("Transaction Type: Invocation"),
		v => println!("Transaction Type: Unknown (Version {v})"),
	}
	println!("Transaction Size: {}", tx.size);
	println!("Transaction Version: {}", tx.version);
	println!("Transaction Nonce: {}", tx.nonce);
	println!("Transaction Sender: {}", tx.sender);
	println!("Transaction System Fee: {}", tx.sys_fee);
	println!("Transaction Network Fee: {}", tx.net_fee);
	println!("Transaction Valid Until Block: {}", tx.valid_until_block);

	// Display signers
	println!("\nTransaction Signers ({}):", tx.signers.len());
	for (i, signer) in tx.signers.iter().enumerate() {
		println!("  {}. Account: {:#x}", i + 1, signer.account);
		println!("     Scopes: {:?}", signer.scope);
		if !signer.allowed_contracts.is_empty() {
			println!("     Allowed Contracts: {:?}", signer.allowed_contracts);
		}
		if !signer.allowed_groups.is_empty() {
			println!("     Allowed Groups: {:?}", signer.allowed_groups);
		}
	}

	// Show witnesses if any
	if !tx.witnesses.is_empty() {
		println!("\nWitnesses ({}):", tx.witnesses.len());
		for (i, witness) in tx.witnesses.iter().enumerate() {
			println!("  {}. Invocation Script: {}", i + 1, witness.invocation);
			println!("     Verification Script: {}", witness.verification);
		}
	}

	// Display script
	println!("\nTransaction Script: 0x{}", hex::encode(script));

	print_success("Transaction information retrieved successfully");
	Ok(())
}

pub(super) async fn show_transaction_height(
	hash: String,
	wait: Option<std::num::NonZeroU64>,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let tx_hash = parse_h256(&hash, "transaction hash")?;
	let height = match wait {
		Some(seconds) => {
			rpc_client
				.wait_for_transaction_inclusion(
					tx_hash,
					std::time::Duration::from_secs(seconds.get()),
				)
				.await?
		},
		None => rpc_client
			.get_transaction_height(tx_hash)
			.await
			.map_err(|e| CliError::Rpc(format!("Failed to get transaction height: {e}")))?,
	};
	println!("{height}");
	Ok(())
}

pub(super) async fn show_application_log(
	hash: String,
	block: bool,
	state: &crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let client = state.get_rpc_client()?;
	let log = if block {
		client.get_block_application_trace(parse_h256(&hash, "block hash")?).await
	} else {
		client.get_application_trace(parse_h256(&hash, "transaction hash")?).await
	}
	.map_err(|e| CliError::Rpc(format!("Failed to get application log: {e}")))?;
	output_json(state, &log)
}

pub(super) async fn show_mempool(
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let mempool = rpc_client
		.get_raw_mempool()
		.await
		.map_err(|e| CliError::Rpc(format!("Failed to get mempool: {}", e)))?;
	output_json(state, &mempool)
}

pub(super) fn transaction_bytes(input: &str) -> Result<Vec<u8>, CliError> {
	let hex = strip_hex_prefix(input);
	if hex.is_empty() {
		return Err(CliError::Input("Transaction hex cannot be empty".into()));
	}
	if hex.len() > 2 * neo3::neo_config::NeoConstants::MAX_TRANSACTION_SIZE as usize {
		return Err(CliError::Input("Transaction exceeds the size limit".into()));
	}
	hex::decode(hex).map_err(|e| CliError::Input(format!("Invalid transaction hex: {e}")))
}

pub(super) async fn calculate_network_fee(
	hex: String,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let fee = rpc_client
		.calculate_network_fee_bytes(&transaction_bytes(&hex)?)
		.await
		.map_err(|e| CliError::Rpc(format!("Failed to calculate network fee: {}", e)))?;
	output_json(state, &fee)
}

pub(super) async fn send_raw_transaction(
	hex: String,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	let rpc_client = state.get_rpc_client()?;
	let result = submit_raw_transaction(rpc_client, &hex).await?;
	output_json(state, &result)
}

pub(super) async fn submit_raw_transaction<P: neo3::neo_clients::JsonRpcProvider + 'static>(
	client: &neo3::neo_clients::RpcClient<P>,
	input: &str,
) -> Result<neo3::neo_protocol::RawTransaction, CliError> {
	let bytes = transaction_bytes(input)?;
	let mut tx = neo3::neo_builder::Transaction::<P>::from_bytes(&bytes)?;
	tx.network = Some(client);
	let hash = crate::commands::submit_transaction(&mut tx).await?;
	Ok(neo3::neo_protocol::RawTransaction::new(hash))
}

pub(super) async fn show_contract(
	hash: String,
	state: &mut crate::commands::wallet::CliState,
) -> Result<(), CliError> {
	if !state.json_output {
		print_info(&format!("Fetching contract information for: {hash}"));
	}
	let rpc_client = state.get_rpc_client()?;

	let contract_hash = parse_h160(&hash, "contract hash")?;

	let contract = rpc_client
		.get_contract_state(contract_hash)
		.await
		.map_err(|e| CliError::Rpc(format!("Failed to retrieve contract: {}", e)))?;

	if state.json_output {
		return output_json(state, &contract);
	}
	// Display contract information
	println!("Contract Hash: {}", contract.hash);
	println!("Contract ID: {}", contract.id);
	println!("Update Counter: {}", contract.update_counter);

	println!("\nManifest:");
	println!("  Name: {:?}", contract.manifest.name);
	println!("  Groups: {:?}", contract.manifest.groups);
	println!("  Features: {:?}", contract.manifest.features);
	println!("  Supported Standards: {:?}", contract.manifest.supported_standards);
	println!("  Trusts: {:?}", contract.manifest.trusts);

	let abi = &contract.manifest.abi;
	println!("\n  ABI Methods ({}):", abi.methods.len());
	for (i, method) in abi.methods.iter().enumerate() {
		println!("    {}. {} ({} parameters)", i + 1, method.name, method.parameters.len());
	}

	println!("\n  ABI Events ({}):", abi.events.len());
	for (i, event) in abi.events.iter().enumerate() {
		println!("    {}. {} ({} parameters)", i + 1, event.name, event.parameters.len());
	}

	println!("\nPermissions ({}):", contract.manifest.permissions.len());
	for (i, perm) in contract.manifest.permissions.iter().enumerate() {
		println!("    {}. {:?}", i + 1, perm);
	}

	print_success("Contract information retrieved successfully");
	Ok(())
}
