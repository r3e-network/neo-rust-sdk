use neo3::{
	neo_builder::{AccountSigner, checked_valid_until_block},
	neo_clients::{APITrait, HttpProvider, RpcClient},
	neo_contract::{ContractManagement, SmartContractTrait},
	neo_protocol::{Account, AccountTrait},
	neo_types::{ContractManifest, NefFile, NefFileExt, ScriptHash},
};
use std::{env, error::Error};

const NEF: &[u8] =
	include_bytes!("../../../test_resources/responses/contract/contracts/TestContract.nef");
const MANIFEST: &str =
	include_str!("../../../test_resources/responses/contract/contracts/TestContract.manifest.json");

fn deployment_hash(sender: ScriptHash, nef: &NefFile) -> Result<ScriptHash, Box<dyn Error>> {
	let manifest = ContractManifest::from_json_str(MANIFEST)?;
	Ok(ContractManagement::<HttpProvider>::calc_contract_hash(
		sender,
		nef.checksum,
		&manifest.name,
	)?)
}

/// Prepare and simulate a TestNet deployment without signing or broadcasting.
/// Provide a public NEO_DEPLOYER_ADDRESS or use the existing NEO_WIF setting.
#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
	let sender = match env::var("NEO_DEPLOYER_ADDRESS") {
		Ok(address) => {
			use neo3::neo_types::ScriptHashExtension;
			ScriptHash::from_address(&address)?
		},
		Err(env::VarError::NotPresent) => {
			Account::from_wif(&env::var("NEO_WIF")?)?.get_script_hash()
		},
		Err(error) => return Err(error.into()),
	};
	let nef = NefFile::from_bytes(NEF)?;
	let expected = deployment_hash(sender, &nef)?;
	println!("Expected contract hash: {expected:#x}");

	let client = RpcClient::new(HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?);
	let management = ContractManagement::new(Some(&client));
	let expiry = checked_valid_until_block(
		client.get_block_count().await?,
		client.max_valid_until_block_increment().min(1000),
	)?;
	let signer = AccountSigner::called_by_entry_hash160(sender)?;
	let builder = management
		.deploy(&nef, MANIFEST.as_bytes(), None)
		.await?
		.set_signers(vec![signer.into()])?
		.valid_until_block(expiry)?;
	let script = builder.script().as_deref().ok_or("Missing deployment script")?;
	let simulation = client.invoke_script_bytes(script, builder.signers()).await?;
	if simulation.has_state_fault() {
		return Err(format!(
			"Deployment simulation failed: {:?} {:?}",
			simulation.state, simulation.exception
		)
		.into());
	}
	println!("Simulation succeeded. Transaction valid until block {expiry}.");
	println!("GAS consumed in base units: {}", simulation.gas_consumed);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::str::FromStr;

	#[test]
	fn fixture_hash_uses_sender_checksum_and_manifest_name() {
		let sender = ScriptHash::from_str("131211100f0e0d0c0b0a09080706050403020100").unwrap();
		let nef = NefFile::from_bytes(NEF).unwrap();
		assert_eq!(nef.checksum, 0xa0390f76);
		// Hash160 of ABORT, the wire-order sender, PUSHINT64 checksum and "TestContract".
		let expected = ScriptHash::from_str("5a5df5ea7af09045aac2b679821b8cc2ae25606b").unwrap();
		assert_eq!(deployment_hash(sender, &nef).unwrap(), expected);
	}
}
