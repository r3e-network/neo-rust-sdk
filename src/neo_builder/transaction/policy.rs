//! Node-dependent checks shared by transaction construction and submission.

use super::{
	Signer, Transaction, TransactionAttribute, TransactionAttributeExt, TransactionError,
	VerificationScript,
};
use crate::{
	neo_clients::{APITrait, JsonRpcProvider, ProviderError, RpcClient},
	neo_config::NeoConstants,
	neo_crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt},
};

impl<P: JsonRpcProvider> RpcClient<P> {
	/// Resolve the last usable block for a new transaction using the
	/// endpoint's cached version and a fresh block count. This is an
	/// absolute height, not a duration in blocks.
	pub async fn get_max_valid_until_block(&self) -> Result<u32, TransactionError> {
		self.get_valid_until_block(u32::MAX).await
	}

	/// Calculate an absolute expiry up to `desired_increment` blocks ahead
	/// of the current height, capped by the node's reported maximum.
	pub async fn get_valid_until_block(
		&self,
		desired_increment: u32,
	) -> Result<u32, TransactionError> {
		if desired_increment == 0 {
			return Err(TransactionError::IllegalState(
				"Transaction validity increment must be at least 1".into(),
			));
		}
		let increment = desired_increment
			.min(self.node_version_ref().await?.protocol.max_valid_until_block_increment);
		super::checked_valid_until_block(self.get_block_count().await?, increment)
	}

	/// Fetch the current committee and derive its majority multisig script.
	/// A high-priority transaction needs this account among its signers.
	/// The result is not cached because committee membership can change.
	pub async fn get_committee_verification_script(
		&self,
	) -> Result<VerificationScript, ProviderError> {
		self.verify_expected_network().await?;
		let members = self.get_committee().await?;
		// The script contains 35 bytes per compressed key plus the two
		// integers and CheckMultisig syscall. Check the final encoding below.
		let max = NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize / 35;
		if members.is_empty() || members.len() > max {
			return Err(ProviderError::ParseError(format!(
				"Invalid getcommittee member count {}, expected 1 through {max}",
				members.len()
			)));
		}
		let mut keys = Vec::with_capacity(members.len());
		for (i, key) in members.iter().enumerate() {
			let digits = key.strip_prefix("0x").or_else(|| key.strip_prefix("0X")).unwrap_or(key);
			let mut bytes = [0; 33];
			let malformed =
				|| ProviderError::ParseError(format!("Invalid getcommittee key at index {i}"));
			hex::decode_to_slice(digits, &mut bytes).map_err(|_| malformed())?;
			keys.push(
				<Secp256r1PublicKey as Secp256r1PublicKeyExt>::from_bytes(&bytes)
					.map_err(|_| malformed())?,
			);
		}
		let threshold = (keys.len() / 2 + 1) as u8;
		let script =
			VerificationScript::try_from_multi_sig(&mut keys, threshold).map_err(|err| {
				ProviderError::ParseError(format!("Invalid getcommittee result: {err}"))
			})?;
		if script.script().len() > NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize {
			return Err(ProviderError::ParseError(
				"Committee script exceeds the witness size limit".into(),
			));
		}
		Ok(script)
	}
}

// Return the actual script for fee estimation, even when the signer
// carries only a script hash. A member's own key is not the committee.
pub(super) async fn committee_signer<P: JsonRpcProvider>(
	client: &RpcClient<P>,
	attributes: &[TransactionAttribute],
	signers: &[Signer],
) -> Result<Option<(usize, VerificationScript)>, TransactionError> {
	if !attributes.contains(&TransactionAttribute::HighPriority) {
		return Ok(None);
	}
	let script = client.get_committee_verification_script().await?;
	let hash = script.hash();
	let index = signers
		.iter()
		.position(|s| *s.get_signer_hash() == hash && s.as_contract_signer().is_none())
		.ok_or_else(|| {
			TransactionError::IllegalState(format!(
				"HighPriority requires the current committee account {hash:#x} as a signer"
			))
		})?;
	Ok(Some((index, script)))
}

pub(super) fn check_version(version: u8) -> Result<(), TransactionError> {
	if version != NeoConstants::CURRENT_TX_VERSION {
		return Err(TransactionError::TransactionConfiguration(format!(
			"Unsupported transaction version {version}. Expected {}",
			NeoConstants::CURRENT_TX_VERSION
		)));
	}
	Ok(())
}

// A complete transaction can enter the mempool when the *current* height
// has reached NotValidBefore, and it expires when height reaches VUB.
pub(super) fn check_window(
	attributes: &[TransactionAttribute],
	valid_until: u32,
	max_increment: u32,
) -> Result<std::ops::Range<u32>, TransactionError> {
	if valid_until == 0 {
		return Err(TransactionError::InvalidBlock);
	}
	if max_increment == 0 {
		return Err(TransactionError::TransactionConfiguration(
			"Maximum validity increment must be positive".into(),
		));
	}
	let mut earliest = valid_until.saturating_sub(max_increment);
	for start in attributes.iter().filter_map(TransactionAttributeExt::get_height) {
		if *start >= valid_until {
			return Err(TransactionError::TransactionConfiguration(format!(
				"NotValidBefore {start} must be below ValidUntilBlock {valid_until}"
			)));
		}
		earliest = earliest.max(*start);
	}
	Ok(earliest..valid_until)
}

impl<P: JsonRpcProvider + 'static> Transaction<'_, P> {
	/// Return the range of current chain heights at which a complete
	/// transaction can be submitted, based on the supplied maximum
	/// validity increment, NotValidBefore and ValidUntilBlock.
	///
	/// The lower bound is inclusive. The upper bound is exclusive because
	/// the next block can still include the transaction when the current
	/// height is one less than ValidUntilBlock. This is an offline height
	/// check only. It does not check the transaction's signatures or fees.
	pub fn validity_window(
		&self,
		max_increment: u32,
	) -> Result<std::ops::Range<u32>, TransactionError> {
		check_window(&self.attributes, self.valid_until_block, max_increment)
	}

	// Reuse the count as the first possible inclusion block when tracking.
	pub(super) async fn first_inclusion_block(
		&self,
		client: &RpcClient<P>,
	) -> Result<u32, TransactionError> {
		let count = client.get_block_count().await?;
		let height = count.checked_sub(1).ok_or(TransactionError::InvalidBlock)?;
		// A custom script can be submitted through an unpinned client
		// without getversion. Never substitute the global default for an
		// unknown node policy in this case.
		let window =
			self.validity_window(client.reported_validity_increment().unwrap_or(u32::MAX))?;
		if !window.contains(&height) {
			return Err(TransactionError::OutsideValidityWindow {
				current_height: height,
				first_height: window.start,
				valid_until_block: window.end,
			});
		}
		Ok(count)
	}
}
