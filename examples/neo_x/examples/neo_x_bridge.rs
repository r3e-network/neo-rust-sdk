//! Prepare a v3 GAS deposit locally. Optionally read the active N3 bridge
//! from the first endpoint, or the Neo X withdrawal config with --neox URL.
//! The latter uses the explicitly configured NEOX_BRIDGE_EVM_ADDRESS.
//! This example never signs or broadcasts a transaction.
use neo3::{
	neo_clients::{APITrait, HttpProvider, RpcClient},
	neo_contract::SmartContractTrait,
	neo_protocol::Account,
	neo_types::ScriptHash,
	neo_x::{NeoXBridgeContract, NeoXBridgeContractEVM, NeoXProvider},
	sdk::DecimalAmount,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	let mut args = std::env::args().skip(1);
	if let Some(endpoint) = args.next() {
		if endpoint == "--neox" {
			let url = args.next().ok_or("Provide the Neo X RPC URL after --neox")?;
			let provider = NeoXProvider::<HttpProvider>::new(&url, None);
			let bridge = NeoXBridgeContractEVM::default_bridge(
				provider.evm_provider().ok_or("Invalid EVM endpoint")?,
			)?;
			let config = bridge.native_config().await?;
			let fee = DecimalAmount::try_from_raw(config.fee.to_string(), 18)?;
			let minimum = DecimalAmount::try_from_raw(config.minAmount.to_string(), 18)?;
			let maximum = DecimalAmount::try_from_raw(config.maxAmount.to_string(), 18)?;
			println!(
				"Neo X bridge at {:#x} on chain {}",
				bridge.address(),
				provider.chain_id().await?
			);
			println!("Withdrawal fee is {fee} GAS. Net limits are {minimum} to {maximum} GAS.");
			return Ok(());
		}
		let client = RpcClient::new(HttpProvider::new(endpoint.as_str())?);
		let magic = client.get_node_version().await?.protocol.network;
		let bridge = NeoXBridgeContract::for_network(magic, Some(&client))?;
		let state = client.get_contract_state(bridge.script_hash()).await?;
		let fee = bridge.native_deposit_fee().await?;
		println!("{} at {:#x} on network {magic}", state.manifest.name, bridge.script_hash());
		println!("Current deposit fee is {} GAS", DecimalAmount::try_from_raw(fee.to_string(), 8)?);
	}

	// Fixed test inputs for inspecting the script, independent of any live quote.
	let bridge = NeoXBridgeContract::<HttpProvider>::new(None)?;
	let sender = Account::from(ScriptHash::repeat_byte(0x11));
	let destination = ScriptHash::repeat_byte(0x22);
	let net = 100_000_000;
	let fee_cap = 1_000_000;
	let deposit = bridge.deposit_native(destination, net, fee_cap, &sender).await?;
	let script = deposit.script().as_ref().ok_or("Missing deposit script")?;
	println!(
		"Offline N3 deposit for {destination:#x} uses {} script bytes and {} signer",
		script.len(),
		deposit.signers().len()
	);
	println!("No transaction was signed or sent.");
	Ok(())
}
