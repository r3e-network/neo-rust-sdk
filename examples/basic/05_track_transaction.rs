//! Find a submitted transaction by its public ID without a wallet or ApplicationLogs.

use neo3::sdk::{Neo, TxHash};
use std::{error::Error, process::ExitCode, time::Duration};

#[tokio::main]
async fn main() -> ExitCode {
	match run().await {
		Ok(()) => ExitCode::SUCCESS,
		Err(err) => {
			eprintln!("Could not verify transaction inclusion ({err})");
			ExitCode::FAILURE
		},
	}
}

async fn run() -> Result<(), Box<dyn Error>> {
	let mut args = std::env::args().skip(1);
	let (Some(id), None) = (args.next(), args.next()) else {
		return Err(
			"Pass one transaction hash. Set NEO_RPC_URL for a network other than TestNet.".into()
		);
	};
	let hash = id
		.parse::<TxHash>()
		.map_err(|_| "Expected a 32-byte hexadecimal transaction hash")?;
	let neo = Neo::from_env().await?;
	let version = neo.client().get_node_version().await?;
	println!("Checking {hash:#x} on network {}", version.protocol.network);
	let height = neo.wait_for_inclusion(hash, Duration::from_secs(60)).await?;
	println!("Included in block {height}. Check the application log for execution results.");
	Ok(())
}
