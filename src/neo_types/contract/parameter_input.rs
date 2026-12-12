//! Parse numbers from their original JSON tokens. A serde_json::Value
//! can already have rounded a large integer to an f64.

use super::{
	ContractParameter as Param, ContractParameterExt,
	contract_parameter::MAX_PARAMETER_DEPTH as MAX_DEPTH, fits_vm_integer, validate_map_keys,
};
use crate::neo_types::{ScriptHash, ScriptHashExtension, TypeError};
use num_bigint::BigInt;
use serde::{Deserialize, de};
use serde_json::value::RawValue;

#[derive(Clone, Copy)]
enum Format {
	Data,
	Arguments,
}

/// Parse one plain JSON value for contract data. Strings stay literal,
/// JSON object fields become ordered VM map entries, and numbers must be
/// integers in the signed 256-bit range. Quote fractional amounts to send
/// text. Duplicate fields and nesting beyond 32 containers are rejected.
///
/// ```
/// use neo3::neo_types::{parse_contract_data, ContractParameterExt};
/// let data = parse_contract_data(r#"{"id":18446744073709551617,"label":"0x01"}"#)?;
/// let fields = data.to_map()?;
/// assert_eq!(fields[0].1.to_json()["value"], "18446744073709551617");
/// assert_eq!(fields[1].1.as_string()?, "0x01");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn parse_contract_data(input: &str) -> Result<Param, TypeError> {
	let raw = serde_json::from_str(input).map_err(|e| TypeError::Deserialization(e.to_string()))?;
	parse(raw, Format::Data, 0).map_err(TypeError::InvalidData)
}

/// Parse a JSON array of method arguments in ABI order. Accepts N3 RPC
/// parameter objects and short forms, including `0x` hex byte arrays and
/// `@` followed by an N3 address or a Hash160. Use a typed `String`
/// to pass either prefix literally. Plain JSON data objects belong in
/// [parse_contract_data]. Arrays and maps can nest up to 32 levels.
/// Map keys must be distinct after VM encoding. For example, `"A"`
/// and `"0x41"` both push the same byte string.
///
/// ```
/// use neo3::neo_types::{parse_contract_arguments, ContractParameterExt};
/// let args = parse_contract_arguments(
///     r#"[18446744073709551617, "0x0102", {"type":"String","value":"0x0102"}]"#,
/// )?;
/// assert_eq!(args[0].to_json()["value"], "18446744073709551617");
/// assert_eq!(args[1].as_bytes()?, [1, 2]);
/// assert_eq!(args[2].as_string()?, "0x0102");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn parse_contract_arguments(input: &str) -> Result<Vec<Param>, TypeError> {
	array(input, Format::Arguments, 0).map_err(TypeError::InvalidData)
}

fn array(input: &str, format: Format, depth: usize) -> Result<Vec<Param>, String> {
	let values: Vec<&RawValue> =
		serde_json::from_str(input).map_err(|err| format!("Expected a JSON array ({err})"))?;
	values
		.into_iter()
		.enumerate()
		.map(|(i, item)| parse(item, format, depth).map_err(|err| format!("[{i}] {err}")))
		.collect()
}

fn integer(text: &str) -> Result<Param, String> {
	vm_integer(text).map(Param::integer)
}

pub(super) fn vm_integer(text: &str) -> Result<BigInt, String> {
	let digits = text.strip_prefix('-').unwrap_or(text);
	if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
		return Err(
			"Expected a decimal integer. Quote fractional or exponential values to send text"
				.into(),
		);
	}
	let overflow = "Integer is outside the signed 256-bit VM range";
	let significant = digits.trim_start_matches('0');
	if significant.len() > 77 {
		return Err(overflow.into());
	}
	let mut n = if significant.is_empty() {
		BigInt::from(0)
	} else {
		significant.parse::<BigInt>().map_err(|e| e.to_string())?
	};
	if text.starts_with('-') {
		n = -n;
	}
	if !fits_vm_integer(&n) {
		return Err(overflow.into());
	}
	Ok(n)
}

fn argument_string(text: String) -> Result<Param, String> {
	if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
		return hex::decode(hex).map(Param::byte_array).map_err(|err| {
			format!("Invalid hex ByteArray ({err}). Use a typed String for literal text")
		});
	}
	if let Some(hash) = text.strip_prefix('@') {
		let prefixed = hash.strip_prefix("0X").or_else(|| hash.strip_prefix("0x"));
		let hash = if prefixed.is_some() || hash.len() == 40 {
			let hash = prefixed.unwrap_or(hash);
			let mut bytes = [0u8; 20];
			hex::decode_to_slice(hash, &mut bytes).map_err(|_| "Invalid Hash160 hex")?;
			ScriptHash::from(bytes)
		} else {
			ScriptHash::from_address(hash).map_err(
				|_| "Expected an N3 address or 20-byte Hash160 after @. Use a typed String for literal text",
			)?
		};
		return Ok(Param::h160(&hash));
	}
	Ok(Param::string(text))
}

fn parse(raw: &RawValue, format: Format, depth: usize) -> Result<Param, String> {
	let text = raw.get();
	let first = *text.as_bytes().first().ok_or("Empty JSON parameter")?;
	if depth >= MAX_DEPTH && matches!(first, b'[' | b'{') {
		return Err(format!("Contract parameter nesting exceeds {MAX_DEPTH} levels"));
	}
	match first {
		b'n' => Ok(Param::any()),
		b't' | b'f' => Ok(Param::boolean(first == b't')),
		b'"' => {
			let string = serde_json::from_str(text).map_err(|e| e.to_string())?;
			match format {
				Format::Arguments => argument_string(string),
				Format::Data => Ok(Param::string(string)),
			}
		},
		b'[' => array(text, format, depth + 1).map(Param::array),
		b'{' => match format {
			Format::Arguments => typed(text, depth + 1),
			Format::Data => object(text, depth + 1),
		},
		_ => integer(text),
	}
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Typed<'a> {
	#[serde(rename = "type")]
	kind: String,
	#[serde(borrow)]
	value: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair<'a> {
	#[serde(borrow)]
	key: &'a RawValue,
	#[serde(borrow)]
	value: &'a RawValue,
}

fn typed(text: &str, depth: usize) -> Result<Param, String> {
	let Typed { kind, value } =
		serde_json::from_str(text).map_err(|e| format!("Invalid typed parameter ({e})"))?;
	if kind == "Any" && value.is_none() {
		return Ok(Param::any());
	}
	let text = value.ok_or_else(|| format!("Missing value for {kind}"))?.get();
	match kind.as_str() {
		"Integer" if text.starts_with('"') => {
			integer(&serde_json::from_str::<String>(text).map_err(|e| e.to_string())?)
		},
		"Integer" => integer(text),
		"Array" => array(text, Format::Arguments, depth).map(Param::array),
		"Map" => {
			let pairs: Vec<Pair<'_>> =
				serde_json::from_str(text).map_err(|e| format!("Invalid Map ({e})"))?;
			let mut entries = Vec::with_capacity(pairs.len());
			for (i, pair) in pairs.into_iter().enumerate() {
				let key = parse(pair.key, Format::Arguments, depth)
					.map_err(|e| format!("Map[{i}].key {e}"))?;
				let value = parse(pair.value, Format::Arguments, depth)
					.map_err(|e| format!("Map[{i}].value {e}"))?;
				entries.push((key, value));
			}
			validate_map_keys(&entries)?;
			Ok(Param::map(entries))
		},
		"Void" | "InteropInterface" | "Any" => Err(format!("Cannot push {kind} with a value")),
		_ if text.starts_with(['[', '{']) => Err(format!("Expected a scalar value for {kind}")),
		_ => {
			let value =
				serde_json::from_str::<serde_json::Value>(text).map_err(|e| e.to_string())?;
			Param::from_json(&serde_json::json!({"type":kind,"value":value}))
		},
	}
}

// Keep source order without enabling serde_json's global preserve_order
// feature, and catch duplicate fields before they get overwritten.
struct Fields;

impl<'de> de::Visitor<'de> for Fields {
	type Value = Vec<(String, &'de RawValue)>;

	fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("a JSON object")
	}

	fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
		let mut fields = Vec::new();
		while let Some(pair) = map.next_entry()? {
			fields.push(pair);
		}
		Ok(fields)
	}
}

fn object(text: &str, depth: usize) -> Result<Param, String> {
	use serde::Deserializer;
	let fields = serde_json::Deserializer::from_str(text)
		.deserialize_map(Fields)
		.map_err(|e| e.to_string())?;
	let mut pairs = Vec::with_capacity(fields.len());
	for (key, raw) in fields {
		let value = parse(raw, Format::Data, depth).map_err(|e| format!(".{key} {e}"))?;
		let key = Param::string(key);
		pairs.push((key, value));
	}
	validate_map_keys(&pairs)?;
	Ok(Param::map(pairs))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::builder::{ScriptBuilder, ScriptBuilderExt};
	use serde_json::json;

	#[test]
	fn signed_bounds_stay_exact_in_plain_typed_and_nested_arguments() {
		let boundary = BigInt::from(1) << 255usize;
		for n in [-&boundary, &boundary - 1, BigInt::from(u64::MAX) + 2, -BigInt::from(u64::MAX)] {
			let input = format!(
				r#"[{n},{{"type":"Integer","value":{n}}},[{{"type":"Integer","value":"{n}"}}]]"#
			);
			let args = parse_contract_arguments(&input).unwrap();
			let expected = Param::integer(n.clone());
			assert_eq!(
				args,
				[expected.clone(), expected.clone(), Param::array(vec![expected.clone()])]
			);
			assert_eq!(parse_contract_data(&n.to_string()).unwrap(), expected);
			ScriptBuilder::new().push_params(&args).unwrap();
			assert_eq!(args[0].to_json()["value"], n.to_string());
		}
		for n in [boundary.clone(), -&boundary - 1u8] {
			let input = format!(r#"[true,[{n}]]"#);
			let err = parse_contract_arguments(&input).unwrap_err().to_string();
			assert!(err.contains("[1] [0]") && err.contains("256-bit"), "{err}");
			assert!(parse_contract_data(&n.to_string()).is_err());
		}
	}

	#[test]
	fn shorthand_and_wire_parameters_preserve_binary_and_literal_text() {
		let hash = ScriptHash::from_slice(&(0..20).collect::<Vec<u8>>());
		let args = parse_contract_arguments(&format!(
			r#"[null,true,"0x00ff","0X00FF",
			"@{hash:#x}","@{hash:x}","@{}",{{"type":"Hash160","value":"{hash:#x}"}},
			{{"type":"String","value":"0x00ff"}},{{"type":"ByteArray","value":"AP8="}},
			{{"type":"Any"}},{{"type":"Any","value":null}}]"#,
			hash.to_address()
		))
		.unwrap();
		assert_eq!(args[0], Param::any());
		assert_eq!(args[1], Param::boolean(true));
		for i in [2, 3, 9] {
			assert_eq!(args[i].as_bytes().unwrap(), [0, 255]);
		}
		for arg in &args[4..8] {
			assert_eq!(arg.to_h160().unwrap(), hash);
		}
		assert_eq!(args[8].as_string().unwrap(), "0x00ff");
		assert_eq!(args[10], args[0]);
		assert_eq!(args[11], args[0]);
	}

	#[test]
	fn contract_data_keeps_order_and_does_not_infer_types_from_labels() {
		let arg = parse_contract_data(
			r#"{"z":[18446744073709551617],"type":"ByteArray","value":"0x00","a":"@abc"}"#,
		)
		.unwrap();
		let entries = arg.to_map().unwrap();
		assert_eq!(
			entries.iter().map(|(key, _)| key.as_string().unwrap()).collect::<Vec<_>>(),
			["z", "type", "value", "a"]
		);
		assert_eq!(entries[0].1.to_array().unwrap()[0].to_json()["value"], "18446744073709551617");
		assert_eq!(entries[2].1.as_string().unwrap(), "0x00");
		assert_eq!(entries[3].1.as_string().unwrap(), "@abc");
		assert_eq!(parse_contract_arguments(&format!("[{}]", arg.to_json())).unwrap(), [arg]);
		assert!(parse_contract_data(r#"{"a":1,"\u0061":2}"#).is_err());
		assert!(parse_contract_data(&format!(r#"{{"{}":1}}"#, "x".repeat(65))).is_err());
	}

	#[test]
	fn map_keys_are_distinct_after_vm_encoding() {
		for keys in
			[r#""A","0x41""#, r#"1,{"type":"Integer","value":"01"}"#, r#"true,true"#, r#""","0x""#]
		{
			let (first, second) = keys.split_once(',').unwrap();
			let text = format!(
				r#"[{{"type":"Map","value":[{{"key":{first},"value":1}},{{"key":{second},"value":2}}]}}]"#
			);
			let err = parse_contract_arguments(&text).unwrap_err().to_string();
			assert!(err.contains("Map[1].key") && err.contains("Duplicate"), "{err}");
		}
		assert!(parse_contract_arguments(r#"[{"type":"Map","value":[{"key":true,"value":0},{"key":1,"value":1},{"key":"0x01","value":2}]}]"#).is_ok());
	}

	#[test]
	fn invalid_vm_values_and_ambiguous_inputs_report_an_error() {
		for bad in [
			"1.5",
			"1e100",
			"1e-2",
			r#""0x1""#,
			r#""@bad""#,
			r#"{"type":"ByteArray","value":"%%%"}"#,
			r#"{"type":"Map","value":[{"key":null,"value":1}]}"#,
			r#"{"type":"Integer","value":"1_2"}"#,
			r#"{"type":"Integer","value":1.0}"#,
			r#"{"type":"Integer","type":"Boolean","value":1}"#,
			r#"{"type":"Any","value":1}"#,
			r#"{"type":"Void"}"#,
			r#"{"type":"String","value":[]}"#,
			r#"{"type":"String","value":"ok","extra":1}"#,
			r#"{"key":"value"}"#,
		] {
			let err = parse_contract_arguments(&format!("[true,{bad}]")).unwrap_err().to_string();
			assert!(err.contains("[1]"), "{bad} {err}");
		}
		assert!(parse_contract_arguments("null").is_err());
		assert!(parse_contract_arguments("[1] false").is_err());
		assert!(parse_contract_data(&"9".repeat(10000)).is_err());
		assert_eq!(
			parse_contract_data(r#""1.20""#).unwrap().to_json(),
			json!({"type":"String","value":"1.20"})
		);
	}

	#[test]
	fn nesting_is_bounded_before_building_the_parameter_tree() {
		for n in [MAX_DEPTH, MAX_DEPTH + 1, 4096] {
			let text = format!("{}0{}", "[".repeat(n), "]".repeat(n));
			assert_eq!(parse_contract_data(&text).is_ok(), n == MAX_DEPTH);
		}
	}
}
