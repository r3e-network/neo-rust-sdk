//! Binary encoder for the Neo N3 wire format.
//!
//! All primitive writes delegate to the canonical [`neo3_codec::BinaryWriter`],
//! so the SDK and the node can never disagree on var-int, fixed-size integer,
//! or byte-array encoding.

use std::hash::Hasher;

use crate::codec::{CodecError, NeoSerializable};
use neo3_codec::{BinaryWriter, Serializable};

/// A binary encoder that writes to an internal byte buffer.
///
/// Every write delegates to [`BinaryWriter`](neo3_codec::BinaryWriter), so the
/// SDK and the node produce byte-identical output.
#[derive(Debug, Clone)]
pub struct Encoder {
	writer: BinaryWriter,
}

impl PartialEq for Encoder {
	fn eq(&self, other: &Self) -> bool {
		self.writer.as_bytes() == other.writer.as_bytes()
	}
}

impl Eq for Encoder {}

impl std::hash::Hash for Encoder {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.writer.as_bytes().hash(state);
	}
}

impl Default for Encoder {
	fn default() -> Self {
		Self::new()
	}
}

impl Encoder {
	/// Creates a new empty encoder.
	pub fn new() -> Self {
		Self { writer: BinaryWriter::new() }
	}

	/// Continue an existing canonical encoding without copying its buffer.
	pub(crate) fn from_writer(writer: BinaryWriter) -> Self {
		Self { writer }
	}

	/// Create an encoder with space reserved for the expected payload.
	#[must_use]
	pub fn with_capacity(capacity: usize) -> Self {
		Self { writer: BinaryWriter::with_capacity(capacity) }
	}

	/// Returns the number of bytes written so far.
	pub fn size(&self) -> usize {
		self.writer.len()
	}

	/// Writes a boolean as a single byte (`0x01` for true, `0x00` for false).
	pub fn write_bool(&mut self, value: bool) {
		let _ = self.writer.write_bool(value);
	}

	/// Writes an unsigned 8-bit integer.
	pub fn write_u8(&mut self, value: u8) {
		let _ = self.writer.write_u8(value);
	}

	/// Writes a signed 16-bit integer in little-endian order.
	pub fn write_i16(&mut self, v: i16) {
		let _ = self.writer.write_i16(v);
	}

	/// Writes a signed 32-bit integer in little-endian order.
	pub fn write_i32(&mut self, v: i32) {
		let _ = self.writer.write_i32(v);
	}

	/// Writes a signed 64-bit integer in little-endian order.
	pub fn write_i64(&mut self, v: i64) {
		let _ = self.writer.write_i64(v);
	}

	/// Writes an unsigned 16-bit integer in little-endian order.
	pub fn write_u16(&mut self, v: u16) {
		let _ = self.writer.write_u16(v);
	}

	/// Writes an unsigned 32-bit integer in little-endian order.
	pub fn write_u32(&mut self, v: u32) {
		let _ = self.writer.write_u32(v);
	}

	/// Writes an unsigned 64-bit integer in little-endian order.
	pub fn write_u64(&mut self, v: u64) {
		let _ = self.writer.write_u64(v);
	}

	/// Writes a raw byte slice.
	pub fn write_bytes(&mut self, bytes: &[u8]) {
		let _ = self.writer.write_bytes(bytes);
	}

	/// Writes a variable-length integer (Neo compact encoding).
	pub fn write_var_int(&mut self, value: i64) -> Result<(), std::io::Error> {
		if value < 0 {
			return Err(std::io::Error::new(
				std::io::ErrorKind::InvalidInput,
				"Negative value not allowed for variable integer encoding",
			));
		}
		self.writer
			.write_var_int(value as u64)
			.map_err(|e| std::io::Error::other(e.to_string()))
	}

	/// Writes a length-prefixed UTF-8 string.
	pub fn write_var_string(&mut self, v: &str) {
		if let Err(e) = self.write_var_bytes(v.as_bytes()) {
			tracing::warn!(error = %e, "Failed to serialize string; encoding as empty");
			let _ = self.write_var_bytes(&[]);
		}
	}

	/// Writes a fixed-length, null-padded string.
	pub fn write_fixed_string(
		&mut self,
		v: &Option<String>,
		length: usize,
	) -> Result<(), CodecError> {
		let bytes = v.as_deref().unwrap_or_default().as_bytes();
		if bytes.len() > length {
			return Err(CodecError::InvalidEncoding("String too long".to_string()));
		}
		if length > (isize::MAX as usize).saturating_sub(self.size()) {
			return Err(CodecError::InvalidEncoding("Fixed string length overflow".into()));
		}
		self.writer.reserve(length);
		self.write_bytes(bytes);
		let mut remaining = length - bytes.len();
		const PADDING: [u8; 64] = [0; 64];
		while remaining > 0 {
			let chunk = remaining.min(PADDING.len());
			self.write_bytes(&PADDING[..chunk]);
			remaining -= chunk;
		}
		Ok(())
	}

	/// Writes a length-prefixed byte slice (var-int length + bytes).
	pub fn write_var_bytes(&mut self, bytes: &[u8]) -> Result<(), std::io::Error> {
		self.writer
			.write_var_bytes(bytes)
			.map_err(|e| std::io::Error::other(e.to_string()))
	}

	// Keep any prefix separate from uncommitted output. An empty destination
	// can lend its allocation to the serializer and take it back on success.
	fn append_checked<E>(
		&mut self,
		encode: impl FnOnce(&mut Self) -> Result<(), E>,
	) -> Result<(), E> {
		let mut pending = if self.writer.is_empty() { std::mem::take(self) } else { Self::new() };
		encode(&mut pending)?;
		if self.writer.is_empty() {
			*self = pending;
		} else {
			self.write_bytes(pending.as_bytes());
		}
		Ok(())
	}

	/// Append one unframed item. An error leaves previous bytes unchanged.
	pub fn try_write_serializable_fixed<S: NeoSerializable>(
		&mut self,
		value: &S,
	) -> Result<(), S::Error> {
		self.append_checked(|out| value.encode_checked(out))
	}

	/// Write an unframed item. Use `try_write_serializable_fixed` to handle failures.
	pub fn write_serializable_fixed<S: NeoSerializable>(&mut self, value: &S) {
		if let Err(err) = self.try_write_serializable_fixed(value) {
			tracing::warn!(error = ?err, "Failed to encode item");
		}
	}

	fn encode_items<S: NeoSerializable>(&mut self, values: &[S]) -> std::io::Result<()> {
		for (index, value) in values.iter().enumerate() {
			let before = self.size();
			value.encode_checked(self).map_err(|err| {
				std::io::Error::new(
					std::io::ErrorKind::InvalidInput,
					format!("Cannot encode item at index {index}: {err:?}"),
				)
			})?;
			if self.size() <= before {
				return Err(std::io::Error::new(
					std::io::ErrorKind::InvalidInput,
					format!("Empty encoding at index {index}"),
				));
			}
		}
		Ok(())
	}

	/// Append the entire unframed list or leave previous bytes unchanged.
	pub fn try_write_serializable_list_fixed<S: NeoSerializable>(
		&mut self,
		values: &[S],
	) -> std::io::Result<()> {
		self.append_checked(|out| out.encode_items(values))
	}

	/// Write an unframed list. Use `try_write_serializable_list_fixed` to handle failures.
	pub fn write_serializable_list_fixed<S: NeoSerializable>(&mut self, values: &[S]) {
		if let Err(err) = self.try_write_serializable_list_fixed(values) {
			tracing::warn!(error = %err, "Failed to encode list");
		}
	}

	/// Write one item prefixed by its byte length. On error, nothing is appended.
	pub fn write_serializable_variable_bytes<S: NeoSerializable>(
		&mut self,
		value: &S,
	) -> std::io::Result<()> {
		let mut item = Self::new();
		value.encode_checked(&mut item).map_err(|err| {
			std::io::Error::new(
				std::io::ErrorKind::InvalidInput,
				format!("Cannot encode item: {err:?}"),
			)
		})?;
		self.write_var_bytes(item.as_bytes())
	}

	/// Write the number of items followed by their encodings. Invalid items
	/// report their zero-based index and leave the destination unchanged.
	pub fn write_serializable_variable_list<S: NeoSerializable>(
		&mut self,
		values: &[S],
	) -> std::io::Result<()> {
		self.append_checked(|out| {
			let len = i64::try_from(values.len()).map_err(|_| {
				std::io::Error::new(std::io::ErrorKind::InvalidInput, "List length exceeds i64")
			})?;
			out.write_var_int(len)?;
			out.encode_items(values)
		})
	}

	/// Write a list prefixed by its total byte length. Invalid items report
	/// their zero-based index and leave the destination unchanged.
	pub fn write_serializable_variable_list_bytes<S: NeoSerializable>(
		&mut self,
		values: &[S],
	) -> std::io::Result<()> {
		let mut items = Self::new();
		items.encode_items(values)?;
		self.write_var_bytes(items.as_bytes())
	}

	/// Append one canonical value. Serialization errors leave all previous bytes intact.
	pub fn write_canonical<S: Serializable>(&mut self, value: &S) -> Result<(), CodecError> {
		self.append_checked(|out| {
			value
				.serialize(&mut out.writer)
				.map_err(|e| CodecError::CanonicalIo(e.to_string()))
		})
	}

	/// Clears the internal buffer.
	pub fn reset(&mut self) {
		self.writer = BinaryWriter::new();
	}

	/// Borrow the encoded bytes without copying them.
	#[must_use]
	pub fn as_bytes(&self) -> &[u8] {
		self.writer.as_bytes()
	}

	/// Consume the encoder and take ownership of its buffer without a copy.
	#[must_use]
	pub fn into_bytes(self) -> Vec<u8> {
		self.writer.into_bytes()
	}

	/// Copy the written bytes, keeping this encoder available for more writes.
	#[must_use]
	pub fn to_bytes(&self) -> Vec<u8> {
		self.writer.to_bytes()
	}
}

impl Hasher for Encoder {
	fn finish(&self) -> u64 {
		let mut hash = 0u64;
		for &byte in self.writer.as_bytes() {
			hash = hash.wrapping_mul(31).wrapping_add(byte as u64);
		}
		hash
	}

	fn write(&mut self, bytes: &[u8]) {
		self.write_bytes(bytes);
	}
}

#[cfg(test)]
mod tests {
	use crate::codec::Encoder;

	#[test]
	fn malformed_signer_never_leaves_a_partial_frame() {
		use crate::builder::{TransactionSigner, WitnessScope};
		let valid = TransactionSigner::new(Default::default(), WitnessScope::NONE).unwrap();
		let mut bad = valid.clone();
		bad.scope = WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY;
		let entries = [valid, bad];
		let mut writer = Encoder::new();
		writer.write_u8(7);
		let err = writer.write_serializable_variable_list(&entries).unwrap_err();
		assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
		assert!(err.to_string().contains("index 1"));
		assert_eq!(writer.as_bytes(), [7]);
		assert!(writer.write_serializable_variable_list_bytes(&entries).is_err());
		assert!(writer.write_serializable_variable_bytes(&entries[1]).is_err());
		writer.write_serializable_list_fixed(&entries);
		assert_eq!(writer.as_bytes(), [7]);
	}

	#[test]
	fn oversized_scripts_are_rejected_by_each_serialization_path() {
		use crate::{
			builder::{InvocationScript, VerificationScript, Witness},
			codec::NeoSerializable,
			config::NeoConstants,
		};
		fn reject<T: NeoSerializable>(value: T) {
			let mut writer = Encoder::new();
			writer.write_u8(9);
			value.encode(&mut writer);
			assert_eq!(writer.size(), 1);
			assert!(value.to_array().is_empty());
			assert!(writer.write_serializable_variable_bytes(&value).is_err());
			assert_eq!(writer.as_bytes(), [9]);
		}
		let bytes = vec![0x11; NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize + 1];
		reject(InvocationScript::new_with_script(bytes.clone()));
		reject(VerificationScript::from(bytes.clone()));
		reject(Witness::new_with_scripts(vec![], bytes.clone()));
		reject(Witness::new_with_scripts(bytes, vec![]));
	}

	#[test]
	fn custom_fallible_items_cannot_commit_partial_bytes_or_empty_list_elements() {
		use crate::codec::{Decoder, NeoSerializable};
		struct Item(bool);
		impl NeoSerializable for Item {
			type Error = &'static str;
			fn size(&self) -> usize {
				0
			}
			fn encode(&self, _: &mut Encoder) {}
			fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
				if self.0 {
					writer.write_u8(8);
					return Err("incomplete item");
				}
				Ok(())
			}
			fn to_array(&self) -> Vec<u8> {
				vec![]
			}
			fn decode(_: &mut Decoder) -> Result<Self, Self::Error> {
				Ok(Self(false))
			}
		}

		let mut writer = Encoder::new();
		writer.write_u8(7);
		assert_eq!(writer.try_write_serializable_fixed(&Item(true)), Err("incomplete item"));
		for bad in [true, false] {
			assert!(writer.try_write_serializable_list_fixed(&[Item(bad)]).is_err());
			assert!(writer.write_serializable_variable_list(&[Item(bad)]).is_err());
			assert!(writer.write_serializable_variable_list_bytes(&[Item(bad)]).is_err());
		}
		assert_eq!(writer.as_bytes(), [7]);
		let mut reader = Decoder::new(&[1, 2, 3]);
		assert!(reader.read_serializable_list::<Item>().is_err());
		assert_eq!(reader.position(), 0);
		assert!(reader.read_serializable_list_var_bytes::<Item>().is_err());
		assert_eq!(reader.read_u8_safe().unwrap(), 3);
	}

	#[test]
	fn failed_canonical_writes_preserve_existing_bytes_and_allow_reuse() {
		use neo3_protocol::payloads::Transaction;
		let mut invalid = Transaction::new();
		invalid.set_script(vec![0x40; u16::MAX as usize + 1]);
		let mut valid = Transaction::new();
		valid.set_script(vec![0x40]);
		let mut reference = neo3_codec::BinaryWriter::new();
		neo3_codec::Serializable::serialize(&valid, &mut reference).unwrap();
		for prefix in [vec![], vec![0xa5, 0x5a]] {
			let mut writer = Encoder::with_capacity(128);
			writer.write_bytes(&prefix);
			assert!(writer.write_canonical(&invalid).is_err());
			assert_eq!(writer.as_bytes(), prefix);
			writer.write_canonical(&valid).unwrap();
			assert_eq!(writer.as_bytes(), [prefix.as_slice(), reference.as_bytes()].concat());
		}
	}

	#[test]
	fn test_write_u32() {
		let mut writer = Encoder::new();

		let max = u32::MAX;
		writer.write_u32(max);
		assert_eq!(writer.to_bytes(), vec![0xff; 4]);
		writer.reset();
		writer.write_u32(0);
		assert_eq!(writer.to_bytes(), vec![0; 4]);
		writer.reset();
		writer.write_u32(12345);
		assert_eq!(writer.to_bytes(), vec![0x39, 0x30, 0, 0]);
	}

	#[test]
	fn test_write_i64() {
		let mut writer = Encoder::new();
		writer.write_i64(-1);
		assert_eq!(writer.to_bytes(), vec![0xff; 8]);
	}

	#[test]
	fn into_bytes_reuses_the_buffer_and_to_bytes_is_a_snapshot() {
		let mut writer = Encoder::with_capacity(8);
		writer.write_u32(42);
		let snapshot = writer.to_bytes();
		let ptr = writer.as_bytes().as_ptr();
		writer.write_u32(7);
		let bytes = writer.into_bytes();
		assert_eq!(bytes.as_ptr(), ptr);
		assert_eq!(snapshot, 42u32.to_le_bytes());
		assert_eq!(&bytes[4..], &7u32.to_le_bytes());
	}

	#[test]
	fn fixed_string_padding_is_exact_and_invalid_lengths_leave_output_unchanged() {
		let mut writer = Encoder::new();
		writer.write_fixed_string(&Some("abc".into()), 132).unwrap();
		assert_eq!(&writer.as_bytes()[..3], b"abc");
		assert_eq!(&writer.as_bytes()[3..], &[0; 129]);
		assert!(writer.write_fixed_string(&None, usize::MAX).is_err());
		assert!(writer.write_fixed_string(&Some("abc".into()), 2).is_err());
		assert_eq!(writer.size(), 132);
	}
}
