//! JSON interchange for Neo N3 contract parameter contexts.
//! See the [node implementation](https://github.com/neo-project/neo/blob/master/src/Neo/SmartContract/ContractParametersContext.cs)
//! for the unsigned payload, signature slots and parameter ordering.

use std::collections::{BTreeMap, HashMap};

use crate::ContractParameter;
use serde::{Deserialize, Serialize, Serializer};
use serde_with::{MapPreventDuplicates, Same};

pub(super) const TRANSACTION_TYPE: &str = "Neo.Network.P2P.Payloads.Transaction";

// Stable JSON ordering makes exchanges reproducible even if participants
// provided their signatures in different orders.
fn ordered<S: Serializer, V: Serialize>(
	map: &HashMap<String, V>,
	serializer: S,
) -> Result<S::Ok, S::Error> {
	map.iter().collect::<BTreeMap<_, _>>().serialize(serializer)
}

/// The public, editable JSON representation of a Neo signing context.
/// Deserialization alone does not verify the transaction or its signatures.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct ContractParametersContext {
	#[serde(rename = "type", alias = "type_")]
	pub type_: String,
	pub hash: String,
	pub data: String,
	#[serde(
		deserialize_with = "serde_with::As::<MapPreventDuplicates<Same,Same>>::deserialize",
		serialize_with = "ordered"
	)]
	pub items: HashMap<String, ContextItem>,
	pub network: u32,
}

impl ContractParametersContext {
	pub fn new(
		hash: String,
		data: String,
		items: Option<HashMap<String, ContextItem>>,
		network: u32,
	) -> Self {
		Self {
			type_: TRANSACTION_TYPE.to_string(),
			hash,
			data,
			items: items.unwrap_or_default(),
			network,
		}
	}
}

/// Parameters and public signatures for a single verifying script hash.
/// An empty signature slot is represented by a zero-length signature in
/// memory and by a Signature parameter with no value in context JSON.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct ContextItem {
	/// Base64 script. An empty string represents a deployed contract's null script.
	#[serde(with = "nullable_script")]
	pub script: String,
	#[serde(default, with = "slots")]
	pub parameters: Option<Vec<ContractParameter>>,
	#[serde(
		deserialize_with = "serde_with::As::<MapPreventDuplicates<Same,Same>>::deserialize",
		serialize_with = "ordered"
	)]
	pub signatures: HashMap<String, String>,
}

impl ContextItem {
	pub fn new(
		script: String,
		parameters: Option<Vec<ContractParameter>>,
		signatures: Option<HashMap<String, String>>,
	) -> Self {
		Self { script, parameters, signatures: signatures.unwrap_or_default() }
	}
}

mod nullable_script {
	use serde::{Deserialize, Deserializer, Serializer};

	pub(super) fn serialize<S: Serializer>(script: &str, serializer: S) -> Result<S::Ok, S::Error> {
		if script.is_empty() {
			serializer.serialize_none()
		} else {
			serializer.serialize_str(script)
		}
	}

	pub(super) fn deserialize<'de, D: Deserializer<'de>>(
		deserializer: D,
	) -> Result<String, D::Error> {
		Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
	}
}

// Normal RPC parameters require a value. Only the signing context has
// unfilled signature slots, so keep the exception local to this type.
mod slots {
	use crate::neo_types::{ContractParameter, ContractParameterValue};
	use serde::{Deserialize, Deserializer, Serializer, de::Error};
	use serde_json::{Value, json};

	pub(super) fn serialize<S: Serializer>(
		values: &Option<Vec<ContractParameter>>,
		serializer: S,
	) -> Result<S::Ok, S::Error> {
		let Some(values) = values else { return serializer.serialize_none() };
		serializer.collect_seq(values.iter().map(|parameter| match &parameter.value {
			ContractParameterValue::Signature(bytes) if bytes.is_empty() => {
				json!({"type":"Signature"})
			},
			_ => parameter.to_json(),
		}))
	}

	pub(super) fn deserialize<'de, D: Deserializer<'de>>(
		deserializer: D,
	) -> Result<Option<Vec<ContractParameter>>, D::Error> {
		let values = Option::<Vec<Value>>::deserialize(deserializer)?;
		values
			.map(|values| {
				values
					.into_iter()
					.map(|value| {
						if value["type"] == "Signature" && value["value"].is_null() {
							return Ok(ContractParameter::new(ContractParameterValue::Signature(
								Vec::new(),
							)));
						}
						let parameter =
							ContractParameter::from_json(&value).map_err(D::Error::custom)?;
						if let ContractParameterValue::Signature(bytes) = &parameter.value
							&& bytes.is_empty()
						{
							return Err(D::Error::custom("Empty signature value in context"));
						}
						Ok(parameter)
					})
					.collect()
			})
			.transpose()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn context_json_uses_neo_type_and_accepts_legacy_spelling() {
		let original = ContractParametersContext::new("0x1234".into(), "AQ==".into(), None, 42);
		let mut json = serde_json::to_value(&original).unwrap();
		assert_eq!(json["type"], "Neo.Network.P2P.Payloads.Transaction");
		assert!(json.get("type_").is_none());
		let kind = json.as_object_mut().unwrap().remove("type").unwrap();
		json["type_"] = kind;
		let restored: ContractParametersContext = serde_json::from_value(json).unwrap();
		assert_eq!(restored.type_, original.type_);
	}

	#[test]
	fn rejects_duplicate_items_and_signature_keys() {
		let item = r#"{"script":null,"parameters":[],"signatures":{}}"#;
		let json = format!(
			r#"{{"type":"tx","hash":"id","data":"","network":1,"items":{{"k":{item},"k":{item}}}}}"#
		);
		assert!(serde_json::from_str::<ContractParametersContext>(&json).is_err());
		let duplicate = r#"{"script":null,"signatures":{"k":"x","k":"y"}}"#;
		assert!(serde_json::from_str::<ContextItem>(duplicate).is_err());
		let deployed: ContextItem = serde_json::from_str(item).unwrap();
		assert_eq!(serde_json::to_string(&deployed).unwrap(), item);
	}

	#[test]
	fn empty_signature_slots_round_trip_without_inventing_a_value() {
		let partial = json!({
			"script":"AQ==", "parameters":[{"type":"Signature"},{"type":"Signature"}],
			"signatures": {}
		});
		let item: ContextItem = serde_json::from_value(partial.clone()).unwrap();
		assert_eq!(serde_json::to_value(item).unwrap(), partial);
	}
}
