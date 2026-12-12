use primitive_types::{H160, H256};
use serde::{Deserialize, Serialize};

// RPC hashes are fixed-width identifiers. The general-purpose hex parser
// also accepts shorter values and left-pads them, which would change identity.
pub(crate) fn parse_rpc_hash(text: &str) -> Option<H256> {
	parse_hash_bytes(text).map(H256)
}

pub(crate) fn parse_rpc_script_hash(text: &str) -> Option<H160> {
	parse_hash_bytes(text).map(H160)
}

fn parse_hash_bytes<const N: usize>(text: &str) -> Option<[u8; N]> {
	let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
	// const-hex also accepts a prefix. Enforce the width after stripping
	// exactly one prefix so a second one cannot pass through the decoder.
	if digits.len() != N * 2 {
		return None;
	}
	let mut hash = [0; N];
	hex::decode_to_slice(digits, &mut hash).ok()?;
	Some(hash)
}

// Use the same parser for standalone results and elements of RPC arrays.
#[derive(Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct RpcHash(#[serde(deserialize_with = "deserialize_rpc_hash")] pub H256);

pub(crate) fn deserialize_rpc_hash<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<H256, D::Error> {
	deserialize_hash_bytes(deserializer).map(H256)
}

pub(crate) fn deserialize_rpc_script_hash<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<H160, D::Error> {
	deserialize_hash_bytes(deserializer).map(H160)
}

fn deserialize_hash_bytes<'de, const N: usize, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<[u8; N], D::Error> {
	struct HashVisitor<const N: usize>;

	impl<const N: usize> serde::de::Visitor<'_> for HashVisitor<N> {
		type Value = [u8; N];

		fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			write!(f, "a {N}-byte hexadecimal RPC hash")
		}

		fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
			parse_hash_bytes(text)
				.ok_or_else(|| E::custom(format_args!("Expected a {N}-byte hexadecimal RPC hash")))
		}
	}

	deserializer.deserialize_str(HashVisitor::<N>)
}

pub(crate) fn optional_rpc_hash<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<Option<H256>, D::Error> {
	Ok(Option::<RpcHash>::deserialize(deserializer)?.map(|hash| hash.0))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_protocol::{ApplicationLog, RawTransaction};
	use serde_json::json;

	#[test]
	fn transaction_replies_and_logs_cannot_pad_short_ids() {
		for value in [
			json!("0x01"),
			json!(""),
			json!(format!("{}  ", "12".repeat(31))),
			json!(vec![1u8; 32]),
		] {
			assert!(serde_json::from_value::<RawTransaction>(json!({"hash":value})).is_err());
			for key in ["txid", "blockhash"] {
				let mut log = json!({"executions":[]});
				log[key] = value.clone();
				assert!(serde_json::from_value::<ApplicationLog>(log).is_err());
			}
		}
		let hash = H256::from_low_u64_be(1);
		let response = RawTransaction::new(hash);
		let encoded = serde_json::to_value(&response).unwrap();
		assert_eq!(serde_json::from_value::<RawTransaction>(encoded).unwrap(), response);
	}
}
