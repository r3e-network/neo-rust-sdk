//! Exact integer and container decoding shared by RPC results, logs and iterators.

use super::{contract_parameter::MAX_MAP_KEY_BYTES, parameter_input::vm_integer};
use crate::neo_types::StackItem;
use serde_json::Value;
use std::collections::HashSet;

/// Parse a standalone N3 RPC stack item with the same checks used by the SDK.
///
/// Quote integers outside the range of JSON's `i64` and `u64` representations.
/// For session IDs and iterator expansions, decode the entire invocation
/// with [`crate::InvocationResult`].
///
/// # Errors
///
/// Rejects fractional or out-of-range integers, invalid or duplicate map
/// keys, unknown type tags and malformed JSON.
///
/// ```
/// use neo3::neo_types::parse_rpc_stack_item;
/// let n = parse_rpc_stack_item(r#"{"type":"Integer","value":"18446744073709551617"}"#)?;
/// assert_eq!(n.to_bigint().unwrap().to_string(), "18446744073709551617");
/// assert!(parse_rpc_stack_item(r#"{"type":"Integer","value":1.25}"#).is_err());
/// # Ok::<(), neo3::TypeError>(())
/// ```
pub fn parse_rpc_stack_item(input: &str) -> Result<StackItem, crate::TypeError> {
	let item = serde_json::from_str(input)
		.map_err(|e| crate::TypeError::Deserialization(e.to_string()))?;
	decode(item, Source::Rpc).map_err(crate::TypeError::InvalidData)
}

#[derive(Copy, Clone, PartialEq)]
pub(super) enum Source {
	Rpc,
	Saved,
}

fn integer(value: &Value) -> Result<StackItem, String> {
	// The upstream stack decoder accepts floats and truncates them to integers.
	// Once a JSON number has been rounded its original digits are irrecoverable.
	let number = match value {
		Value::Number(n) => {
			if let Some(i) = n.as_i64() {
				return Ok(StackItem::Integer(i));
			}
			n.as_u64()
				.map(num_bigint::BigInt::from)
				.ok_or("Expected an exact Integer. Use a decimal string for large values")?
		},
		Value::String(text) => {
			let text = text.trim();
			if !text.starts_with('+')
				&& let Ok(i) = text.parse::<i64>()
			{
				return Ok(StackItem::Integer(i));
			}
			vm_integer(text)?
		},
		_ => return Err("Expected an Integer as decimal text or an integer number".into()),
	};
	Ok(StackItem::BigInteger(number.to_signed_bytes_le()))
}

fn validate_keys(entries: &[(StackItem, StackItem)]) -> Result<(), String> {
	let mut seen = HashSet::with_capacity(if entries.len() > 1 { entries.len() } else { 0 });
	for (index, (key, _)) in entries.iter().enumerate() {
		match key {
			StackItem::Boolean(_) | StackItem::Integer(_) | StackItem::BigInteger(_) => {},
			StackItem::ByteString(data) if data.len() <= MAX_MAP_KEY_BYTES => {},
			_ => return Err(format!("Invalid VM map key at entry {index}")),
		}
		if entries.len() > 1 && !seen.insert(key) {
			return Err(format!("Duplicate VM map key at entry {index}"));
		}
	}
	Ok(())
}

fn items(item: &mut Value) -> Result<Vec<Value>, String> {
	match item.get_mut("value").map(Value::take) {
		Some(Value::Array(values)) => Ok(values),
		_ => Err("Expected an array of stack items".into()),
	}
}

// Consume nested items directly. Decoding an entire tree with the upstream
// visitor would convert floating-point values even inside a map or struct.
pub(super) fn decode(mut item: Value, source: Source) -> Result<StackItem, String> {
	match item.get("type").and_then(Value::as_str) {
		Some("Integer") => return integer(&item["value"]),
		Some(kind @ ("Array" | "Struct")) => {
			let is_struct = kind == "Struct";
			let values = items(&mut item)?;
			let children = values
				.into_iter()
				.enumerate()
				.map(|(i, v)| decode(v, source).map_err(|e| format!("[{i}] {e}")))
				.collect::<Result<_, _>>()?;
			return Ok(if is_struct {
				StackItem::Struct(children)
			} else {
				StackItem::Array(children)
			});
		},
		Some("Map") => {
			let pairs = items(&mut item)?;
			let mut entries = Vec::with_capacity(pairs.len());
			for (i, mut pair) in pairs.into_iter().enumerate() {
				let fields =
					pair.as_object_mut().ok_or_else(|| format!("Invalid map entry {i}"))?;
				let mut field = |name: &str| {
					let child =
						fields.remove(name).ok_or_else(|| format!("Missing map[{i}].{name}"))?;
					decode(child, source).map_err(|e| format!("map[{i}].{name} {e}"))
				};
				entries.push((field("key")?, field("value")?));
			}
			if source == Source::Rpc {
				validate_keys(&entries)?;
			}
			return Ok(StackItem::Map(entries));
		},
		// Legacy reports can contain VM extensions unknown to this version.
		_ if source == Source::Saved => {},
		Some("Any") if !item["value"].is_null() => return Err("Expected null for Any".into()),
		Some("InteropInterface")
			if item.get("id").is_some_and(|id| {
				!id.is_null() && !id.is_string() && !id.is_u64() && !id.is_i64()
			}) =>
		{
			return Err("Invalid interop ID".into());
		},
		Some("Any" | "Pointer" | "Boolean" | "ByteString" | "Buffer" | "InteropInterface") => {},
		Some(_) => return Err("Unknown stack item type".into()),
		None => return Err("Missing or invalid stack item type".into()),
	}
	serde_json::from_value(item).map_err(|e| e.to_string())
}
