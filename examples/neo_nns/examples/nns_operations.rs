//! Read public NeoNS records. This example never signs or broadcasts a transaction.
use neo3::{
	neo_clients::{HttpProvider, RpcClient},
	neo_contract::{ContractError, NeoNameService},
	neo_types::{NNSName, RecordType, ScriptHash},
};
use std::{env, error::Error, str::FromStr};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
	let mut args = env::args().skip(1);
	let (Some(endpoint), Some(name), Some(resolver), None) =
		(args.next(), args.next(), args.next(), args.next())
	else {
		return Err("Usage: nns_operations <RPC_URL> <second-level-domain> <resolver-hash>".into());
	};
	NNSName::validate(&name, false)?;
	let resolver = ScriptHash::from_str(&resolver)?;
	let client = RpcClient::new(HttpProvider::new(endpoint.as_str())?).with_nns_resolver(resolver);
	let nns = NeoNameService::new(Some(&client))?;

	let quote = nns.get_registration_quote(&name).await?;
	if quote.requires_committee() {
		println!("Registration of {name} requires committee approval. Ownership is unknown.");
		return Ok(());
	}
	println!("Annual registration price in GAS base units: {}", quote.price);
	let roots = nns.get_roots_unwrapped(8).await?;
	println!("Up to eight roots: {roots:?}");
	if quote.available {
		println!("{name} is available");
		return Ok(());
	}

	let registration = nns.get_registration(&name).await?;
	println!("Owner: {:#x}", registration.owner);
	println!(
		"{} expires at {} (contract timestamp)",
		registration.state.name, registration.state.expiration
	);
	for kind in [RecordType::TXT, RecordType::A, RecordType::AAAA, RecordType::CNAME] {
		match nns.resolve(&name, kind).await {
			Ok(Some(value)) => println!("Resolved {kind}: {value:?}"),
			Ok(None) => println!("No {kind} record"),
			// A CNAME target can fail independently of the other record types.
			Err(ContractError::InvocationFailed(reason)) => {
				eprintln!("Could not resolve {kind} for {name}: {reason:?}")
			},
			Err(error) => return Err(error.into()),
		}
	}

	// A bounded in-VM read also works when RPC sessions are disabled.
	let records = match nns.get_all_records_up_to(&name, 16, 8).await {
		Err(ContractError::IteratorTruncated) => nns.get_all_records_unwrapped(&name, 16).await?,
		result => result?,
	};
	for record in records {
		println!("Stored {} {} {:?}", record.name, record.record_type, record.data);
	}
	Ok(())
}
