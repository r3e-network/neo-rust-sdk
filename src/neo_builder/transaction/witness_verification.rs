//! Local checks for witnesses attached to a transaction.

use super::{
	Signer, Transaction, TransactionError, VerificationScript, Witness,
	invocation_script::decode_signatures, transaction::signing_payload,
};
use crate::{
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_config::NeoConstants,
	neo_crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt, Secp256r1Signature},
	neo_types::{ScriptHash, ScriptHashExtension, uint256_from_h256},
};
use primitive_types::H256;

/// Result for one signer, in transaction order. Contract execution requires a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WitnessVerification {
	/// The single signature matches the transaction and the network magic.
	SingleSignature,
	/// The required signatures match distinct keys in script order.
	MultiSignature {
		/// Required and verified signature count.
		threshold: usize,
		/// Number of public keys in the verification script.
		participants: usize,
	},
	/// No verification script was supplied. The node must look up the contract.
	DeployedContract,
	/// The script hash matches the signer. The node must evaluate the script.
	CustomScript,
}

impl WitnessVerification {
	/// Returns true only when this SDK verified the signatures locally.
	#[must_use]
	pub fn signatures_verified(self) -> bool {
		matches!(self, Self::SingleSignature | Self::MultiSignature { .. })
	}
}

fn invalid(index: usize, reason: impl std::fmt::Display) -> TransactionError {
	TransactionError::SignerConfiguration(format!("Witness {index}: {reason}"))
}

fn check_binding(index: usize, signer: &Signer, witness: &Witness) -> Result<(), TransactionError> {
	let script = witness.verification_script();
	let max = NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize;
	if script.len() > max || witness.invocation_script().len() > max {
		return Err(invalid(index, "witness script exceeds the size limit"));
	}
	if let Some(contract) = signer.as_contract_signer() {
		if !script.is_empty() {
			return Err(invalid(
				index,
				"deployed contract signer requires an empty verification script",
			));
		}
		let expected = super::witness::contract_invocation(contract.verify_params())
			.map_err(|e| invalid(index, e))?;
		if expected.to_array() != witness.invocation_script() {
			return Err(invalid(
				index,
				"invocation does not match the contract verification parameters",
			));
		}
	} else if script.is_empty() {
		if let Some(signer) = signer.as_account_signer() {
			let account = signer.account();
			if account.key_pair.is_some()
				|| account.verification_script.as_ref().is_some_and(|s| !s.script().is_empty())
			{
				return Err(invalid(index, "missing verification script for signing account"));
			}
		}
	} else if ScriptHash::from_script(script) != *signer.get_signer_hash() {
		return Err(invalid(index, "verification script does not match the signer"));
	}
	Ok(())
}

// Parse before an RPC so malformed standard invocations fail locally.
// A deferred contract or custom script never needs a signing payload.
enum Check {
	Deferred(WitnessVerification),
	Single(Secp256r1PublicKey, Secp256r1Signature),
	Multi(Vec<Secp256r1PublicKey>, Vec<Secp256r1Signature>),
}

impl Check {
	fn parse(index: usize, witness: &Witness) -> Result<Self, TransactionError> {
		let script = witness.verification_script();
		if script.is_empty() {
			return Ok(Self::Deferred(WitnessVerification::DeployedContract));
		}
		let signatures =
			|| decode_signatures(witness.invocation_script()).map_err(|e| invalid(index, e));
		if let Some(key) = VerificationScript::single_sig_key(script) {
			let [signature] = signatures()?
				.try_into()
				.map_err(|_| invalid(index, "expected exactly one signature"))?;
			return Ok(Self::Single(key, signature));
		}
		let Some((threshold, keys)) = VerificationScript::multi_sig_keys(script) else {
			return Ok(Self::Deferred(WitnessVerification::CustomScript));
		};
		VerificationScript::validate_distinct_keys(&keys).map_err(|e| invalid(index, e))?;
		let signatures = signatures()?;
		if signatures.len() != threshold {
			return Err(invalid(
				index,
				format!("expected {threshold} signatures, got {}", signatures.len()),
			));
		}
		Ok(Self::Multi(keys, signatures))
	}

	fn verify(self, index: usize, data: &[u8]) -> Result<WitnessVerification, TransactionError> {
		match self {
			Self::Deferred(result) => Ok(result),
			Self::Single(key, signature) => {
				key.verify(data, &signature).map_err(|_| {
					invalid(index, "signature does not match the transaction and network")
				})?;
				Ok(WitnessVerification::SingleSignature)
			},
			Self::Multi(keys, signatures) => {
				// Each signature must match a later participant. Never reorder
				// the received signatures or count the same key twice.
				let mut remaining = keys.iter();
				for (slot, sig) in signatures.iter().enumerate() {
					if !remaining.any(|key| key.verify(data, sig).is_ok()) {
						return Err(invalid(
							index,
							format!(
								"multisig signature {slot} does not match the transaction, network or participant order"
							),
						));
					}
				}
				Ok(WitnessVerification::MultiSignature {
					threshold: signatures.len(),
					participants: keys.len(),
				})
			},
		}
	}
}

impl<P: JsonRpcProvider + 'static> Transaction<'_, P> {
	/// Check a complete transaction locally, using the supplied network magic.
	/// Returns one result per signer. A successful result can include
	/// [WitnessVerification::DeployedContract] or [WitnessVerification::CustomScript].
	/// These require node verification. This does not check block height,
	/// fee sufficiency or application execution.
	pub fn verify_witnesses(
		&self,
		network_magic: u32,
	) -> Result<Vec<WitnessVerification>, TransactionError> {
		let (_, hash) = self.prepare_broadcast()?;
		self.check_bindings()?;
		let data = signing_payload(uint256_from_h256(&hash), network_magic);
		self.witnesses
			.iter()
			.enumerate()
			.map(|(i, w)| Check::parse(i, w)?.verify(i, &data))
			.collect()
	}

	fn check_bindings(&self) -> Result<(), TransactionError> {
		if self.witnesses.len() > self.signers.len() {
			return Err(TransactionError::SignerConfiguration(
				"More witnesses than signers".into(),
			));
		}
		for (index, (signer, witness)) in self.signers.iter().zip(&self.witnesses).enumerate() {
			check_binding(index, signer, witness)?;
		}
		Ok(())
	}

	// Before another wallet signs, reject stale signatures already on the transaction.
	pub(super) fn check_existing_witnesses(&self, data: &[u8]) -> Result<(), TransactionError> {
		self.check_bindings()?;
		for (index, witness) in self.witnesses.iter().enumerate() {
			Check::parse(index, witness)?.verify(index, data)?;
		}
		Ok(())
	}

	pub(crate) async fn prepare_for_network(
		&self,
		client: &RpcClient<P>,
	) -> Result<(Vec<u8>, H256, u32), TransactionError> {
		let (bytes, hash) = self.prepare_broadcast()?;
		self.check_bindings()?;
		let checks = self
			.witnesses
			.iter()
			.enumerate()
			.map(|(index, witness)| Check::parse(index, witness))
			.collect::<Result<Vec<_>, _>>()?;
		if checks.iter().any(|c| !matches!(c, Check::Deferred(_))) {
			// Use the destination client even when the transaction holds a different one.
			let magic = client.network().await?;
			let data = signing_payload(uint256_from_h256(&hash), magic);
			for (index, check) in checks.into_iter().enumerate() {
				check.verify(index, &data)?;
			}
		} else {
			client.verify_expected_network().await?;
		}
		if let Some((index, script)) =
			super::policy::committee_signer(client, &self.attributes, &self.signers).await?
			&& self.witnesses[index].verification_script() != script.script()
		{
			return Err(invalid(index, "missing committee verification script"));
		}
		Ok((bytes, hash, self.first_inclusion_block(client).await?))
	}
}
