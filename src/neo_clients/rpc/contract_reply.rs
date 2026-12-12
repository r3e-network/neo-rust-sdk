//! Wire checks shared by typed lookups and the production cache.
use super::{JsonRpcProvider, RpcClient};
use crate::{
	ContractManifest, ContractNef, ContractState, NativeContractState,
	neo_clients::ProviderError,
	neo_protocol::{deserialize_rpc_script_hash, parse_rpc_script_hash},
	neo_types::ScriptHashExtension,
};
use primitive_types::H160;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

// The public model accepts partially populated offline documents. RPC replies
// must provide both identifiers, even when the caller queried only one.
#[derive(Deserialize)]
struct Reply {
	id: i32,
	#[serde(deserialize_with = "deserialize_rpc_script_hash")]
	hash: H160,
	#[serde(default, rename = "updatecounter")]
	update_counter: u16,
	nef: ContractNef,
	manifest: ContractManifest,
}

impl Reply {
	// Native contracts use a zero sender and checksum. Updated user contracts
	// cannot be checked this way because their current NEF may have changed.
	fn check_native_hash(&self) -> Result<(), ProviderError> {
		let expected = crate::neo_contract::native_contract_hash(&self.manifest.name)
			.map_err(|e| ProviderError::ParseError(e.to_string()))?;
		if self.hash != expected {
			return Err(ProviderError::ParseError(format!(
				"Native contract ID {} has hash {:#x}, expected {expected:#x} for its manifest name",
				self.id, self.hash
			)));
		}
		Ok(())
	}
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Lookup<'a> {
	Hash(H160),
	Id(i32),
	Native(&'a str),
}

impl Serialize for Lookup<'_> {
	fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		match self {
			Self::Hash(hash) => serializer.serialize_str(&hash.to_hex()),
			Self::Id(id) => serializer.serialize_i32(*id),
			Self::Native(name) => serializer.serialize_str(name),
		}
	}
}

impl<'a> Lookup<'a> {
	fn parse(param: Option<&'a Value>) -> Result<Self, ProviderError> {
		if let Some(Value::String(text)) = param {
			if let Some(hash) = parse_rpc_script_hash(text) {
				return Ok(Self::Hash(hash));
			}
			if let Ok(id) = text.parse::<i32>() {
				return Ok(Self::Id(id));
			}
			if let Ok(hash) = H160::from_address(text) {
				return Ok(Self::Hash(hash));
			}
			return Ok(Self::Native(text));
		}
		let id = param
			.and_then(Value::as_i64)
			.and_then(|n| i32::try_from(n).ok())
			.ok_or_else(|| ProviderError::ParseError("Invalid contract identifier".into()))?;
		Ok(Self::Id(id))
	}

	fn check(self, reply: &Reply) -> Result<(), ProviderError> {
		let error = match self {
			Self::Hash(hash) if reply.hash != hash => {
				format!("Requested contract hash {hash:#x}, received {:#x}", reply.hash)
			},
			Self::Id(id) if reply.id != id => {
				format!("Requested contract ID {id}, received {}", reply.id)
			},
			Self::Native(name)
				if reply.id >= 0
					|| name.trim().is_empty()
					|| !reply.manifest.name.eq_ignore_ascii_case(name) =>
			{
				format!(
					"Expected native contract {name}, received contract ID {} named {}",
					reply.id, reply.manifest.name
				)
			},
			_ if reply.id < 0 => return reply.check_native_hash(),
			_ => return Ok(()),
		};
		Err(ProviderError::ParseError(error))
	}
}

pub(crate) fn validate_contract(params: &[Value], value: &Value) -> Result<(), ProviderError> {
	let lookup = Lookup::parse(params.first())?;
	lookup.check(&Reply::deserialize(value)?)
}

fn check_native_list(replies: &[Reply]) -> Result<(), ProviderError> {
	let mut ids = HashSet::with_capacity(replies.len());
	let mut hashes = HashSet::with_capacity(replies.len());
	let mut names = HashSet::with_capacity(replies.len());
	for state in replies {
		let name = &state.manifest.name;
		if state.id >= 0 || name.trim().is_empty() {
			return Err(ProviderError::ParseError(
				"Expected a negative native contract ID and nonempty name".into(),
			));
		}
		state.check_native_hash()?;
		if !ids.insert(state.id)
			|| !hashes.insert(state.hash)
			|| !names.insert(name.to_ascii_lowercase())
		{
			return Err(ProviderError::ParseError(
				"Duplicate native contract ID, hash or name".into(),
			));
		}
	}
	Ok(())
}

pub(crate) fn validate_native_contracts(value: &Value) -> Result<(), ProviderError> {
	check_native_list(&Vec::<Reply>::deserialize(value)?)
}

impl<P: JsonRpcProvider> RpcClient<P> {
	pub(super) async fn request_contract(
		&self,
		lookup: Lookup<'_>,
	) -> Result<ContractState, ProviderError> {
		if let Lookup::Native(name) = lookup
			&& name.trim().is_empty()
		{
			return Err(ProviderError::ParseError("Expected a native contract name".into()));
		}
		let reply: Reply = self.request("getcontractstate", [lookup]).await?;
		lookup.check(&reply)?;
		Ok(ContractState::new(
			reply.id,
			i32::from(reply.update_counter),
			reply.hash,
			reply.nef,
			reply.manifest,
		))
	}

	pub(super) async fn request_native_contracts(
		&self,
	) -> Result<Vec<NativeContractState>, ProviderError> {
		let replies: Vec<Reply> = self.request("getnativecontracts", Vec::<u32>::new()).await?;
		check_native_list(&replies)?;
		Ok(replies
			.into_iter()
			.map(|state| NativeContractState::new(state.id, state.hash, state.nef, state.manifest))
			.collect())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{APITrait, MockProvider};
	use serde_json::json;

	fn state(id: i32, hash: H160, name: &str) -> Value {
		json!({"id":id, "hash":hash,"nef":{}, "manifest":{"name":name,"abi":{"methods":[],"events":[]}}})
	}

	#[tokio::test]
	async fn contract_replies_require_explicit_fixed_width_identifiers() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H160::from_low_u64_be(1);
		let good = state(1, hash, "Demo");
		for value in
			[json!("01"), json!("0x01"), json!(""), json!(format!("0x{hash:#x}")), json!(null)]
		{
			let mut bad = good.clone();
			bad["hash"] = value;
			provider.push_result("getcontractstate", bad);
			assert!(client.get_contract_state(hash).await.is_err());
			assert!(client.get_contract_state_by_id(1).await.is_err());
		}
		for field in ["hash", "id"] {
			let mut bad = good.clone();
			bad.as_object_mut().unwrap().remove(field);
			provider.push_result("getcontractstate", bad);
			assert!(client.get_contract_state(hash).await.is_err());
			assert!(client.get_contract_state_by_id(1).await.is_err());
		}
		for counter in [-1, 65536] {
			let mut bad = good.clone();
			bad["updatecounter"] = json!(counter);
			provider.push_result("getcontractstate", bad);
			assert!(client.get_contract_state(hash).await.is_err());
		}
		provider.push_result("getcontractstate", good);
		assert_eq!(client.get_contract_state(hash).await.unwrap().id, 1);
	}

	#[tokio::test]
	async fn native_contract_identity_and_list_are_unambiguous() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		assert!(client.get_native_contract_state(" ").await.is_err());
		assert!(provider.take_requests().is_empty());
		let hash = crate::neo_contract::native_contract_hash("NeoToken").unwrap();
		let other = crate::neo_contract::native_contract_hash("GasToken").unwrap();
		let first = state(-5, hash, "NeoToken");
		provider.push_result("getcontractstate", first.clone());
		assert_eq!(client.get_native_contract_state("neotoken").await.unwrap().hash, hash);
		assert!(client.get_native_contract_state("GasToken").await.is_err());
		provider.push_result("getcontractstate", state(-5, other, "NeoToken"));
		assert!(client.get_native_contract_state("NeoToken").await.is_err());
		assert!(client.get_contract_state_by_id(-5).await.is_err());
		assert!(client.get_contract_state(other).await.is_err());
		assert!(validate_native_contracts(&json!([state(-5, other, "NeoToken")])).is_err());
		provider.push_result("getcontractstate", state(5, hash, "NeoToken"));
		assert!(client.get_native_contract_state("NeoToken").await.is_err());
		for bad in [
			state(-5, other, "GasToken"),
			state(-6, hash, "GasToken"),
			state(-6, other, "NEOTOKEN"),
			state(-6, other, " "),
			state(1, other, "Demo"),
		] {
			let list = json!([first, bad]);
			assert!(validate_native_contracts(&list).is_err());
			provider.push_result("getnativecontracts", list);
			assert!(client.get_native_contracts().await.is_err());
		}
		provider.push_result("getnativecontracts", json!([first, state(-6, other, "GasToken")]));
		let list = client.get_native_contracts().await.unwrap();
		assert_eq!(list.iter().map(|item| item.id).collect::<Vec<_>>(), [-5, -6]);
	}

	#[test]
	fn contract_selectors_match_the_same_state_without_changing_byte_order() {
		let hash = crate::neo_contract::native_contract_hash("NeoToken").unwrap();
		let reply = state(-5, hash, "NeoToken");
		for selector in [
			json!(hash),
			json!(hash.to_hex()),
			json!(hash.to_address()),
			json!(-5),
			json!("-5"),
			json!("NEOTOKEN"),
		] {
			validate_contract(&[selector], &reply).unwrap();
		}
		for selector in [
			json!(null),
			json!(H160::zero()),
			json!(H160::zero().to_address()),
			json!(-6),
			json!(i64::MAX),
			json!("GasToken"),
		] {
			assert!(validate_contract(&[selector], &reply).is_err());
		}
	}
}
