use std::hash::{Hash, Hasher};

use thiserror::Error;

#[derive(Error, Debug, PartialEq, Eq, Clone)]
#[non_exhaustive]
pub enum CodecError {
	#[error("Invalid passphrase: {0}")]
	InvalidPassphrase(String),
	#[error("Invalid format")]
	InvalidFormat,
	#[error("Index out of bounds: {0}")]
	IndexOutOfBounds(String),
	#[error("Invalid encoding: {0}")]
	InvalidEncoding(String),
	#[error("Invalid op code")]
	InvalidOpCode,
	#[error("invalid opcode byte: {0}")]
	InvalidOpCodeByte(u8),
	/// Error surfaced by the compat bridges to the canonical `neo-io`
	/// serialization machinery (see [`crate::neo_core`]).
	#[error("canonical neo-io error: {0}")]
	CanonicalIo(String),
}

impl From<u8> for CodecError {
	fn from(value: u8) -> Self {
		CodecError::InvalidOpCodeByte(value)
	}
}

impl Hash for CodecError {
	fn hash<H: Hasher>(&self, state: &mut H) {
		match self {
			CodecError::InvalidPassphrase(s) => {
				0.hash(state);
				s.hash(state);
			},
			CodecError::InvalidFormat => 1.hash(state),
			CodecError::IndexOutOfBounds(s) => {
				2.hash(state);
				s.hash(state);
			},
			CodecError::InvalidEncoding(s) => {
				3.hash(state);
				s.hash(state);
			},
			CodecError::InvalidOpCode => 4.hash(state),
			CodecError::InvalidOpCodeByte(_) => 5.hash(state),
			CodecError::CanonicalIo(s) => {
				6.hash(state);
				s.hash(state);
			},
		}
	}
}
