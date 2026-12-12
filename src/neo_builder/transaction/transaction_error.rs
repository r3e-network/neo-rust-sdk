use crate::{
	codec::CodecError, crypto::CryptoError, neo_builder::BuilderError, neo_clients::ProviderError,
};
use thiserror::Error;

#[derive(Error, Debug, PartialEq, Clone)]
#[non_exhaustive]
pub enum TransactionError {
	#[error("Script format error: {0}")]
	ScriptFormat(String),
	#[error("Signer configuration error: {0}")]
	SignerConfiguration(String),
	#[error("Invalid nonce")]
	InvalidNonce,
	#[error("Invalid block")]
	InvalidBlock,
	#[error("Invalid transaction")]
	InvalidTransaction,
	#[error("Invalid witness condition")]
	InvalidWitnessCondition,
	#[error("Too many signers")]
	TooManySigners,
	#[error("Duplicate signer")]
	DuplicateSigner,
	#[error("No signers")]
	NoSigners,
	#[error("No script")]
	NoScript,
	#[error("Empty script")]
	EmptyScript,
	#[error("Invalid sender")]
	InvalidSender,
	#[error("Invalid state: {0}")]
	IllegalState(String),
	#[error("Transaction too large")]
	TxTooLarge,
	#[error("Transaction configuration error: {0}")]
	TransactionConfiguration(String),
	#[error("Codec error: {0}")]
	CodecError(#[from] CodecError),
	#[error("Crypto error: {0}")]
	CryptoError(#[from] CryptoError),
	#[error(transparent)]
	ProviderError(#[from] ProviderError),
	#[error("Insufficient funds")]
	InsufficientFunds,
	#[error("Invalid script")]
	InvalidScript,
	/// The node may still have received the transaction. Check the expected
	/// ID on another endpoint before deciding whether to resubmit.
	#[error(
		"Broadcast response contains a different transaction hash (expected {expected:#x}, received {actual:#x})"
	)]
	BroadcastHashMismatch { expected: primitive_types::H256, actual: primitive_types::H256 },
	/// The unsigned payload changed after submission. The submitted ID is still queryable.
	#[error(
		"Transaction changed after submission (submitted {submitted:#x}, current {current:#x})"
	)]
	TransactionChanged { submitted: primitive_types::H256, current: primitive_types::H256 },
	/// Waiting stopped before the transaction's inclusion could be determined.
	#[error("Timed out after {timeout:?} waiting for transaction {hash:#x}")]
	TrackingTimeout { hash: primitive_types::H256, timeout: std::time::Duration },
	/// The transaction cannot be submitted at the current chain height.
	/// This does not establish whether an earlier submission was included.
	#[error(
		"Cannot submit at height {current_height}. Expected {first_height} <= height < {valid_until_block}"
	)]
	OutsideValidityWindow { current_height: u32, first_height: u32, valid_until_block: u32 },
	/// All eligible blocks through the transaction's expiry were checked.
	#[error("Transaction {hash:#x} expired at block {valid_until_block} without being found")]
	TransactionExpired { hash: primitive_types::H256, valid_until_block: u32 },
	/// The selected block range ended before the transaction expired.
	#[error("Transaction {hash:#x} not found in blocks {first_block} through {last_block}")]
	NotIncluded { hash: primitive_types::H256, first_block: u32, last_block: u32 },
	#[error("Unknown transaction")]
	UnknownTransaction,
	#[error("Builder error: {0}")]
	BuilderError(#[from] BuilderError),
}
