//! `findstorage` result types matching the Neo N3 JSON-RPC response shape.

use std::fmt;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// A single key-value entry returned by `findstorage`.
///
/// Both `key` and `value` are Base64-encoded binary strings on the Neo N3 wire.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct StorageEntry {
	/// Base64-encoded storage key.
	pub key: String,
	/// Base64-encoded storage value.
	pub value: String,
}

impl StorageEntry {
	/// Decodes the Base64-encoded storage key into raw bytes.
	pub fn key_bytes(&self) -> Result<Vec<u8>, base64::DecodeError> {
		base64::engine::general_purpose::STANDARD.decode(&self.key)
	}

	/// Decodes the Base64-encoded storage value into raw bytes.
	pub fn value_bytes(&self) -> Result<Vec<u8>, base64::DecodeError> {
		base64::engine::general_purpose::STANDARD.decode(&self.value)
	}
}

/// Paginated `findstorage` result returned by Neo N3 nodes.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FindStorageResult {
	/// Whether more results exist beyond this page.
	pub truncated: bool,
	/// Next `start` index to continue pagination.
	#[serde(default)]
	pub next: u64,
	/// Key-value entries in this page.
	pub results: Vec<StorageEntry>,
}

impl fmt::Display for FindStorageResult {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match serde_json::to_string_pretty(self) {
			Ok(json) => f.write_str(&json),
			Err(_) => fmt::Debug::fmt(self, f),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn find_storage_result_deserializes_and_decodes_base64_entries() {
		let json = serde_json::json!({
			"truncated": true,
			"next": 50,
			"results": [
				{ "key": "AQID", "value": "BAUG" }
			]
		});
		let parsed: FindStorageResult = serde_json::from_value(json).unwrap();
		assert!(parsed.truncated);
		assert_eq!(parsed.next, 50);
		assert_eq!(parsed.results.len(), 1);
		assert_eq!(parsed.results[0].key_bytes().unwrap(), vec![1, 2, 3]);
		assert_eq!(parsed.results[0].value_bytes().unwrap(), vec![4, 5, 6]);
		assert!(parsed.to_string().contains("\"truncated\": true"));
	}
}
