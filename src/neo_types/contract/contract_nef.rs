use crate::{ContractMethodToken, TypeError};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

#[derive(Serialize, Deserialize, Default, Hash, Clone, Debug, PartialEq)]
pub struct ContractNef {
	#[serde(default)]
	pub magic: i32,
	#[serde(default)]
	pub compiler: String,
	#[serde(default)]
	pub source: String,
	#[serde(
		default,
		serialize_with = "serialize_method_tokens",
		deserialize_with = "deserialize_method_tokens"
	)]
	pub tokens: Vec<ContractMethodToken>,
	#[serde(default)]
	pub script: String,
	#[serde(default)]
	pub checksum: i64,
}

/// Serializes method tokens with the C# RPC wire form (`MethodToken.ToJson`:
/// `"0x"`-prefixed hash, `paramcount`, `hasreturnvalue` and the numeric
/// `callflags`), delegating to the canonical `MethodToken` JSON pair.
fn serialize_method_tokens<S: Serializer>(
	tokens: &[ContractMethodToken],
	serializer: S,
) -> Result<S::Ok, S::Error> {
	let json: Vec<Value> = tokens.iter().map(|token| token.to_json()).collect();
	serde_json::Value::Array(json).serialize(serializer)
}

/// Deserializes method tokens from the C# RPC wire form, delegating to the
/// canonical `MethodToken::from_json` (accepts numeric strings and named
/// call flags like the C# JSON.NET mapping).
fn deserialize_method_tokens<'de, D: Deserializer<'de>>(
	deserializer: D,
) -> Result<Vec<ContractMethodToken>, D::Error> {
	let json = Vec::<Value>::deserialize(deserializer)?;
	json.iter()
		.map(|token| {
			ContractMethodToken::from_json(token)
				.map_err(|e| serde::de::Error::custom(format!("Invalid method token: {}", e)))
		})
		.collect()
}

impl ContractNef {
	pub fn new(
		magic: i32,
		compiler: String,
		source: Option<String>,
		tokens: Vec<ContractMethodToken>,
		script: String,
		checksum: i64,
	) -> Self {
		Self { magic, compiler, source: source.unwrap_or_default(), tokens, script, checksum }
	}

	pub fn get_first_token(&self) -> Result<&ContractMethodToken, TypeError> {
		if self.tokens.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
				"This contract does not have any method tokens.".to_string(),
			));
		}
		self.get_token(0)
	}

	pub fn get_token(&self, index: usize) -> Result<&ContractMethodToken, TypeError> {
		if index >= self.tokens.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"This contract nef only has {} method tokens.",
				self.tokens.len()
			)));
		}
		Ok(&self.tokens[index])
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use neo3_primitives::{CallFlags, UInt160};

	#[test]
	fn method_tokens_use_the_csharp_rpc_wire_form() {
		// C# MethodToken.ToJson: "0x"-prefixed hash, numeric paramcount and
		// numeric callflags. The old SDK struct emitted a string callflags,
		// which the canonical type fixes.
		let nef = ContractNef {
			tokens: vec![ContractMethodToken {
				hash: UInt160::parse("0x0bf916d727c75f2e51e1ab2c476304513da59701").unwrap(),
				method: "balanceOf".to_string(),
				parameters_count: 2,
				has_return_value: true,
				call_flags: CallFlags::READ_ONLY,
			}],
			..ContractNef::default()
		};

		let json = serde_json::to_value(&nef).unwrap();
		let token = &json["tokens"][0];
		assert_eq!(token["hash"], "0x0bf916d727c75f2e51e1ab2c476304513da59701");
		assert_eq!(token["method"], "balanceOf");
		assert_eq!(token["paramcount"], 2);
		assert_eq!(token["hasreturnvalue"], true);
		assert_eq!(token["callflags"], CallFlags::READ_ONLY.bits());

		let parsed: ContractNef = serde_json::from_value(json).unwrap();
		assert_eq!(parsed, nef);
	}

	#[test]
	fn method_tokens_parse_rpc_client_style_flags() {
		// The node's RpcClient emits named call flags; the canonical
		// from_json tolerates both forms.
		let json = serde_json::json!({
			"magic": 860833102,
			"compiler": "neo",
			"source": "",
			"tokens": [{
				"hash": "0x0bf916d727c75f2e51e1ab2c476304513da59701",
				"method": "transfer",
				"paramcount": "3",
				"hasreturnvalue": false,
				"callflags": "All",
			}],
			"script": "",
			"checksum": 999,
		});

		let parsed: ContractNef = serde_json::from_value(json).unwrap();
		assert_eq!(parsed.tokens.len(), 1);
		assert_eq!(parsed.tokens[0].parameters_count, 3);
		assert_eq!(parsed.tokens[0].call_flags, CallFlags::ALL);
		assert_eq!(parsed.tokens[0].hash.to_string(), "0x0bf916d727c75f2e51e1ab2c476304513da59701");
	}

	#[test]
	fn token_accessors_reject_out_of_range_indexes() {
		let nef = ContractNef::default();

		assert!(matches!(
			nef.get_first_token(),
			Err(TypeError::IndexOutOfBounds(message))
				if message.contains("does not have any method tokens")
		));
		assert!(matches!(
			nef.get_token(3),
			Err(TypeError::IndexOutOfBounds(message)) if message.contains("0 method tokens")
		));
	}
}
