//! Nullable NEP-11 metadata from `getnep11properties`.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_with::{MapPreventDuplicates, serde_as};
use std::collections::BTreeMap;

/// Properties in node wire format. Standard text fields are UTF-8. NeoGo
/// represents custom binary properties as Base64 and may return JSON null.
/// Serialization keeps explicit nulls and orders the keys deterministically.
#[serde_as]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Nep11Properties {
	/// All fields, including custom names. A present `None` means explicit null.
	#[serde_as(as = "MapPreventDuplicates<_,_>")]
	pub fields: BTreeMap<String, Option<String>>,
}

impl Nep11Properties {
	/// Borrow a non-null property exactly as returned by the node.
	#[must_use]
	pub fn get(&self, key: &str) -> Option<&str> {
		self.fields.get(key)?.as_deref()
	}

	/// Display name, when supplied.
	#[must_use]
	pub fn name(&self) -> Option<&str> {
		self.get("name")
	}

	/// Token description, when supplied.
	#[must_use]
	pub fn description(&self) -> Option<&str> {
		self.get("description")
	}

	/// Image URI, when supplied. No remote content is fetched.
	#[must_use]
	pub fn image(&self) -> Option<&str> {
		self.get("image")
	}

	/// External metadata URI, when supplied. No remote content is fetched.
	#[must_use]
	pub fn token_uri(&self) -> Option<&str> {
		self.get("tokenURI")
	}

	/// Decode a property known by the caller to contain Base64 data.
	/// Missing or null fields return `Ok(None)`. Malformed Base64 is an error.
	pub fn decode_base64(&self, key: &str) -> Result<Option<Vec<u8>>, base64::DecodeError> {
		self.get(key).map(|value| STANDARD.decode(value)).transpose()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{APITrait, MockProvider, ProviderError, RpcClient};
	use primitive_types::H160;
	use serde_json::json;

	#[test]
	fn metadata_requires_unique_names_and_string_or_null_values() {
		for bad in [
			r#"{"name":"one","name":"two"}"#,
			r#"{"name":false}"#,
			r#"{"admin":1}"#,
			r#"{"x":{}}"#,
			"[]",
			"null",
		] {
			assert!(serde_json::from_str::<Nep11Properties>(bad).is_err(), "{bad}");
		}
		let props: Nep11Properties =
			serde_json::from_str(r#"{"raw":"?","empty":"","tokenURI":"ipfs://example"}"#).unwrap();
		assert!(props.decode_base64("raw").is_err());
		assert_eq!(props.decode_base64("empty").unwrap(), Some(vec![]));
		assert_eq!(props.token_uri(), Some("ipfs://example"));
	}

	#[tokio::test]
	async fn binary_and_hex_ids_preserve_bytes_and_nullable_properties() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let asset = H160::from_low_u64_be(123);
		let reply = json!({"name":"neo.com","expiration":"lhbLRl0B","admin":null});
		let params = json!([hex::encode(asset), "6e656f2e636f6d"]);
		provider.push_result_with_params("getnep11properties", params.clone(), reply.clone());
		let properties = client.get_nep11_properties_bytes(asset, b"neo.com").await.unwrap();
		assert_eq!(properties.name(), Some("neo.com"));
		assert_eq!(properties.fields.get("admin"), Some(&None));
		assert!(!properties.fields.contains_key("image"));
		assert_eq!(properties.decode_base64("admin").unwrap(), None);
		assert_eq!(
			properties.decode_base64("expiration").unwrap(),
			Some(vec![150, 22, 203, 70, 93, 1])
		);
		assert_eq!(serde_json::to_value(&properties).unwrap(), reply);
		for id in ["6e656f2e636f6d", "0X6E656F2E636F6D", "0x6e656f2e636f6d"] {
			let map = client.get_nep11_properties(asset, id).await.unwrap();
			assert_eq!(map.len(), 2);
			assert_eq!(map["name"], "neo.com");
			assert_eq!(map["expiration"], "lhbLRl0B");
		}
		assert_eq!(provider.take_requests().len(), 4);
		for id in ["abc", "0x0x01", "0X0x00", "0xff00 ", "neo.com", "GG"] {
			assert!(matches!(
				client.get_nep11_properties(asset, id).await,
				Err(ProviderError::ParseError(_))
			));
		}
		assert!(provider.take_requests().is_empty());
	}
}
