use async_trait::async_trait;
use primitive_types::H160;
use serde::{Deserialize, Serialize};

use crate::{
	neo_builder::TransactionBuilder,
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_contract::{ContractError, traits::SmartContractTrait},
	neo_crypto::Secp256r1PublicKey,
	neo_types::{
		ContractParameter, ContractParameterExt, ScriptHash, StackItem, StackValueExt,
		serde_with_utils::{deserialize_script_hash, serialize_script_hash},
	},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleManagement<'a, P: JsonRpcProvider> {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	script_hash: ScriptHash,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
}

impl<'a, P: JsonRpcProvider + 'static> RoleManagement<'a, P> {
	pub const NAME: &'static str = "RoleManagement";
	/// Maximum number of public keys in one native role designation.
	pub const MAX_NODES: usize = 32;

	pub fn new(provider: Option<&'a RpcClient<P>>) -> Self {
		Self { script_hash: Self::calc_native_contract_hash_unchecked(Self::NAME), provider }
	}

	/// Query a nonnegative legacy index. Use [Self::get_designation] for
	/// the current persisted block or the full u32 index range.
	pub async fn get_designated_by_role(
		&self,
		role: Role,
		block_index: i32,
	) -> Result<Vec<Secp256r1PublicKey>, ContractError> {
		let index = u32::try_from(block_index).map_err(|_| {
			ContractError::InvalidArgError("Block index must be non-negative".into())
		})?;
		Ok(self.get_designation(role, Some(index)).await?.public_keys)
	}

	/// Read the exact designated public keys at an explicit height or the
	/// last persisted block. The next block (index equal to the block count)
	/// is also queryable because role changes take effect one block later.
	pub async fn get_designation(
		&self,
		role: Role,
		block_index: Option<u32>,
	) -> Result<RoleDesignation, ContractError> {
		let block_index = self.resolve_height(block_index).await?;
		let stack_item = self
			.call_function_returning_item(
				"getDesignatedByRole",
				vec![role.into(), ContractParameter::integer(block_index.into())],
			)
			.await?;

		let items = stack_item.as_array_ref().ok_or_else(|| {
			ContractError::UnexpectedReturnType("Expected a role public key list".into())
		})?;
		if items.len() > Self::MAX_NODES {
			return Err(ContractError::InvalidResponse(format!(
				"Role returned {} keys, maximum {}",
				items.len(),
				Self::MAX_NODES
			)));
		}
		let mut public_keys = Vec::with_capacity(items.len());
		for (index, item) in items.iter().enumerate() {
			let key = item.as_public_key().ok_or_else(|| {
				ContractError::InvalidResponse(format!(
					"Invalid secp256r1 public key at index {index}"
				))
			})?;
			if public_keys.contains(&key) {
				return Err(ContractError::InvalidResponse(format!(
					"Duplicate role public key at index {index}"
				)));
			}
			public_keys.push(key);
		}
		Ok(RoleDesignation { role, block_index, public_keys })
	}

	async fn resolve_height(&self, requested: Option<u32>) -> Result<u32, ContractError> {
		let provider = self.provider.ok_or_else(|| {
			ContractError::ProviderNotSet("Provider is required for RoleManagement".to_string())
		})?;

		let current_block_count = provider.get_block_count().await?;

		let tip = current_block_count
			.checked_sub(1)
			.ok_or_else(|| ContractError::InvalidResponse("Missing genesis block".into()))?;
		let index = requested.unwrap_or(tip);
		if index > current_block_count {
			return Err(ContractError::InvalidArgError(format!(
				"Block index {index} exceeds current block count {current_block_count}"
			)));
		}
		Ok(index)
	}

	/// Build an unsigned committee proposal for one to 32 distinct keys.
	pub async fn designate_as_role(
		&self,
		role: Role,
		pub_keys: Vec<Secp256r1PublicKey>,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		if !(1..=Self::MAX_NODES).contains(&pub_keys.len()) {
			return Err(ContractError::InvalidArgError(format!(
				"A role requires 1 to {} public keys",
				Self::MAX_NODES
			)));
		}
		// Native designations are small and bounded. Compare keys in place
		// to avoid sorting the caller's list or allocating a second set.
		for (index, key) in pub_keys.iter().enumerate() {
			if pub_keys[..index].contains(key) {
				return Err(ContractError::InvalidArgError(format!(
					"Duplicate role public key at index {index}"
				)));
			}
		}

		let params: Vec<ContractParameter> =
			pub_keys.iter().map(ContractParameter::public_key).collect();

		self.invoke_function("designateAsRole", vec![role.into(), ContractParameter::array(params)])
			.await
	}
}

#[async_trait]
impl<'a, P: JsonRpcProvider> SmartContractTrait<'a> for RoleManagement<'a, P> {
	type P = P;

	fn script_hash(&self) -> H160 {
		self.script_hash
	}

	fn set_script_hash(&mut self, script_hash: H160) {
		self.script_hash = script_hash;
	}

	fn provider(&self) -> Option<&RpcClient<P>> {
		self.provider
	}
}

/// Node keys assigned to a network role at the queried height.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleDesignation {
	/// Role requested by the caller.
	pub role: Role,
	/// Index queried, which can differ from the designation's activation index.
	pub block_index: u32,
	/// Public keys in node order. Empty if the role has no designation.
	pub public_keys: Vec<Secp256r1PublicKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Role {
	/// State validation node.
	StateValidator = 4,
	/// Oracle node.
	Oracle = 8,
	/// NeoFS alphabet node.
	NeoFSAlphabetNode = 16,
	/// P2P notary node (available after HF_Echidna).
	P2PNotary = 32,
}

impl Role {
	pub const fn byte(self) -> u8 {
		self as u8
	}
}

impl From<Role> for StackItem {
	fn from(role: Role) -> Self {
		StackItem::Integer(role.byte() as i64)
	}
}

impl From<Role> for ContractParameter {
	fn from(role: Role) -> ContractParameter {
		ContractParameter::integer((role.byte() as i64).into())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{MockProvider, RpcClient};
	use serde_json::json;

	#[tokio::test]
	async fn role_management_rejects_negative_block_index_and_empty_keys_with_invalid_arg() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider);
		let rm = RoleManagement::new(Some(&client));

		let err = rm.get_designated_by_role(Role::Oracle, -1).await.unwrap_err();
		assert!(matches!(err, ContractError::InvalidArgError(_)));

		let err = rm.designate_as_role(Role::Oracle, vec![]).await.unwrap_err();
		assert!(matches!(err, ContractError::InvalidArgError(_)));
	}

	#[tokio::test]
	async fn designations_require_unique_keys_and_allow_at_most_32_nodes() {
		use crate::neo_crypto::{KeyPair, KeyPairExt, Secp256r1PublicKeyExt};
		let keys: Vec<_> = (0..33).map(|_| KeyPair::generate().unwrap().public_key_ref()).collect();
		let dup = vec![keys[0].to_owned(), keys[1].to_owned(), keys[0].to_owned()];
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let roles = RoleManagement::new(Some(&client));
		for (nodes, valid) in
			[(&keys[..32], true), (dup.as_slice(), false), (keys.as_slice(), false)]
		{
			let result = roles.designate_as_role(Role::P2PNotary, nodes.to_vec()).await;
			assert_eq!(result.is_ok(), valid, "{} keys", nodes.len());
			assert!(provider.take_requests().is_empty());
			let items = nodes.iter().map(|k| StackItem::ByteString(k.get_encoded(true))).collect();
			provider.push_result("getblockcount", json!(40));
			provider.push_result(
				"invokefunction",
				json!({"state":"HALT","stack":[StackItem::Array(items)]}),
			);
			let response = roles.get_designated_by_role(Role::P2PNotary, 40).await;
			if valid {
				assert_eq!(response.unwrap(), nodes);
			} else {
				assert!(matches!(response, Err(ContractError::InvalidResponse(_))));
			}
			assert_eq!(provider.take_requests().len(), 2);
		}
	}

	#[tokio::test]
	async fn designated_nodes_require_secp256r1_keys() {
		let provider = MockProvider::new();
		provider.push_result("getblockcount", json!(1));
		let client = RpcClient::new(provider.clone());
		let rm = RoleManagement::new(Some(&client));
		let key = hex::decode("036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296")
			.unwrap();
		for (bytes, valid) in [(key.clone(), true), (key[1..].to_vec(), false)] {
			provider.push_result(
				"invokefunction",
				json!({
					"state":"HALT", "stack":[StackItem::Array(vec![StackItem::ByteString(bytes)])]
				}),
			);
			let result = rm.get_designated_by_role(Role::Oracle, 0).await;
			assert_eq!(result.is_ok(), valid, "{result:?}");
		}
	}

	#[tokio::test]
	async fn current_role_keys_and_next_block_use_unsigned_indices_without_duplicate_reads() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let rm = RoleManagement::new(Some(&client));
		let count = i32::MAX as u32 + 25;
		provider.push_result("getblockcount", json!(count));
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[StackItem::Array(vec![])]}),
		);
		for (height, expected) in [(None, count - 1), (Some(count), count)] {
			let row = rm.get_designation(Role::P2PNotary, height).await.unwrap();
			assert_eq!(row.block_index, expected);
			assert!(row.public_keys.is_empty());
			let calls = provider.take_requests();
			assert_eq!(calls.len(), 2);
			assert_eq!(calls[1].1[1], "getDesignatedByRole");
			assert_eq!(
				calls[1].1[2],
				json!([{"type":"Integer","value":"32"},{"type":"Integer","value":expected.to_string()}])
			);
		}
		assert!(rm.get_designation(Role::Oracle, Some(count + 1)).await.is_err());
		assert_eq!(provider.take_requests().len(), 1);
		provider.push_result("getblockcount", json!(0));
		assert!(rm.get_designation(Role::Oracle, None).await.is_err());
		assert_eq!(provider.take_requests().len(), 1);
	}

	#[tokio::test]
	async fn role_management_handles_block_count_above_i32_max() {
		let provider = MockProvider::new();
		provider.push_result("getblockcount", json!(u32::MAX));
		let client = RpcClient::new(provider);
		let rm = RoleManagement::new(Some(&client));

		assert_eq!(rm.resolve_height(Some(100)).await.unwrap(), 100);
		assert_eq!(rm.resolve_height(None).await.unwrap(), u32::MAX - 1);
	}
}
