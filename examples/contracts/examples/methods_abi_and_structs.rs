//! Neo N3 Contract Methods, ABI and Structured Data Example
//!
//! This example demonstrates how to interact with Neo N3 smart contracts
//! using structured parameters, method calls, and ABI-based interactions.

use neo3::sdk::DecimalAmount;
use neo3::{
	neo_clients::{APITrait, HttpProvider, RpcClient},
	neo_types::{
		ContractParameter, ContractParameterExt, InvocationResult, ScriptHash, ScriptHashExtension,
		StackItem, StackValueExt,
	},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, str::FromStr};

/// Represents a Neo N3 contract ABI method definition
#[derive(Debug, Deserialize)]
struct ContractMethod {
	name: String,
	parameters: Vec<MethodParameter>,
	#[serde(rename = "returntype")]
	return_type: String,
	offset: u32,
	safe: bool,
}

/// Represents a method parameter in the contract ABI
#[derive(Debug, Deserialize)]
struct MethodParameter {
	name: String,
	#[serde(rename = "type")]
	param_type: String,
}

/// Represents structured data for contract calls
#[derive(Debug, Clone)]
struct TokenTransfer {
	from: String,
	to: String,
	amount: u64,
	data: Option<Vec<u8>>,
}

/// Represents a more complex struct for DeFi operations
#[derive(Debug, Clone)]
struct SwapOperation {
	token_in: String,
	token_out: String,
	amount_in: u64,
	min_amount_out: u64,
	deadline: u64,
	recipient: String,
}

/// Simulated contract ABI parser and interaction helper
struct ContractABI {
	contract_hash: ScriptHash,
	methods: BTreeMap<(String, usize), ContractMethod>,
}

impl ContractABI {
	fn from_manifest(
		contract_hash: ScriptHash,
		manifest: Value,
	) -> Result<Self, Box<dyn std::error::Error>> {
		#[derive(Deserialize)]
		struct Manifest {
			abi: Abi,
		}
		#[derive(Deserialize)]
		struct Abi {
			methods: Vec<ContractMethod>,
		}
		let manifest: Manifest = serde_json::from_value(manifest)?;
		let mut methods = BTreeMap::new();
		for method in manifest.abi.methods {
			if method.name.is_empty() {
				return Err("ABI method name is empty".into());
			}
			let key = (method.name.clone(), method.parameters.len());
			if methods.insert(key, method).is_some() {
				return Err("Duplicate ABI method with the same name and arity".into());
			}
		}
		Ok(Self { contract_hash, methods })
	}

	async fn call_method(
		&self,
		client: &RpcClient<HttpProvider>,
		method_name: &str,
		params: Vec<ContractParameter>,
	) -> Result<StackItem, Box<dyn std::error::Error>> {
		let method =
			self.methods.get(&(method_name.to_owned(), params.len())).ok_or_else(|| {
				format!("No ABI method {method_name} with {} arguments", params.len())
			})?;
		println!("   📞 Calling {} at offset {}", method.name, method.offset);
		let result = client
			.invoke_function(&self.contract_hash, method.name.clone(), params, None)
			.await?;
		Self::read_result(method_name, result)
	}

	fn read_result(
		method_name: &str,
		result: InvocationResult,
	) -> Result<StackItem, Box<dyn std::error::Error>> {
		if result.has_state_fault() {
			return Err(format!(
				"{method_name} failed with {:?}: {}",
				result.state,
				result.exception.as_deref().unwrap_or("no details")
			)
			.into());
		}
		let [value] = result.stack.as_slice() else {
			return Err(format!(
				"{method_name} returned {} stack items, expected one",
				result.stack.len()
			)
			.into());
		};
		Ok(value.clone())
	}

	/// Convert a TokenTransfer struct to contract parameters
	fn token_transfer_to_params(
		&self,
		transfer: &TokenTransfer,
	) -> Result<Vec<ContractParameter>, Box<dyn std::error::Error>> {
		let from_hash = ScriptHash::from_address(&transfer.from)?;
		let to_hash = ScriptHash::from_address(&transfer.to)?;

		Ok(vec![
			ContractParameter::h160(&from_hash),
			ContractParameter::h160(&to_hash),
			ContractParameter::integer(transfer.amount.into()),
			match &transfer.data {
				Some(data) => ContractParameter::byte_array(data.clone()),
				None => ContractParameter::any(),
			},
		])
	}

	/// Convert a SwapOperation struct to contract parameters
	fn swap_operation_to_params(
		&self,
		swap: &SwapOperation,
	) -> Result<Vec<ContractParameter>, Box<dyn std::error::Error>> {
		let token_in_hash = ScriptHash::from_str(&swap.token_in)?;
		let token_out_hash = ScriptHash::from_str(&swap.token_out)?;
		let recipient_hash = ScriptHash::from_address(&swap.recipient)?;

		Ok(vec![
			ContractParameter::h160(&token_in_hash),
			ContractParameter::h160(&token_out_hash),
			ContractParameter::integer(swap.amount_in.into()),
			ContractParameter::integer(swap.min_amount_out.into()),
			ContractParameter::integer(swap.deadline.into()),
			ContractParameter::h160(&recipient_hash),
		])
	}
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	println!("📋 Neo N3 Contract Methods, ABI and Structured Data Example");
	println!("==========================================================");

	// Only read the network when an RPC endpoint was explicitly supplied.
	let client = std::env::var("NEO_RPC_URL")
		.ok()
		.map(|url| HttpProvider::new(url.as_str()).map(RpcClient::new))
		.transpose()?;
	if let Some(client) = &client {
		println!("1️⃣ Block count {}", client.get_block_count().await?);
	} else {
		println!("1️⃣ Offline mode. Set NEO_RPC_URL to query GAS on a node.");
	}

	// 2. Set up contract ABI for GAS token (NEP-17)
	println!("\n2️⃣ Setting up contract ABI...");
	let gas_hash = ScriptHash::from_str("d2a4cff31913016155e38e474a2c06d08be276cf")?;

	// Simulate loading ABI from contract manifest
	let gas_manifest = json!({
		"abi": {
			"methods": [
				{
					"name": "symbol",
					"parameters": [],
					"returntype": "String",
					"offset": 0,
					"safe": true
				},
				{
					"name": "decimals",
					"parameters": [],
					"returntype": "Integer",
					"offset": 7,
					"safe": true
				},
				{
					"name": "totalSupply",
					"parameters": [],
					"returntype": "Integer",
					"offset": 14,
					"safe": true
				},
				{
					"name": "balanceOf",
					"parameters": [
						{
							"name": "account",
							"type": "Hash160"
						}
					],
					"returntype": "Integer",
					"offset": 21,
					"safe": true
				},
				{
					"name": "transfer",
					"parameters": [
						{
							"name": "from",
							"type": "Hash160"
						},
						{
							"name": "to",
							"type": "Hash160"
						},
						{
							"name": "amount",
							"type": "Integer"
						},
						{
							"name": "data",
							"type": "Any"
						}
					],
					"returntype": "Boolean",
					"offset": 28,
					"safe": false
				}
			]
		}
	});

	let gas_contract = ContractABI::from_manifest(gas_hash, gas_manifest)?;
	println!("   ✅ Loaded {} methods from ABI", gas_contract.methods.len());

	if let Some(client) = &client {
		println!("\n3️⃣ Calling contract methods with ABI...");
		let symbol = gas_contract.call_method(client, "symbol", vec![]).await?;
		println!("   Token symbol {}", symbol.as_string().ok_or("Invalid symbol")?);
		let decimals = gas_contract.call_method(client, "decimals", vec![]).await?;
		if decimals.as_int() != Some(8) {
			return Err("Unexpected GAS decimal scale".into());
		}
		let supply = gas_contract.call_method(client, "totalSupply", vec![]).await?;
		println!(
			"   Total supply {} GAS",
			format_gas(supply.as_int().ok_or("Invalid GAS supply")?)?
		);
	}

	// 4. Demonstrate structured data usage
	println!("\n4️⃣ Working with structured data...");

	// Create a TokenTransfer struct
	let transfer = TokenTransfer {
		from: "NPvKVTGZapmFWABLsyvfreuqn73jCjJtN1".to_string(),
		to: "NbTiM6h8r99kpRtb428XcsUk1TzKed2gTc".to_string(),
		amount: 1_00000000, // 1 GAS
		data: Some(b"Hello Neo!".to_vec()),
	};

	println!("   📤 Transfer struct:");
	println!("       From: {}", transfer.from);
	println!("       To: {}", transfer.to);
	println!("       Amount: {} GAS", format_gas(transfer.amount)?);
	println!("       Data: {:?}", transfer.data);

	// Convert struct to contract parameters
	let transfer_params = gas_contract.token_transfer_to_params(&transfer)?;
	println!("   ✅ Converted to {} contract parameters", transfer_params.len());

	// 5. Demonstrate complex struct usage
	println!("\n5️⃣ Complex structured data example...");

	let swap = SwapOperation {
		token_in: "d2a4cff31913016155e38e474a2c06d08be276cf".to_string(), // GAS
		token_out: "ef4073a0f2b305a38ec4050e4d3d28bc40ea63f5".to_string(), // NEO
		amount_in: 10_00000000,                                           // 10 GAS
		min_amount_out: 1,                                                // 1 NEO minimum
		deadline: 1700000000,                                             // Unix timestamp
		recipient: "NPvKVTGZapmFWABLsyvfreuqn73jCjJtN1".to_string(),
	};

	println!("   🔄 Swap operation struct:");
	println!("       Token In: 0x{}", swap.token_in);
	println!("       Token Out: 0x{}", swap.token_out);
	println!("       Amount In: {} GAS", format_gas(swap.amount_in)?);
	println!("       Min Amount Out: {} NEO", swap.min_amount_out);
	println!("       Deadline: {}", swap.deadline);
	println!("       Recipient: {}", swap.recipient);

	let swap_params = gas_contract.swap_operation_to_params(&swap)?;
	println!("   ✅ Converted to {} contract parameters", swap_params.len());

	// 6. Demonstrate parameter type handling
	println!("\n6️⃣ Parameter type demonstrations...");

	println!("   🔢 Integer parameter:");
	let int_param = ContractParameter::integer(42i64.into());
	println!("       Value: {int_param:?}");

	println!("   📝 String parameter:");
	let string_param = ContractParameter::string("Hello Neo N3!".to_string());
	println!("       Value: {string_param:?}");

	println!("   🔗 Hash160 parameter:");
	let address = "NPvKVTGZapmFWABLsyvfreuqn73jCjJtN1";
	let hash_param = ContractParameter::h160(&ScriptHash::from_address(address)?);
	println!("       Address: {address}");
	println!("       Hash: {hash_param:?}");

	println!("   📦 Array parameter:");
	let array_param = ContractParameter::array(vec![
		ContractParameter::integer(1i64.into()),
		ContractParameter::integer(2i64.into()),
		ContractParameter::integer(3i64.into()),
	]);
	println!("       Value: {array_param:?}");

	println!("   🗂️ Map parameter:");
	let map = vec![
		(ContractParameter::string("key1".to_string()), ContractParameter::integer(100i64.into())),
		(
			ContractParameter::string("key2".to_string()),
			ContractParameter::string("value2".to_string()),
		),
	];
	let map_param = ContractParameter::map(map);
	println!("       Value: {map_param:?}");

	// 7. Method signature analysis
	println!("\n7️⃣ Method signature analysis...");
	for ((name, _), method) in &gas_contract.methods {
		println!("   📋 Method: {name}");
		println!("       Parameters: {}", method.parameters.len());
		for param in &method.parameters {
			println!("         • {} ({})", param.name, param.param_type);
		}
		println!("       Returns: {}", method.return_type);
		println!("       Safe: {}", method.safe);
		println!();
	}

	if let Some(client) = &client {
		let balance = gas_contract.call_method(client, "balanceOf", vec![hash_param]).await?;
		println!(
			"8️⃣ Balance for {address} is {} GAS",
			format_gas(balance.as_int().ok_or("Invalid GAS balance")?)?
		);
	}

	println!("\n✅ Contract methods, ABI and structured data example completed!");
	println!("💡 This demonstrates how to work with complex contract interactions");
	println!("   using structured data and ABI-based method calls in Neo N3");

	Ok(())
}

fn format_gas(units: impl ToString) -> Result<DecimalAmount, Box<dyn std::error::Error>> {
	Ok(DecimalAmount::try_from_raw(units.to_string(), 8)?)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn rejects_incomplete_manifest_and_conflicting_signatures() {
		let parse = |manifest| ContractABI::from_manifest(ScriptHash::zero(), manifest);
		assert!(parse(json!({})).is_err());
		let row =
			json!({"name":"test","parameters":[],"returntype":"Integer","offset":1,"safe":true});
		assert!(parse(json!({"abi":{"methods":[row,row]}})).is_err());
		let mut other = row.clone();
		other["parameters"] = json!([{"name":"x","type":"Integer"}]);
		assert_eq!(parse(json!({"abi":{"methods":[row,other]}})).unwrap().methods.len(), 2);
	}

	#[test]
	fn distinguishes_faults_from_missing_results() {
		let decode = |state: &str, stack| {
			let result = serde_json::from_value(json!({"state":state,"stack":stack})).unwrap();
			ContractABI::read_result("symbol", result)
		};
		assert!(decode("HALT", json!([])).unwrap_err().to_string().contains("0 stack items"));
		assert!(
			decode("FAULT", json!([{"type":"Integer","value":"1"}]))
				.unwrap_err()
				.to_string()
				.contains("failed")
		);
	}

	#[test]
	fn amounts_above_i64_max_remain_positive() {
		let abi =
			ContractABI::from_manifest(ScriptHash::zero(), json!({"abi":{"methods":[]}})).unwrap();
		let transfer = TokenTransfer {
			from: "NPvKVTGZapmFWABLsyvfreuqn73jCjJtN1".into(),
			to: "NbTiM6h8r99kpRtb428XcsUk1TzKed2gTc".into(),
			amount: u64::MAX,
			data: None,
		};
		let params = abi.token_transfer_to_params(&transfer).unwrap();
		assert_eq!(params[2], ContractParameter::integer(u64::MAX.into()));
		assert_eq!(format_gas(u64::MAX).unwrap().raw_u64(), Some(u64::MAX));
	}
}
