use crate::{ScriptHash, deserialize_script_hash_option, serialize_script_hash_option};
use serde::{Deserialize, Serialize};

/// Registration information returned by the NeoNS properties method.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NameState {
	/// Registered second-level domain.
	pub name: String,
	/// Expiration as returned by the contract. Current NeoNS contracts use Unix
	/// milliseconds. Older responses using seconds are preserved as received.
	pub expiration: u64,
	/// Administrator in SDK display order, if one is set.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[serde(deserialize_with = "deserialize_script_hash_option")]
	#[serde(serialize_with = "serialize_script_hash_option")]
	pub admin: Option<ScriptHash>,
}
