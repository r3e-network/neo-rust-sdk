use primitive_types::H256;

use crate::serialize_h256;

#[derive(Debug, Hash, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, Clone)]
pub struct RawTransaction {
	#[serde(serialize_with = "serialize_h256")]
	#[serde(deserialize_with = "super::deserialize_rpc_hash")]
	pub hash: H256,
}

impl RawTransaction {
	pub fn new(hash: H256) -> Self {
		Self { hash }
	}
}
