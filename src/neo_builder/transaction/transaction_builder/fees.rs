use super::super::witness::contract_witness;
use super::{GAS_TOKEN_HASH, TransactionBuilder};
use crate::neo_builder::transaction::gas_estimator::parse_gas_consumed;
use crate::neo_builder::transaction::{
	Signer, Transaction, TransactionError, VerificationScript, Witness, WitnessExt,
};
use crate::neo_types::{ContractParameter, ContractParameterExt, ScriptHash};
use crate::{
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_config::{NEOCONFIG, NeoConstants},
	neo_crypto::{KeyPairExt, Secp256r1PublicKey, Secp256r1PublicKeyExt},
	neo_protocol::{Account, AccountTrait},
};
use once_cell::sync::Lazy;
use std::iter::Iterator;

impl<'a, P: JsonRpcProvider + 'static> TransactionBuilder<'a, P> {
	pub(super) async fn get_system_fee(
		&self,
		require_transfer_success: bool,
	) -> Result<i64, TransactionError> {
		let script = self.script.as_ref().ok_or_else(|| TransactionError::NoScript)?;

		let client = self
			.client
			.ok_or_else(|| TransactionError::IllegalState("Client is not set".to_string()))?;

		let response = client
			.invoke_script_bytes(script, &self.signers)
			.await
			.map_err(TransactionError::ProviderError)?;

		// Inspect the same execution used for pricing. A single transfer
		// needs a positive response even if generic fault transmission is enabled.
		if require_transfer_success {
			response
				.require_transfer_success()
				.map_err(|e| TransactionError::TransactionConfiguration(e.to_string()))?;
		}

		// Check if the VM execution resulted in a fault
		if response.has_state_fault() {
			// Get the current configuration for allowing transmission on fault.
			//
			// Prefer a per-builder override when set; otherwise fall back to the global `NEOCONFIG`.
			let allows_fault = match self.allows_transmission_on_fault {
				Some(allows_fault) => allows_fault,
				None => {
					NEOCONFIG
						.lock()
						.map_err(|_| {
							TransactionError::IllegalState("Failed to lock NEOCONFIG".to_string())
						})?
						.allows_transmission_on_fault
				},
			};

			// If transmission on fault is not allowed, return an error
			if !allows_fault {
				return Err(TransactionError::TransactionConfiguration(format!(
					"The vm exited due to the following exception: {}",
					response.exception.clone().unwrap_or_else(|| "Unknown exception".to_string())
				)));
			}
			// Otherwise, we continue with the transaction despite the fault
		}

		let base = parse_gas_consumed(&response.gas_consumed)?;
		if response.has_state_fault() || self.system_margin_percent == 0 {
			return Ok(base);
		}
		checked_fee(base, crate::sdk::fee::fee_margin(base as u64, self.system_margin_percent))
	}

	pub(super) async fn get_network_fee(
		client: &RpcClient<P>,
		tx: &mut Transaction<'a, P>,
		mut committee: Option<(usize, VerificationScript)>,
	) -> Result<i64, TransactionError> {
		tx.witnesses.reserve(tx.signers.len());
		for (index, signer) in tx.signers.iter().enumerate() {
			let witness = match committee.take_if(|(slot, _)| *slot == index) {
				Some((_, script)) => Witness::from_scripts(vec![], script.into_script()),
				None => fee_estimate_witness(signer)?.into_witness(),
			};
			tx.witnesses.push(witness);
		}

		let tx_bytes = tx.try_to_array().map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to serialize transaction for network fee calculation: {}",
				err
			))
		})?;
		tx.witnesses.clear();
		if tx_bytes.len() > NeoConstants::MAX_TRANSACTION_SIZE as usize {
			return Err(TransactionError::TxTooLarge);
		}
		let fee = client.calculate_network_fee_bytes(&tx_bytes).await?;
		Ok(fee.network_fee)
	}

	// Simulation and fee callbacks use exactly the same GAS result checks.
	pub(crate) async fn fee_payer_balance(
		client: &RpcClient<P>,
		account: &ScriptHash,
	) -> Result<num_bigint::BigInt, TransactionError> {
		let result = client
			.invoke_function(
				&GAS_TOKEN_HASH,
				Self::BALANCE_OF_FUNCTION.to_string(),
				vec![ContractParameter::h160(account)],
				None,
			)
			.await
			.map_err(TransactionError::ProviderError)?;
		if result.has_state_fault() {
			return Err(TransactionError::IllegalState(format!(
				"GAS balanceOf failed ({:?}): {}",
				result.state,
				result.exception.as_deref().unwrap_or("no VM exception supplied")
			)));
		}
		let [balance] = result.stack.as_slice() else {
			return Err(TransactionError::IllegalState(format!(
				"GAS balanceOf expected one integer, received {} results",
				result.stack.len()
			)));
		};
		crate::neo_contract::decode_token_integer(balance, "GAS balanceOf")
			.map_err(|err| TransactionError::IllegalState(err.to_string()))
	}
}

/// A public key of the standard 33-byte compressed form. It only lends a
/// verification script of the right encoded shape to a fee quote; it is never a
/// trust root and signs nothing.
pub(super) const ESTIMATED_PUBLIC_KEY: &str =
	"02ec143f00b88524caf36a0121c2de09eef0519ddbe1c710a00f0e2663201ee4c0";
static SIZING_PUBLIC_KEY: Lazy<Secp256r1PublicKey> = Lazy::new(|| {
	Secp256r1PublicKey::from_encoded(ESTIMATED_PUBLIC_KEY)
		.expect("ESTIMATED_PUBLIC_KEY is a valid encoded public key")
});

pub(super) fn checked_fee(base_fee: i64, additional: u64) -> Result<i64, TransactionError> {
	if base_fee < 0 {
		return Err(TransactionError::IllegalState("Node returned a negative fee".into()));
	}
	base_fee
		.checked_add_unsigned(additional)
		.ok_or_else(|| TransactionError::IllegalState("Fee calculation overflowed i64".into()))
}

/// Returns the transaction expiry index for a block count and validity window.
///
/// The current height is one less than the count. Limit the requested window
/// to the network maximum before calling this function. Empty chains, a zero
/// window and indices above u32::MAX are rejected.
pub fn checked_valid_until_block(
	block_count: u32,
	increment: u32,
) -> Result<u32, TransactionError> {
	let height = block_count.checked_sub(1).ok_or_else(|| {
		TransactionError::IllegalState(
			"Cannot calculate transaction expiry on an empty chain".into(),
		)
	})?;
	if increment == 0 {
		return Err(TransactionError::IllegalState(
			"Transaction validity increment must be at least 1".into(),
		));
	}
	height.checked_add(increment).ok_or_else(|| {
		TransactionError::IllegalState("valid_until_block calculation overflowed u32".into())
	})
}

/// The witness an unsigned transaction carries for one signer when the node
/// prices it with `calculatenetworkfee`.
#[derive(Debug, Clone)]
pub(crate) enum PricedWitness {
	/// The signer's own verification script. The quoted fee is the one the signed
	/// transaction pays.
	Actual(Witness),
	/// A standard single-signature script, or a multi-sig script of the account's
	/// own participant count and threshold, built for a signer whose real
	/// verification script is not held locally. The fee is exact for an account
	/// verified by such a script, and differs for a signer verified by any other
	/// script.
	StandardSize(Witness),
}

impl PricedWitness {
	/// Whether the witness is the signer's own verification script.
	pub(crate) fn is_actual(&self) -> bool {
		matches!(self, PricedWitness::Actual(_))
	}

	/// The witness to attach to the unsigned transaction.
	pub(crate) fn into_witness(self) -> Witness {
		match self {
			PricedWitness::Actual(witness) | PricedWitness::StandardSize(witness) => witness,
		}
	}
}

/// The standard single-signature witness for a signer with no local key
/// material: an empty invocation script and the verification script of
/// [`SIZING_PUBLIC_KEY`].
fn standard_signature_witness() -> Witness {
	Witness::from_scripts(
		vec![],
		VerificationScript::from_public_key(&SIZING_PUBLIC_KEY).script().to_vec(),
	)
}

/// The multi-sig verification script of `account`, built from
/// participant-count many keys of the standard encoded shape. The network fee
/// depends on the participant count and the threshold, which are the account's
/// own, not on which keys take part.
fn standard_size_multi_sig_verification_script(
	account: &Account,
) -> Result<VerificationScript, TransactionError> {
	let nr_of_participants = account.get_nr_of_participants().map_err(|err| {
		TransactionError::IllegalState(format!("Failed to get number of participants: {err}"))
	})?;

	// A multi-sig verification script spends 35 bytes per key and no witness
	// script may exceed MAX_WITNESS_SCRIPT_SIZE. A larger participant count
	// cannot describe an account the chain accepts, so it must not drive an
	// allocation.
	const BYTES_PER_KEY: usize = 35;
	// Two PUSHINT8 instructions at the maximum count and the syscall.
	const SCRIPT_OVERHEAD: usize = 9;
	let max_participants =
		(NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize - SCRIPT_OVERHEAD) / BYTES_PER_KEY;
	if nr_of_participants as usize > max_participants {
		return Err(TransactionError::IllegalState(format!(
			"Account has {} multi-sig participants; a verification script holds at most {}",
			nr_of_participants, max_participants
		)));
	}
	let threshold_value = account.get_signing_threshold().map_err(|err| {
		TransactionError::IllegalState(format!("Failed to get signing threshold: {err}"))
	})?;
	if threshold_value == 0 || threshold_value > nr_of_participants {
		return Err(TransactionError::IllegalState(format!(
			"Invalid signing threshold {threshold_value} for {nr_of_participants} participants"
		)));
	}
	let signing_threshold = u8::try_from(threshold_value).map_err(|_| {
		TransactionError::IllegalState("Signing threshold value out of range for u8".to_string())
	})?;

	let mut pub_keys: Vec<Secp256r1PublicKey> =
		std::iter::repeat_with(|| SIZING_PUBLIC_KEY.clone())
			.take(nr_of_participants as usize)
			.collect();
	Ok(VerificationScript::from_multi_sig(&mut pub_keys[..], signing_threshold))
}

/// The witness an unsigned transaction carries for `signer` when the node
/// prices it with `calculatenetworkfee`.
///
/// The network fee includes the verification cost of every witness, so the priced
/// transaction carries one witness per signer. A contract signer contributes the
/// invocation script derived from its parameters. An account contributes its
/// own verification script, or the script of its key. When neither is held, the
/// witness is a [`PricedWitness::StandardSize`]: the multi-sig script of the
/// account's participant count and threshold, or a standard single-signature
/// script for an account or transaction signer without that information.
pub(crate) fn fee_estimate_witness(signer: &Signer) -> Result<PricedWitness, TransactionError> {
	match signer {
		Signer::ContractSigner(contract_signer) => {
			let witness = contract_witness(contract_signer.verify_params()).map_err(|err| {
				TransactionError::IllegalState(format!("Failed to create contract witness: {err}"))
			})?;
			Ok(PricedWitness::Actual(witness))
		},
		Signer::AccountSigner(account_signer) => {
			let account = account_signer.account();
			if let Some(script) = account.verification_script() {
				return Ok(PricedWitness::Actual(Witness::from_scripts(
					vec![],
					script.script().to_vec(),
				)));
			}
			if let Some(key_pair) = account.key_pair() {
				return Ok(PricedWitness::Actual(Witness::from_scripts(
					vec![],
					VerificationScript::from_public_key(&key_pair.public_key_ref())
						.script()
						.to_vec(),
				)));
			}
			let script =
				if account.signing_threshold.is_some() || account.nr_of_participants.is_some() {
					standard_size_multi_sig_verification_script(account).map_err(|err| {
						TransactionError::IllegalState(format!(
							"Failed to create multi-sig verification script: {err}"
						))
					})?
				} else {
					return Ok(PricedWitness::StandardSize(standard_signature_witness()));
				};
			Ok(PricedWitness::StandardSize(Witness::from_scripts(vec![], script.script().to_vec())))
		},
		// A transaction signer carries no account to derive a verification
		// script from, so it is priced as a standard single-signature account.
		Signer::TransactionSigner(_) => {
			Ok(PricedWitness::StandardSize(standard_signature_witness()))
		},
	}
}
