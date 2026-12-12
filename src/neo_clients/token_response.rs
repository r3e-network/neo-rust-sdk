//! Validate account responses before exposing or caching them. The node's
//! list decoders deliberately skip malformed entries, so compare each list
//! with its wire representation to distinguish an empty result from data loss.

use crate::{
	neo_protocol::{Nep11Balances, Nep11Transfers, Nep17Balances, Nep17Transfers},
	neo_types::ScriptHashExtension,
};
use neo3_json::{JObject, JToken};
use neo3_protocol::ProtocolSettings;
use num_bigint::{BigInt, Sign};
use primitive_types::H160;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

pub(super) trait TokenResponse: Sized {
	const METHOD: &'static str;
	fn parse_checked(object: &JObject, raw: &Value) -> Result<Self, String>;

	fn decode(address: &str, value: &Value) -> Result<Self, String> {
		if value.get("address").and_then(Value::as_str) != Some(address) {
			return Err(format!("{} response address does not match the request", Self::METHOD));
		}
		let token = JToken::deserialize(value).map_err(|e| e.to_string())?;
		let object = token.as_object().ok_or("Expected a token response object")?;
		Self::parse_checked(object, value).map_err(|err| format!("{}: {err}", Self::METHOD))
	}
}

fn rows<'a>(raw: &'a Value, field: &str, decoded: usize) -> Result<&'a [Value], String> {
	let items = raw
		.get(field)
		.and_then(Value::as_array)
		.ok_or_else(|| format!("Missing or invalid {field} array"))?;
	if items.len() != decoded {
		return Err(format!("Invalid {field} entries: decoded {decoded} of {}", items.len()));
	}
	Ok(items)
}

fn validate_amount(amount: &BigInt) -> Result<(), String> {
	if amount.sign() == Sign::Minus || amount.bits() > 255 {
		return Err("Token amount outside the non-negative VM integer range".into());
	}
	Ok(())
}

// The upstream model trims repeated prefixes, which can silently turn an
// invalid token identifier into an existing one. Check the original digits.
pub(super) fn token_id_digits(id: &str) -> Result<&str, &'static str> {
	let digits = id.strip_prefix("0x").or_else(|| id.strip_prefix("0X")).unwrap_or(id);
	if !digits.len().is_multiple_of(2) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
		return Err("Expected a hexadecimal NEP-11 token ID");
	}
	Ok(digits)
}

fn validate_token_id(row: &Value) -> Result<(), &'static str> {
	token_id_digits(row["tokenid"].as_str().ok_or("Missing NFT token ID")?).map(drop)
}

impl TokenResponse for Nep17Balances {
	const METHOD: &'static str = "getnep17balances";
	fn parse_checked(object: &JObject, raw: &Value) -> Result<Self, String> {
		let parsed = Self::from_json(object, &ProtocolSettings::default())?;
		rows(raw, "balance", parsed.balances.len())?;
		let mut assets = HashSet::with_capacity(parsed.balances.len());
		for entry in &parsed.balances {
			if !assets.insert(entry.asset_hash) {
				return Err("Duplicate asset in balance list".into());
			}
			validate_amount(&entry.amount)?;
		}
		Ok(parsed)
	}
}

impl TokenResponse for Nep11Balances {
	const METHOD: &'static str = "getnep11balances";
	fn parse_checked(object: &JObject, raw: &Value) -> Result<Self, String> {
		let parsed = Self::from_json(object, &ProtocolSettings::default())?;
		let entries = rows(raw, "balance", parsed.balances.len())?;
		let mut assets = HashSet::with_capacity(entries.len());
		for (raw, entry) in entries.iter().zip(&parsed.balances) {
			if !assets.insert(entry.asset_hash) {
				return Err("Duplicate NFT asset in balance list".into());
			}
			if let Some(value) = raw.get("decimals") {
				let decimals = match value {
					Value::String(s) => s.parse::<u8>().ok(),
					_ => value.as_u64().and_then(|v| u8::try_from(v).ok()),
				};
				if decimals != Some(entry.decimals) {
					return Err("Invalid NFT decimals".into());
				}
			}
			let tokens = rows(raw, "tokens", entry.tokens.len())?;
			let mut ids = HashSet::with_capacity(entry.tokens.len());
			for (raw, token) in tokens.iter().zip(&entry.tokens) {
				validate_token_id(raw)?;
				if !ids.insert(&token.token_id) {
					return Err("Duplicate NFT token ID in balance list".into());
				}
				validate_amount(&token.amount)?;
			}
		}
		Ok(parsed)
	}
}

macro_rules! transfer_response {
	($ty:ty, $method:literal) => {
		impl TokenResponse for $ty {
			const METHOD: &'static str = $method;
			fn parse_checked(object: &JObject, raw: &Value) -> Result<Self, String> {
				let parsed = Self::from_json(object, &ProtocolSettings::default())?;
				for (field, transfers) in [("sent", &parsed.sent), ("received", &parsed.received)] {
					let entries = rows(raw, field, transfers.len())?;
					for (raw, item) in entries.iter().zip(transfers) {
						if Self::METHOD == Nep11Transfers::METHOD {
							validate_token_id(raw)?;
						}
						validate_amount(&item.amount)?;
						if raw["timestamp"].as_u64() != Some(item.timestamp_ms) {
							return Err(format!("Invalid {field} transfer timestamp"));
						}
						if raw.get("transferaddress").is_some_and(|v| !v.is_null())
							&& item.user_script_hash.is_none()
						{
							return Err(format!("Invalid {field} transfer address"));
						}
					}
				}
				Ok(parsed)
			}
		}
	};
}

transfer_response!(Nep11Transfers, "getnep11transfers");
transfer_response!(Nep17Transfers, "getnep17transfers");

/// Production calls return the original JSON and may use a hash as the selector.
pub(super) fn validate_token_result(
	method: &str,
	params: &[Value],
	raw: &Value,
) -> Result<(), String> {
	let selector = params.first().and_then(Value::as_str).ok_or("Missing account selector")?;
	let hex = selector
		.strip_prefix("0x")
		.or_else(|| selector.strip_prefix("0X"))
		.unwrap_or(selector);
	let address = if hex.len() == 40 && hex.is_ascii() {
		hex.parse::<H160>().map_err(|_| "Invalid account hash")?.to_address()
	} else {
		selector.to_owned()
	};
	match method {
		Nep11Balances::METHOD => Nep11Balances::decode(&address, raw).map(drop),
		Nep17Balances::METHOD => Nep17Balances::decode(&address, raw).map(drop),
		Nep11Transfers::METHOD => Nep11Transfers::decode(&address, raw).map(drop),
		Nep17Transfers::METHOD => Nep17Transfers::decode(&address, raw).map(drop),
		_ => Err("Unknown token response method".into()),
	}
}
