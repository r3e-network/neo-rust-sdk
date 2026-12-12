//! Read a persisted transaction and all its executions. Defaults to TestNet.
//! Supply the transaction ID as an argument or set TX_HASH. Set NEO_RPC_URL
//! to read from a different node. No wallet is required.
use eyre::{Result, WrapErr, ensure, eyre};
use neo3::{
	neo_clients::APITrait,
	neo_protocol::ApplicationTrace,
	sdk::{Neo, TxHash},
};
use std::{
	env,
	io::{self, Write},
};

fn parse_hash(text: &str) -> Result<TxHash> {
	let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
	let mut hash = TxHash::zero();
	ensure!(digits.len() == 64, "Expected a 32-byte hexadecimal transaction hash");
	hex::decode_to_slice(digits, hash.as_bytes_mut()).wrap_err("Invalid transaction hash")?;
	Ok(hash)
}

fn write_trace(mut out: impl Write, trace: &ApplicationTrace) -> Result<()> {
	ensure!(
		!trace.executions.is_empty(),
		"The node has not indexed any executions for this transaction"
	);
	for (index, exec) in trace.executions.iter().enumerate() {
		writeln!(
			out,
			"Execution {index}  {:?}  gasconsumed (RPC units) {}  {} notifications",
			exec.vm_state,
			exec.gas_consumed,
			exec.notifications.len()
		)?;
		if let Some(error) = &exec.exception_message {
			writeln!(out, "  Exception {error}")?;
		}
		if let Some(item) = exec.stack.first() {
			writeln!(out, "  First stack item {item:?}")?;
		}
		match exec.invocations.as_deref() {
			None => writeln!(out, "  Contract calls unavailable")?,
			Some([]) => writeln!(out, "  No recorded contract calls")?,
			Some(calls) => {
				for call in calls {
					let availability = if call.truncated {
						"truncated"
					} else if call.arguments.is_some() {
						"available"
					} else {
						"unavailable"
					};
					writeln!(
						out,
						"  {:#x}  {}  {} arguments ({availability})",
						call.hash, call.method, call.arguments_count
					)?;
				}
			},
		}
	}
	Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
	let mut args = env::args_os().skip(1);
	let text = args.next().or_else(|| env::var_os("TX_HASH")).ok_or_else(|| {
		eyre!(
			"Pass a transaction hash or set TX_HASH. Set NEO_RPC_URL for networks other than TestNet."
		)
	})?;
	ensure!(args.next().is_none(), "Pass a single transaction hash");
	let hash =
		parse_hash(text.to_str().ok_or_else(|| eyre!("Expected a hexadecimal transaction hash"))?)?;
	let neo = Neo::from_env().await?;
	let client = neo.client();
	let (tx, trace) =
		tokio::try_join!(client.get_transaction(hash), client.get_application_trace(hash))
			.wrap_err(
				"Could not read the transaction and its log. Check the network and transaction ID",
			)?;
	let mut out = io::BufWriter::new(io::stdout().lock());
	writeln!(out, "Transaction {hash:#x}")?;
	writeln!(out, "Sender {:?}", tx.sender)?;
	writeln!(out, "System fee {}  Network fee {} (RPC units)", tx.sys_fee, tx.net_fee)?;
	writeln!(
		out,
		"Valid until block {}  Attributes {}",
		tx.valid_until_block,
		tx.attributes.len()
	)?;
	write_trace(&mut out, &trace)?;
	out.flush()?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn only_full_hashes_are_accepted() {
		let hash = "ab".repeat(32);
		for prefix in ["", "0x", "0X"] {
			assert_eq!(parse_hash(&format!("{prefix}{hash}")).unwrap(), TxHash::repeat_byte(0xab));
		}
		for bad in ["", "0x01", &"aa".repeat(33), &"gg".repeat(32), &format!("0x0x{hash}")] {
			assert!(parse_hash(bad).is_err());
		}
	}

	#[test]
	fn report_empty_and_faulted_logs_without_skipping_later_executions() {
		let log = |executions| {
			serde_json::from_value::<ApplicationTrace>(
				json!({"txid":TxHash::zero(),"executions":executions}),
			)
			.unwrap()
		};
		let mut out = Vec::new();
		assert!(write_trace(&mut out, &log(json!([]))).is_err());
		assert!(out.is_empty());
		let trace = log(json!([
			{"trigger":"Application","vmstate":"HALT","gasconsumed":"0"},
			{"trigger":"Application","vmstate":"FAULT","gasconsumed":"12","exception":"assertion failed",
			"invocations":[{"hash":"ab".repeat(20),"method":"transfer","argumentscount":4,"truncated":true}]}
		]));
		write_trace(&mut out, &trace).unwrap();
		let report = String::from_utf8(out).unwrap();
		for expected in [
			"Execution 0",
			"Contract calls unavailable",
			"Execution 1",
			"assertion failed",
			"4 arguments (truncated)",
		] {
			assert!(report.contains(expected), "{report}");
		}
	}
}
