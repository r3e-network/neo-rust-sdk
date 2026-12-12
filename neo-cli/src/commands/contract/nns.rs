use super::{IteratorOptions, account_hash, contract_read_error, parse_h160};
use crate::{
	commands::{format_gas_units, output_json, wallet::CliState},
	errors::CliError,
};
use clap::{Args, Subcommand};
use neo3::{
	neo_builder::AccountSigner,
	neo_contract::{NameServiceChange, NeoNameService},
	neo_types::{RecordType, ScriptHashExtension},
};
use serde_json::json;

#[derive(Args, Debug)]
pub struct NnsArgs {
	/// NeoNS contract script hash on the selected network
	#[arg(long)]
	resolver: String,

	#[command(subcommand)]
	query: Query,
}

#[derive(Subcommand, Debug)]
enum Query {
	/// Simulate changes without opening a wallet or submitting a transaction
	Preview {
		/// CalledByEntry signer address or hash. Repeat in transaction order
		#[arg(long, required = true)]
		account: Vec<String>,
		#[command(subcommand)]
		change: Change,
	},
	/// Check public availability, annual price and committee restrictions
	Quote { name: String },
	/// Inspect an active registration, including owner and expiration
	Registration { name: String },
	/// Resolve a record, following CNAMEs by default
	Resolve {
		name: String,
		/// Record type (A, AAAA, CNAME or TXT)
		#[arg(long="type",default_value="TXT",value_parser=parse_kind)]
		kind: RecordType,
		/// Read the stored record without following CNAMEs
		#[arg(long)]
		direct: bool,
	},
	/// Resolve a TXT record and validate its N3 address
	Address { name: String },
	/// List records under a second-level domain
	Records {
		name: String,
		#[command(flatten)]
		paging: IteratorOptions,
	},
	/// List supported root labels
	Roots(IteratorOptions),
}

#[derive(Subcommand, Debug)]
enum Change {
	/// Register the name with the specified owner
	Register {
		name: String,
		#[arg(long)]
		owner: String,
	},
	/// Extend an active registration
	Renew {
		name: String,
		#[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(1..=10))]
		years: u32,
	},
	/// Assign an administrator with both the owner and administrator as signers
	SetAdmin {
		name: String,
		#[arg(long)]
		admin: String,
	},
	/// Remove the administrator with the owner's authorization
	ClearAdmin { name: String },
	/// Store a record under a domain or subdomain
	SetRecord {
		name: String,
		#[arg(long="type",value_parser=parse_kind)]
		kind: RecordType,
		#[arg(long)]
		data: String,
	},
	/// Delete one record without following aliases
	DeleteRecord {
		name: String,
		#[arg(long="type",value_parser=parse_kind)]
		kind: RecordType,
	},
	/// Replace the entire price schedule with committee authorization
	SetPrice {
		/// Comma-separated GAS prices starting with the default, then by label length.
		/// Use "restricted" to require committee approval for a specific length
		#[arg(long,required=true,value_delimiter=',',value_parser=parse_price)]
		prices: Vec<i64>,
	},
	/// Propose adding a root label with committee authorization
	AddRoot { root: String },
}

impl Change {
	fn operation(&self) -> Result<NameServiceChange<'_>, CliError> {
		Ok(match self {
			Self::Register { name, owner } => {
				NameServiceChange::Register { name, owner: account_hash(owner)? }
			},
			Self::Renew { name, years } => NameServiceChange::Renew { name, years: *years },
			Self::SetAdmin { name, admin } => {
				NameServiceChange::SetAdmin { name, admin: Some(account_hash(admin)?) }
			},
			Self::ClearAdmin { name } => NameServiceChange::SetAdmin { name, admin: None },
			Self::SetRecord { name, kind, data } => {
				NameServiceChange::SetRecord { name, record_type: *kind, data }
			},
			Self::DeleteRecord { name, kind } => {
				NameServiceChange::DeleteRecord { name, record_type: *kind }
			},
			Self::SetPrice { prices } => NameServiceChange::SetPrice(prices),
			Self::AddRoot { root } => NameServiceChange::AddRoot(root),
		})
	}
}

fn parse_price(text: &str) -> Result<i64, String> {
	if text.eq_ignore_ascii_case("restricted") {
		return Ok(-1);
	}
	neo3::sdk::DecimalAmount::parse(text, 8)
		.map_err(|e| format!("Invalid NeoNS price in GAS: {e}"))?
		.raw()
		.parse()
		.map_err(|_| "NeoNS price exceeds the integer range".into())
}

fn parse_kind(text: &str) -> Result<RecordType, String> {
	text.to_ascii_uppercase()
		.parse()
		.map_err(|_| "Expected A, AAAA, CNAME or TXT".into())
}

pub(super) async fn run(state: &CliState, args: NnsArgs) -> Result<(), CliError> {
	let hash = parse_h160(&args.resolver, "NeoNS resolver hash")?;
	let nns = NeoNameService::with_script_hash(hash, Some(state.checked_rpc_client().await?));
	match args.query {
		Query::Preview { account, change } => {
			let operation = change.operation()?;
			let mut signers = Vec::with_capacity(account.len());
			for signer in account {
				signers
					.push(AccountSigner::called_by_entry_hash160(account_hash(&signer)?)?.into());
			}
			let preview =
				nns.preview_change(operation, &signers).await.map_err(contract_read_error)?;
			let gas = format_gas_units(preview.gas_consumed)?;
			if state.json_output {
				return output_json(
					state,
					&json!({
						"simulated":true,"resolver":hash,"gas_consumed":gas,
						"script_hex":hex::encode(&preview.script),"expiration":preview.expiration
					}),
				);
			}
			println!("Simulation succeeded. No transaction signed or submitted.");
			println!("Execution cost: {gas} GAS");
			if let Some(expiration) = preview.expiration {
				println!("New expiration (raw): {expiration}");
			}
		},
		Query::Quote { name } => {
			let quote = nns.get_registration_quote(&name).await.map_err(contract_read_error)?;
			let units = (!quote.requires_committee()).then(|| quote.price.to_string());
			let gas = units.as_ref().map(format_gas_units).transpose()?;
			if state.json_output {
				return output_json(
					state,
					&json!({
						"name":name,"available":quote.available,"requires_committee":quote.requires_committee(),
						"annual_base_units":units,"annual_gas":gas
					}),
				);
			}
			println!("Public registration available for {name}: {}", quote.available);
			if let Some(price) = gas {
				println!("Annual price: {price} GAS");
			} else {
				println!("Committee approval required. Ownership is unknown.");
			}
		},
		Query::Registration { name } => {
			let registration = nns.get_registration(&name).await.map_err(contract_read_error)?;
			let owner = registration.owner;
			let details = registration.state;
			if state.json_output {
				return output_json(
					state,
					&json!({
						"name":name,"owner":owner,"owner_address":owner.to_address(),
						"expiration":details.expiration,"admin":details.admin
					}),
				);
			}
			println!("Name: {name}");
			println!("Owner: {} ({owner:#x})", owner.to_address());
			println!("Expiration (raw): {}", details.expiration);
			match details.admin {
				Some(admin) => println!("Administrator: {} ({admin:#x})", admin.to_address()),
				None => println!("No administrator"),
			}
		},
		Query::Resolve { name, kind, direct } => {
			let value = if direct {
				nns.get_record(&name, kind).await
			} else {
				nns.resolve(&name, kind).await
			}
			.map_err(contract_read_error)?;
			if state.json_output {
				return output_json(
					state,
					&json!({"name":name,"record_type":kind,"direct":direct,"data":value}),
				);
			}
			match value {
				Some(text) => println!("{name} {kind} {text:?}"),
				None => println!("No {kind} record for {name}"),
			}
		},
		Query::Address { name } => {
			let recipient = nns.resolve_address(&name).await.map_err(contract_read_error)?;
			if state.json_output {
				return output_json(
					state,
					&json!({"name":name,"address":recipient.to_address(),"script_hash":recipient}),
				);
			}
			println!("{name} resolves to {} ({recipient:#x})", recipient.to_address());
		},
		Query::Records { name, paging } => {
			let limit = paging.limit as usize;
			let rows = if paging.expand {
				nns.get_all_records_unwrapped(&name, limit).await
			} else {
				nns.get_all_records_up_to(&name, limit, paging.batch_size as usize).await
			}
			.map_err(contract_read_error)?;
			if state.json_output {
				return output_json(state, &rows);
			}
			println!("Name\tType\tData");
			for row in &rows {
				println!("{}\t{}\t{:?}", row.name, row.record_type, row.data);
			}
			if rows.len() == limit {
				println!("Limit reached. Increase --limit to request more records.");
			}
		},
		Query::Roots(paging) => {
			let limit = paging.limit as usize;
			let roots = if paging.expand {
				nns.get_roots_unwrapped(limit).await
			} else {
				nns.get_roots_up_to(limit, paging.batch_size as usize).await
			}
			.map_err(contract_read_error)?;
			if state.json_output {
				return output_json(state, &roots);
			}
			println!("Root labels ({})", roots.len());
			for root in &roots {
				println!("{root}");
			}
			if roots.len() == limit {
				println!("Limit reached. Increase --limit to request more roots.");
			}
		},
	}
	Ok(())
}
