//! Treasury native contract for Neo N3.
//!
//! The Treasury contract manages treasury funds in the Neo N3 blockchain.
//! It was introduced in Neo 3.9 (HF_Faun) and implements NEP-26, NEP-27, and NEP-30 standards.
//!
//! The Treasury contract can receive NEP-17 and NEP-11 tokens and is controlled
//! by the committee.

use async_trait::async_trait;
use primitive_types::H160;
use serde::{Deserialize, Serialize};

use crate::{
	neo_builder::Signer,
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::{ContractError, SmartContractTrait, simulate_contract_verify},
	neo_types::{
		ScriptHash,
		serde_with_utils::{deserialize_script_hash, serialize_script_hash},
	},
};

/// The Treasury native contract for managing treasury funds.
///
/// Available from HF_Faun. Treasury supports NEP-26 (NEP-11 payments),
/// NEP-27 (NEP-17 payments) and NEP-30 (contract witness verification).
/// Anyone can send tokens to Treasury. Its verifier checks for the
/// committee witness when Treasury is used as a signer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreasuryContract<'a, P: JsonRpcProvider> {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	script_hash: ScriptHash,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
}

impl<'a, P: JsonRpcProvider + 'static> TreasuryContract<'a, P> {
	/// The name of the Treasury contract.
	pub const NAME: &'static str = "Treasury";

	/// Creates a new Treasury contract instance.
	pub fn new(provider: Option<&'a RpcClient<P>>) -> Self {
		Self { script_hash: Self::calc_native_contract_hash_unchecked(Self::NAME), provider }
	}

	/// Simulate Treasury verification without supplying any signers.
	/// This normally returns `false`. Use [Self::verify_with_signers] to
	/// model a transaction that includes the committee.
	pub async fn verify(&self) -> Result<bool, ContractError> {
		self.verify_with_signers(vec![]).await
	}

	/// Simulate the committee witness check using the supplied signer scopes.
	/// A positive result describes the hypothetical signer context only.
	/// No signatures are collected or authenticated.
	pub async fn verify_with_signers(&self, signers: Vec<Signer>) -> Result<bool, ContractError> {
		let client = self.provider.ok_or_else(|| {
			ContractError::ProviderNotSet("Treasury verification requires an RPC client".into())
		})?;
		simulate_contract_verify(client, self.script_hash, vec![], signers).await
	}

	/// Gets the supported standards of the Treasury contract.
	///
	/// # Returns
	///
	/// A list of supported standards: NEP-26, NEP-27, NEP-30
	pub fn supported_standards() -> Vec<&'static str> {
		vec!["NEP-26", "NEP-27", "NEP-30"]
	}
}

#[async_trait]
impl<'a, P: JsonRpcProvider> SmartContractTrait<'a> for TreasuryContract<'a, P> {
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

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::MockProvider;

	#[test]
	fn test_treasury_contract_name() {
		assert_eq!(TreasuryContract::<MockProvider>::NAME, "Treasury");
	}

	#[test]
	fn test_treasury_supported_standards() {
		let standards = TreasuryContract::<MockProvider>::supported_standards();
		assert!(standards.contains(&"NEP-26"));
		assert!(standards.contains(&"NEP-27"));
		assert!(standards.contains(&"NEP-30"));
	}

	#[tokio::test]
	async fn treasury_simulates_verification_without_assuming_a_committee_signer() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let treasury = TreasuryContract::new(Some(&client));
		provider.push_result(
			"invokecontractverify",
			serde_json::json!({
				"gasconsumed":"30","state":"HALT","stack":[{"type":"Boolean","value":false}]
			}),
		);
		assert!(!treasury.verify().await.unwrap());
		provider
			.assert_request(
				"invokecontractverify",
				serde_json::json!(["156326f25b1b5d839a4d326aeaa75383c9563ac1", [], []]),
			)
			.unwrap();
	}

	#[tokio::test]
	async fn treasury_distinguishes_vm_errors_from_rejection_and_closes_sessions() {
		use crate::neo_builder::AccountSigner;
		use serde_json::json;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let treasury = TreasuryContract::new(Some(&client));
		let account = H160::repeat_byte(1);
		let signer = AccountSigner::called_by_entry_hash160(account).unwrap();
		for (state, stack, expected) in [
			("HALT", json!([{"type":"Boolean","value":true}]), "accepted"),
			("HALT", json!([{"type":"Boolean","value":false}]), "rejected"),
			("FAULT", json!([{"type":"Boolean","value":true}]), "fault"),
			("HALT", json!([{"type":"Integer","value":"1"}]), "type"),
			("HALT", json!([]), "arity"),
			(
				"HALT",
				json!([{"type":"Boolean","value":true},{"type":"Boolean","value":false}]),
				"arity",
			),
		] {
			provider.push_result(
				"invokecontractverify",
				json!({"gasconsumed":"30","state":state,"stack":stack,"session":"test-session"}),
			);
			provider.push_result("terminatesession", json!(true));
			let result = treasury.verify_with_signers(vec![signer.clone().into()]).await;
			let actual = match result {
				Ok(true) => "accepted",
				Ok(false) => "rejected",
				Err(ContractError::InvocationFailed(_)) => "fault",
				Err(ContractError::UnexpectedReturnType(_)) => "type",
				Err(ContractError::InvalidResponse(_)) => "arity",
				Err(e) => panic!("{e}"),
			};
			assert_eq!(actual, expected);
			provider
				.assert_request(
					"invokecontractverify",
					json!([
						"156326f25b1b5d839a4d326aeaa75383c9563ac1", [],
						[{"account":account,"scopes":"CalledByEntry","allowedcontracts":[],"allowedgroups":[],"rules":[]}]
					]),
				)
				.unwrap();
			provider.assert_request("terminatesession", json!(["test-session"])).unwrap();
		}
		assert!(matches!(
			TreasuryContract::<MockProvider>::new(None).verify().await,
			Err(ContractError::ProviderNotSet(_))
		));
	}

	#[test]
	fn test_treasury_contract_hash() {
		let treasury = TreasuryContract::<MockProvider>::new(None);
		assert_eq!(hex::encode(treasury.script_hash()), "156326f25b1b5d839a4d326aeaa75383c9563ac1");
	}
}
