//! Transaction attributes: the SDK facade over the canonical node payload.
//!
//! The attribute enum and its payload types are the node's
//! (`neo3_protocol::payloads`): variant shapes, wire encoding, size
//! accounting and the node-form JSON (`{"type": …, …}`) all come from
//! `neo3-protocol`. The SDK layer keeps only its fallible encoder helpers
//! and typed accessors through [`TransactionAttributeExt`].
//!
//! # Examples
//!
//! ```
//! use neo3::builder::{Conflicts, TransactionAttribute, TransactionAttributeExt};
//! use neo3_primitives::UInt256;
//!
//! let attribute = TransactionAttribute::Conflicts(Conflicts::new(UInt256::default()));
//! // Canonical constructors need no extension trait.
//! assert_eq!(TransactionAttribute::high_priority(), TransactionAttribute::HighPriority);
//! assert!(attribute.try_to_json().unwrap().contains("Conflicts"));
//! ```

use crate::{
	builder::TransactionError,
	codec::{Decoder, Encoder, NeoSerializable},
};
use neo3_codec::{MemoryReader, Serializable};
use neo3_primitives::UInt256;

pub use neo3_protocol::payloads::TransactionAttribute;
pub use neo3_protocol::payloads::{Conflicts, NotValidBefore, NotaryAssisted, OracleResponse};

/// SDK-domain helpers for the canonical [`TransactionAttribute`].
///
/// The canonical enum already carries the wire codec, the size accounting and
/// the node-form JSON; this trait only keeps the SDK's fallible encoder API
/// and typed accessors alive for call sites.
pub trait TransactionAttributeExt
where
	Self: Sized,
{
	/// Fallible size in bytes (`1` type byte plus the typed body).
	fn try_size(&self) -> Result<usize, TransactionError>;

	/// Encodes the attribute with the canonical wire codec into the SDK encoder.
	fn try_encode(&self, writer: &mut Encoder) -> Result<(), TransactionError>;

	/// Fallible binary encoding of the full attribute.
	fn try_to_bytes(&self) -> Result<Vec<u8>, TransactionError>;

	/// Binary encoding of the full attribute. Returns an empty vector on failure.
	fn to_bytes(&self) -> Vec<u8>;

	/// Decode exactly one canonical attribute. Use `NeoSerializable::decode` for a stream.
	fn from_bytes(bytes: &[u8]) -> Result<Self, &'static str>;

	/// Fallible JSON string in the node's attribute form.
	fn try_to_json(&self) -> Result<String, serde_json::Error>;

	/// JSON string in the node's attribute form.
	fn to_json(&self) -> String;

	/// The height of a `NotValidBefore` attribute, if that is the variant.
	fn get_height(&self) -> Option<&u32>;

	/// The hash of a `Conflicts` attribute, if that is the variant.
	fn get_hash(&self) -> Option<&UInt256>;
}

impl TransactionAttributeExt for TransactionAttribute {
	fn try_size(&self) -> Result<usize, TransactionError> {
		if let Self::OracleResponse(response) = self {
			use neo3_protocol::payloads::{OracleResponseCode, oracle_response::MAX_RESULT_SIZE};
			if response.result.len() > MAX_RESULT_SIZE {
				return Err(TransactionError::TransactionConfiguration(format!(
					"Oracle result exceeds maximum length of {MAX_RESULT_SIZE} bytes"
				)));
			}
			// The node enforces this condition when reading a transaction.
			if response.code != OracleResponseCode::Success && !response.result.is_empty() {
				return Err(TransactionError::TransactionConfiguration(
					"A non-success Oracle response must have an empty result".into(),
				));
			}
		}
		Ok(Serializable::size(self))
	}

	fn try_encode(&self, writer: &mut Encoder) -> Result<(), TransactionError> {
		self.try_size()?;
		writer.write_canonical(self).map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to encode transaction attribute: {err}"
			))
		})
	}

	fn try_to_bytes(&self) -> Result<Vec<u8>, TransactionError> {
		let mut writer = Encoder::new();
		self.try_encode(&mut writer)?;
		Ok(writer.into_bytes())
	}

	fn to_bytes(&self) -> Vec<u8> {
		self.try_to_bytes().unwrap_or_else(|err| {
			tracing::warn!(error = %err, "Failed to encode transaction attribute");
			Vec::new()
		})
	}

	fn from_bytes(bytes: &[u8]) -> Result<Self, &'static str> {
		let mut memory_reader = MemoryReader::new(bytes);
		let attribute = TransactionAttribute::deserialize_from(&mut memory_reader)
			.map_err(|_| "Invalid transaction attribute")?;
		if memory_reader.remaining() != 0 || Serializable::size(&attribute) != bytes.len() {
			return Err("Unexpected transaction attribute length");
		}
		Ok(attribute)
	}

	fn try_to_json(&self) -> Result<String, serde_json::Error> {
		// The inherent canonical `to_json` produces the node's attribute JSON.
		serde_json::to_string(&self.to_json())
	}

	fn to_json(&self) -> String {
		self.try_to_json().unwrap_or_else(|err| {
			tracing::warn!(error = %err, "Failed to serialize TransactionAttribute to JSON");
			String::new()
		})
	}

	fn get_height(&self) -> Option<&u32> {
		match self {
			TransactionAttribute::NotValidBefore(attr) => Some(&attr.height),
			_ => None,
		}
	}

	fn get_hash(&self) -> Option<&UInt256> {
		match self {
			TransactionAttribute::Conflicts(attr) => Some(&attr.hash),
			_ => None,
		}
	}
}

impl NeoSerializable for TransactionAttribute {
	type Error = TransactionError;

	fn size(&self) -> usize {
		Serializable::size(self)
	}

	fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
		self.try_encode(writer)
	}

	fn encode(&self, writer: &mut Encoder) {
		if let Err(err) = self.try_encode(writer) {
			tracing::warn!(error = %err, "Failed to encode transaction attribute");
		}
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		// Parse with the canonical codec directly from the unread slice, then
		// advance the real decoder by exactly the bytes the attribute used.
		let bytes = reader.remaining_slice();
		let mut memory_reader = MemoryReader::new(bytes);
		let attribute =
			TransactionAttribute::deserialize_from(&mut memory_reader).map_err(|err| {
				TransactionError::TransactionConfiguration(format!(
					"Invalid transaction attribute: {}",
					err
				))
			})?;
		let consumed = bytes.len() - memory_reader.remaining();
		reader.advance(consumed).map_err(|err| {
			TransactionError::TransactionConfiguration(format!(
				"Failed to consume transaction attribute: {}",
				err
			))
		})?;
		Ok(attribute)
	}

	fn to_array(&self) -> Vec<u8> {
		let mut writer = Encoder::new();
		self.encode(&mut writer);
		writer.into_bytes()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::codec::Encoder;
	use neo3_primitives::OracleResponseCode;

	fn oversized_oracle_response() -> TransactionAttribute {
		TransactionAttribute::OracleResponse(OracleResponse::new(
			1,
			OracleResponseCode::Success,
			vec![0_u8; u16::MAX as usize + 1],
		))
	}

	#[test]
	fn test_try_to_bytes_rejects_oversized_oracle_response_result() {
		let attribute = oversized_oracle_response();
		assert!(attribute.try_size().is_err());

		assert!(matches!(
			attribute.try_to_bytes(),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("exceeds maximum length")
		));
	}

	#[test]
	fn test_try_to_bytes_matches_legacy_for_valid_oracle_response() {
		let attribute = TransactionAttribute::OracleResponse(OracleResponse::new(
			7,
			OracleResponseCode::Success,
			vec![1_u8, 2, 3],
		));

		assert_eq!(attribute.try_to_bytes().unwrap(), attribute.to_bytes());
	}

	#[test]
	fn test_try_encode_rejects_oversized_oracle_response_result() {
		let attribute = oversized_oracle_response();
		let mut writer = Encoder::new();

		assert!(matches!(
			attribute.try_encode(&mut writer),
			Err(TransactionError::TransactionConfiguration(message))
				if message.contains("exceeds maximum length")
		));
	}

	#[test]
	fn test_try_encode_matches_safe_bytes_for_valid_oracle_response() {
		let attribute = TransactionAttribute::OracleResponse(OracleResponse::new(
			7,
			OracleResponseCode::Success,
			vec![1_u8, 2, 3],
		));
		let mut writer = Encoder::new();

		attribute.try_encode(&mut writer).unwrap();
		assert_eq!(writer.to_bytes(), attribute.try_to_bytes().unwrap());
	}

	#[test]
	fn test_try_size_matches_wire_size_for_valid_attribute() {
		let attribute = TransactionAttribute::OracleResponse(OracleResponse::new(
			7,
			OracleResponseCode::Success,
			vec![1_u8, 2, 3],
		));

		assert_eq!(attribute.try_size().unwrap(), attribute.try_to_bytes().unwrap().len());
	}

	#[test]
	fn standalone_attribute_rejects_trailing_bytes_but_stream_decode_preserves_them() {
		let attribute = TransactionAttribute::Conflicts(Conflicts::new(UInt256::default()));
		let mut bytes = attribute.try_to_bytes().unwrap();
		bytes.push(7);
		assert!(TransactionAttribute::from_bytes(&bytes).is_err());
		let mut reader = Decoder::new(&bytes);
		assert_eq!(TransactionAttribute::decode(&mut reader).unwrap(), attribute);
		assert_eq!(reader.remaining_slice(), &[7]);
	}

	#[test]
	fn test_from_bytes_roundtrip() {
		let attribute = TransactionAttribute::Conflicts(Conflicts::new(UInt256::default()));
		let bytes = attribute.try_to_bytes().unwrap();

		assert_eq!(TransactionAttribute::from_bytes(&bytes).unwrap(), attribute);
	}
}
