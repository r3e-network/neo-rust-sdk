//! SDK NEF facade over the canonical node types.
//!
//! The node owns the NEF format (`neo3_smart_contract::NefFile` and
//! `MethodToken`): one validated `Serializable` codec covering the magic,
//! 64-byte compiler field, source bounds, reserved bytes, token limits, the
//! C# method-name rules and the `Hash256[..4]` little-endian checksum. This
//! module re-exports those types and supplies the SDK-domain helpers
//! (byte parsing, checksum verification/repair and the SDK encoder bridge)
//! through [`NefFileExt`].

use crate::{TypeError, codec::Encoder};
use neo3_codec::{BinaryWriter, MemoryReader, Serializable};

pub use neo3_smart_contract::{MethodToken, NefFile};

/// SDK-domain helpers for the canonical node [`NefFile`].
pub trait NefFileExt: Sized {
	/// Decodes exactly one NEF file. The canonical codec validates the magic,
	/// field bounds and checksum.
	///
	/// # Errors
	///
	/// Returns [`TypeError::InvalidEncoding`] when the canonical codec
	/// rejects the payload or bytes follow the checksum.
	fn from_bytes(data: &[u8]) -> Result<NefFile, TypeError>;

	/// Encodes a NEF file and verifies the stored checksum against the encoded payload.
	///
	/// # Errors
	///
	/// Returns [`TypeError::InvalidEncoding`] on checksum mismatch or when
	/// the canonical codec rejects the payload.
	fn try_to_array(&self) -> Result<Vec<u8>, TypeError>;

	/// Returns canonical bytes with a recomputed checksum. This legacy helper
	/// returns an empty vector when the codec rejects the payload.
	#[must_use]
	fn to_array(&self) -> Vec<u8>;

	/// Encodes through the SDK [`Encoder`] after checksum verification.
	///
	/// # Errors
	///
	/// Returns [`TypeError::InvalidEncoding`] on checksum mismatch or when
	/// the canonical codec rejects the payload.
	fn try_encode(&self, writer: &mut Encoder) -> Result<(), TypeError>;
}

// Serialize once through the node codec, then hash the exact payload that
// will be sent. No script clone or second serialization is necessary.
fn encode_nef(nef: &NefFile, repair_checksum: bool) -> Result<Vec<u8>, TypeError> {
	let mut writer = BinaryWriter::new();
	Serializable::serialize(nef, &mut writer).map_err(|err| {
		TypeError::InvalidEncoding(format!("Failed to serialize NEF file: {err}"))
	})?;
	let mut bytes = writer.into_bytes();
	let offset = bytes
		.len()
		.checked_sub(4)
		.ok_or_else(|| TypeError::InvalidEncoding("Missing NEF checksum".into()))?;
	let (payload, stored) = bytes.split_at_mut(offset);
	let checksum = crate::neo_crypto::calculate_checksum(payload);
	if repair_checksum {
		stored.copy_from_slice(&checksum);
	} else if stored != checksum {
		return Err(TypeError::InvalidEncoding("Invalid checksum".into()));
	}
	Ok(bytes)
}

impl NefFileExt for NefFile {
	fn from_bytes(data: &[u8]) -> Result<NefFile, TypeError> {
		let mut reader = MemoryReader::new(data);
		let nef = <NefFile as Serializable>::deserialize(&mut reader).map_err(|err| {
			TypeError::InvalidEncoding(format!("Failed to deserialize NEF file: {err}"))
		})?;
		if reader.remaining() != 0 {
			return Err(TypeError::InvalidEncoding(format!(
				"Unexpected trailing bytes after NEF checksum: {}",
				reader.remaining()
			)));
		}
		Ok(nef)
	}

	fn try_to_array(&self) -> Result<Vec<u8>, TypeError> {
		encode_nef(self, false)
	}

	fn to_array(&self) -> Vec<u8> {
		encode_nef(self, true).unwrap_or_else(|err| {
			tracing::warn!(error = %err, "Failed to serialize NEF file");
			Vec::new()
		})
	}

	fn try_encode(&self, writer: &mut Encoder) -> Result<(), TypeError> {
		let bytes = self.try_to_array()?;
		writer.write_bytes(&bytes);
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::crypto::HashableForVec;
	use neo3_codec::BinaryWriter;

	/// Hand-builds a valid NEF payload in the canonical wire form.
	fn create_valid_serialized_nef_bytes() -> Vec<u8> {
		let mut writer = BinaryWriter::new();
		writer.write_u32(NefFile::MAGIC).unwrap();
		let mut compiler = [0_u8; 64];
		compiler[..13].copy_from_slice(b"test-compiler");
		writer.write_bytes(&compiler).unwrap();
		writer.write_var_string("").unwrap();
		writer.write_u8(0).unwrap();
		writer.write_var_int(0).unwrap();
		writer.write_u16(0).unwrap();
		writer.write_var_bytes(&[0x11, 0x40]).unwrap();
		let mut bytes = writer.into_bytes();
		// The canonical checksum is the first 4 bytes of the double SHA256
		// digest (the SDK `hash256` helper computes a single SHA256).
		let checksum = bytes.double_sha256();
		bytes.extend_from_slice(&checksum[..4]);
		bytes
	}

	#[test]
	fn nef_file_rejects_trailing_bytes_and_concatenated_files() {
		let bytes = create_valid_serialized_nef_bytes();
		for tail in [&[0][..], bytes.as_slice()] {
			let mut file = bytes.clone();
			file.extend_from_slice(tail);
			assert!(matches!(NefFile::from_bytes(&file), Err(TypeError::InvalidEncoding(_))));
		}
	}

	#[test]
	fn test_from_bytes_preserves_checksum_and_roundtrips() {
		let bytes = create_valid_serialized_nef_bytes();
		let nef = NefFile::from_bytes(&bytes).unwrap();

		let mut repaired = nef.clone();
		repaired.update_checksum();
		assert_eq!(nef.checksum, repaired.checksum);
		assert_eq!(nef.try_to_array().unwrap(), bytes);
	}

	#[test]
	fn test_to_array_repairs_checksum_for_encodable_nef() {
		let mut stale = NefFile::new("test-compiler".to_string(), vec![0x11, 0x40]);
		stale.checksum = 0;

		let repaired = NefFile::new("test-compiler".to_string(), vec![0x11, 0x40]);

		assert_eq!(NefFileExt::to_array(&stale), repaired.to_array());
		assert!(NefFile::from_bytes(&NefFileExt::to_array(&stale)).is_ok());
	}

	#[test]
	fn test_try_to_array_rejects_mismatched_checksum() {
		let mut nef = NefFile::new("test-compiler".to_string(), vec![1, 2, 3]);
		nef.checksum = nef.checksum.wrapping_add(1);

		assert!(matches!(
			nef.try_to_array(),
			Err(TypeError::InvalidEncoding(message)) if message.contains("checksum")
		));
	}

	#[test]
	fn test_try_to_array_rejects_compiler_longer_than_fixed_width() {
		let mut nef = NefFile::new("test-compiler".to_string(), vec![1, 2, 3]);
		nef.compiler = "x".repeat(65);
		// The canonical bounds checks run during serialization; refresh the
		// checksum so the checksum gate does not reject first.
		nef.update_checksum();

		assert!(matches!(
			nef.try_to_array(),
			Err(TypeError::InvalidEncoding(message)) if message.contains("Compiler")
		));
	}

	#[test]
	fn test_try_to_array_rejects_source_url_longer_than_max() {
		let mut nef = NefFile::new("test-compiler".to_string(), vec![1, 2, 3]);
		nef.source = "x".repeat(257);
		nef.update_checksum();

		assert!(matches!(
			nef.try_to_array(),
			Err(TypeError::InvalidEncoding(message)) if message.contains("Source")
		));
	}

	#[test]
	fn test_try_to_array_rejects_empty_script() {
		let nef = NefFile::new("test-compiler".to_string(), vec![]);

		assert!(matches!(
			nef.try_to_array(),
			Err(TypeError::InvalidEncoding(message)) if message.contains("Script")
		));
	}

	#[test]
	fn test_try_to_array_rejects_script_longer_than_canonical_max_item_size() {
		// The canonical codec bounds the script by the VM `MaxItemSize`
		// (`u16::MAX * 2`), which is tighter than the legacy SDK limit.
		let mut nef = NefFile::new("test-compiler".to_string(), vec![1, 2, 3]);
		nef.script = vec![0_u8; u16::MAX as usize * 2 + 1];
		nef.update_checksum();

		assert!(matches!(
			nef.try_to_array(),
			Err(TypeError::InvalidEncoding(message)) if message.contains("Script")
		));
	}

	#[test]
	fn test_method_token_rejects_long_method_name() {
		// The canonical `MethodToken` constructor caps method names at 32 bytes.
		assert!(
			MethodToken::new(
				neo3_primitives::UInt160::zero(),
				"x".repeat(33),
				0,
				false,
				neo3_primitives::CallFlags::NONE,
			)
			.is_err()
		);
	}

	#[test]
	fn test_nef_size_matches_serialized_length() {
		let nef = NefFile::new("test-compiler".to_string(), vec![0x11, 0x40]);
		assert_eq!(nef.size(), nef.try_to_array().unwrap().len());
	}

	#[test]
	fn test_method_token_size_matches_serialized_length() {
		let token = MethodToken::new(
			neo3_primitives::UInt160::zero(),
			"transfer".to_string(),
			2,
			true,
			neo3_primitives::CallFlags::ALL,
		)
		.unwrap();

		let mut writer = BinaryWriter::new();
		Serializable::serialize(&token, &mut writer).unwrap();
		assert_eq!(token.size(), writer.into_bytes().len());
	}

	#[test]
	fn test_method_token_rejects_underscore_prefixed_name() {
		assert!(
			MethodToken::new(
				neo3_primitives::UInt160::zero(),
				"_reserved".to_string(),
				0,
				false,
				neo3_primitives::CallFlags::NONE,
			)
			.is_err()
		);
	}

	#[test]
	fn nef_encoding_matches_node_for_method_tokens_and_long_scripts() {
		let mut nef = NefFile::new("compiler".into(), vec![0x11; 65536]);
		nef.source = "test-source".into();
		nef.tokens.push(
			MethodToken::new(
				neo3_primitives::UInt160::zero(),
				"transfer".into(),
				4,
				true,
				neo3_primitives::CallFlags::ALL,
			)
			.unwrap(),
		);
		nef.update_checksum();
		let expected = nef.to_bytes();
		assert_eq!(nef.try_to_array().unwrap(), expected);
		nef.checksum ^= 1;
		assert!(nef.try_to_array().is_err());
		assert_eq!(NefFileExt::to_array(&nef), expected);
	}

	#[test]
	fn test_try_to_array_matches_to_array_for_encodable_nef() {
		let nef = NefFile::new("test-compiler".to_string(), vec![0x11, 0x40]);
		assert_eq!(nef.try_to_array().unwrap(), NefFileExt::to_array(&nef));
	}
}
