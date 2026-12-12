//! Historical storage and state service responses.

use super::{RpcClient, rpc_client::encode_hex_parameter_as_base64};
use crate::{
	neo_clients::{JsonRpcProvider, ProviderError},
	neo_protocol::{StateRoot, States, StorageEntry},
	neo_types::ScriptHashExtension,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use neo3_protocol::witness::Witness;
use primitive_types::{H160, H256};
use serde::{Deserialize, Serialize};
use std::fmt::Debug;

// Decode the actual RPC schema instead of converting JSON numbers through
// floating point or losing malformed entries during model conversion.
#[derive(Debug, Serialize, Deserialize)]
struct WireRoot {
	version: u8,
	index: u32,
	roothash: String,
	#[serde(default)]
	witnesses: Vec<WireWitness>,
}

#[derive(Debug, Serialize, Deserialize)]
struct WireWitness {
	invocation: String,
	verification: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireStates {
	truncated: bool,
	results: Vec<StorageEntry>,
	first_proof: Option<String>,
	last_proof: Option<String>,
}

fn decode(text: &str, field: &str) -> Result<Vec<u8>, ProviderError> {
	STANDARD
		.decode(text)
		.map_err(|err| ProviderError::ParseError(format!("Invalid Base64 {field}: {err}")))
}

impl<P: JsonRpcProvider> RpcClient<P> {
	pub(super) async fn fetch_state_root(&self, index: u32) -> Result<StateRoot, ProviderError> {
		let root: WireRoot = self.request("getstateroot", [index]).await?;
		if root.index != index {
			return Err(ProviderError::ParseError(format!(
				"Requested state root at {index}, received {}",
				root.index
			)));
		}
		let root_hash = neo3_primitives::UInt256::parse(&root.roothash)
			.map_err(|err| ProviderError::ParseError(format!("Invalid state root hash: {err}")))?;
		let witness = match root.witnesses.as_slice() {
			[] => None,
			[item] => Some(Witness::new_with_scripts(
				decode(&item.invocation, "state root invocation")?,
				decode(&item.verification, "state root verification")?,
			)),
			_ => {
				return Err(ProviderError::ParseError(
					"Expected at most one state root witness".into(),
				));
			},
		};
		Ok(StateRoot { version: root.version, index, root_hash, witness })
	}

	pub(super) async fn fetch_states(
		&self,
		root: H256,
		contract: H160,
		prefix: &str,
		start: Option<&str>,
		count: Option<u32>,
	) -> Result<States, ProviderError> {
		let root = hex::encode(root);
		let contract = contract.to_hex();
		let prefix = encode_hex_parameter_as_base64(prefix, "key prefix")?;
		let start = start
			.map(|value| encode_hex_parameter_as_base64(value, "start key"))
			.transpose()?;
		let page: WireStates = match (start, count) {
			(start, Some(limit)) => {
				self.request(
					"findstates",
					(root, contract, prefix, start.unwrap_or_default(), limit),
				)
				.await?
			},
			(Some(start), None) => {
				self.request("findstates", (root, contract, prefix, start)).await?
			},
			(None, None) => self.request("findstates", (root, contract, prefix)).await?,
		};
		if let Some(limit) = count
			&& page.results.len() > limit as usize
		{
			return Err(ProviderError::ParseError(format!(
				"Requested at most {limit} states, received {}",
				page.results.len()
			)));
		}
		let results = page
			.results
			.into_iter()
			.enumerate()
			.map(|(i, entry)| {
				let key = entry.key_bytes().map_err(|err| {
					ProviderError::ParseError(format!("Invalid findstates key at entry {i}: {err}"))
				})?;
				let value = entry.value_bytes().map_err(|err| {
					ProviderError::ParseError(format!(
						"Invalid findstates value at entry {i}: {err}"
					))
				})?;
				Ok((key, value))
			})
			.collect::<Result<_, ProviderError>>()?;
		Ok(States {
			truncated: page.truncated,
			results,
			first_proof: page
				.first_proof
				.as_deref()
				.map(|text| decode(text, "firstProof"))
				.transpose()?,
			last_proof: page
				.last_proof
				.as_deref()
				.map(|text| decode(text, "lastProof"))
				.transpose()?,
		})
	}

	// Both the string and byte APIs check the result. Never accept an
	// undecodable payload as a missing or empty storage value.
	pub(super) async fn read_binary<T: Debug + Serialize + Send + Sync>(
		&self,
		method: &str,
		params: T,
	) -> Result<BinaryResponse, ProviderError> {
		let encoded: String = self.request(method, params).await?;
		let bytes = decode(&encoded, method)?;
		Ok(BinaryResponse { encoded, bytes })
	}

	/// Read live contract storage with a binary key and return the decoded value.
	pub async fn get_storage_bytes(
		&self,
		contract: H160,
		key: &[u8],
	) -> Result<Vec<u8>, ProviderError> {
		Ok(self
			.read_binary("getstorage", (contract.to_hex(), STANDARD.encode(key)))
			.await?
			.bytes)
	}

	/// Read a binary key against a historical state root.
	pub async fn get_state_bytes(
		&self,
		root: H256,
		contract: H160,
		key: &[u8],
	) -> Result<Vec<u8>, ProviderError> {
		Ok(self
			.read_binary("getstate", (hex::encode(root), contract.to_hex(), STANDARD.encode(key)))
			.await?
			.bytes)
	}

	/// Request a binary proof for a key at the specified root.
	/// Pass the result directly to [`Self::verify_proof_bytes`].
	///
	/// ```no_run
	/// # use neo3::neo_clients::{HttpProvider, RpcClient, ProviderError};
	/// # use primitive_types::{H160, H256};
	/// # async fn read(client: &RpcClient<HttpProvider>, root: H256, contract: H160) -> Result<(), ProviderError> {
	/// let proof = client.get_proof_bytes(root, contract, b"key").await?;
	/// let value = client.verify_proof_bytes(root, &proof).await?;
	/// # Ok(())
	/// # }
	/// ```
	pub async fn get_proof_bytes(
		&self,
		root: H256,
		contract: H160,
		key: &[u8],
	) -> Result<Vec<u8>, ProviderError> {
		Ok(self
			.read_binary("getproof", (hex::encode(root), contract.to_hex(), STANDARD.encode(key)))
			.await?
			.bytes)
	}

	/// Ask the RPC node to verify a binary proof and return the decoded value.
	/// This relies on the node for verification.
	pub async fn verify_proof_bytes(
		&self,
		root: H256,
		proof: &[u8],
	) -> Result<Vec<u8>, ProviderError> {
		Ok(self
			.read_binary("verifyproof", (hex::encode(root), STANDARD.encode(proof)))
			.await?
			.bytes)
	}
}

pub(super) struct BinaryResponse {
	pub(super) encoded: String,
	pub(super) bytes: Vec<u8>,
}

#[cfg(test)]
mod tests {
	use crate::neo_clients::{APITrait, MockProvider, RpcClient};
	use primitive_types::{H160, H256};
	use serde_json::json;

	#[tokio::test]
	async fn binary_proofs_round_trip_without_hex_or_base64_conversions_by_the_caller() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let root = H256::from_low_u64_be(0x010203);
		let hash = H160::from_low_u64_be(0x040506);
		let key = [0, 255];
		let params = json!([hex::encode(root), hex::encode(hash), "AP8="]);
		provider.push_result_with_params("getproof", params.clone(), json!("AQID"));
		provider.push_result_with_params("getstate", params, json!("AAI="));
		provider.push_result_with_params(
			"getstorage",
			json!([hex::encode(hash), "AP8="]),
			json!("AAI="),
		);
		provider.push_result_with_params(
			"verifyproof",
			json!([hex::encode(root), "AQID"]),
			json!("AAI="),
		);
		let proof = client.get_proof_bytes(root, hash, &key).await.unwrap();
		assert_eq!(proof, [1, 2, 3]);
		assert_eq!(client.verify_proof_bytes(root, &proof).await.unwrap(), [0, 2]);
		assert_eq!(client.get_storage_bytes(hash, &key).await.unwrap(), [0, 2]);
		assert_eq!(client.get_state_bytes(root, hash, &key).await.unwrap(), [0, 2]);
		assert_eq!(client.get_proof(root, hash, "0X00FF").await.unwrap(), "AQID");
		assert_eq!(client.get_state(root, hash, "00ff").await.unwrap(), "AAI=");
		assert_eq!(client.verify_proof(root, "010203").await.unwrap(), "AAI=");
	}

	#[tokio::test]
	async fn state_pages_encode_optional_arguments_and_keep_binary_proofs() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let root = H256::from_low_u64_be(17);
		let contract = H160::from_low_u64_be(18);
		provider.push_result(
			"findstates",
			json!({"truncated":false,
				"results":[{"key":"AAE=","value":"AgM="}],
				"firstProof":"BA==","lastProof":"BQ=="
			}),
		);
		for (start, count, tail) in [
			(None, None, json!([])),
			(Some("0X0001"), None, json!(["AAE="])),
			(None, Some(2), json!(["", 2])),
			(Some("0001"), Some(1), json!(["AAE=", 1])),
		] {
			let page = client.find_states(root, contract, "00", start, count).await.unwrap();
			assert_eq!(page.results, vec![(vec![0, 1], vec![2, 3])]);
			assert_eq!(page.first_proof, Some(vec![4]));
			assert_eq!(page.last_proof, Some(vec![5]));
			let mut args = json!([hex::encode(root), hex::encode(contract), "AA=="]);
			args.as_array_mut().unwrap().extend_from_slice(tail.as_array().unwrap());
			provider.assert_request("findstates", args).unwrap();
		}
	}

	#[tokio::test]
	async fn state_root_checks_requested_index_and_rejects_malformed_witnesses() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H256::from_low_u64_be(0x10203);
		let root = json!({"index":17,"version":0,"roothash":hash});
		provider.push_result("getstateroot", root.clone());
		assert!(client.get_state_root(17).await.unwrap().witness.is_none());
		assert!(client.get_state_root(18).await.is_err());
		for (key, value) in [
			("version", json!(256)),
			("index", json!(17.25)),
			("version", json!(-1)),
			("witnesses", json!({})),
			("witnesses", json!([null])),
			("witnesses", json!([{"invocation":"AA==","verification":"!"}])),
			(
				"witnesses",
				json!([{"invocation":"","verification":""},{"invocation":"","verification":""}]),
			),
		] {
			let mut invalid = root.clone();
			invalid[key] = value;
			provider.push_result("getstateroot", invalid.clone());
			assert!(client.get_state_root(17).await.is_err(), "{invalid}");
		}
	}

	#[tokio::test]
	async fn state_pages_do_not_discard_invalid_entries_or_ignore_count() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let good = json!({"key":"AQ==","value":""});
		for page in [
			json!({"truncated":false,"results":[good,{"key":"Ag==","value":"?"}]}),
			json!({"truncated":false,"results":[null]}),
			json!({"truncated":false}),
			json!({"truncated":0,"results":[]}),
			json!({"truncated":false,"results":[good],"firstProof":"!"}),
			json!({"truncated":false,"results":[good],"lastProof":"!"}),
			json!({"truncated":true,"results":[good,good,good]}),
		] {
			provider.push_result("findstates", page.clone());
			assert!(
				client.find_states(H256::zero(), H160::zero(), "", None, Some(2)).await.is_err(),
				"{page}"
			);
		}
	}
}
