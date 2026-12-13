//! Binary decoder for the Neo N3 wire format.
//!
//! All primitive reads delegate to the canonical [`neo3_codec::MemoryReader`],
//! so the SDK and the node can never disagree on var-int, fixed-size integer,
//! or byte-array decoding.

use crate::codec::{CodecError, NeoSerializable};
use neo3_codec::MemoryReader;
use num_bigint::{BigInt, Sign};

use crate::neo_types::OpCode;

/// Error conversion from the canonical [`MemoryReader`] error type.
impl From<neo3_codec::IoError> for CodecError {
	fn from(e: neo3_codec::IoError) -> Self {
		match e {
			neo3_codec::IoError::Format => CodecError::InvalidFormat,
			neo3_codec::IoError::InvalidUtf8 => {
				CodecError::InvalidEncoding("invalid utf-8 data".to_string())
			},
			neo3_codec::IoError::InvalidData { context, value } => {
				CodecError::InvalidEncoding(format!("{context}: {value}"))
			},
			neo3_codec::IoError::Io(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
				CodecError::IndexOutOfBounds(e.to_string())
			},
			neo3_codec::IoError::Io(e) => CodecError::CanonicalIo(e.to_string()),
			other => CodecError::CanonicalIo(other.to_string()),
		}
	}
}

/// A binary decoder that reads from a byte slice.
///
/// Every read delegates to [`MemoryReader`](neo3_codec::MemoryReader), so the
/// SDK and the node produce identical decoding.

#[derive(Debug, Clone)]
pub struct Decoder<'a> {
	data: &'a [u8],
	reader: MemoryReader<'a>,
	marker: usize,
}

impl<'a> Default for Decoder<'a> {
	fn default() -> Self {
		Self::new(&[])
	}
}

impl<'a> Iterator for Decoder<'a> {
	type Item = u8;

	/// Returns the next byte in the byte slice, or `None` at EOF.
	fn next(&mut self) -> Option<Self::Item> {
		self.reader.read_u8().ok()
	}
}

impl<'a> Decoder<'a> {
	/// Creates a new binary decoder that reads from the given byte slice.
	pub fn new(data: &'a [u8]) -> Self {
		Self { data, reader: MemoryReader::new(data), marker: 0 }
	}

	/// Returns the unread portion of the underlying byte slice without copying.
	#[must_use]
	pub fn remaining_slice(&self) -> &'a [u8] {
		&self.data[self.reader.position()..]
	}

	/// Advances the decoder by `count` bytes without allocating a temporary buffer.
	pub fn advance(&mut self, count: usize) -> Result<(), CodecError> {
		let remaining = self.reader.remaining();
		if count > remaining {
			return Err(CodecError::IndexOutOfBounds(format!(
				"Cannot advance {} bytes with only {} bytes remaining",
				count, remaining
			)));
		}
		let target =
			self.reader.position().checked_add(count).ok_or_else(|| {
				CodecError::IndexOutOfBounds("Decoder position overflow".to_string())
			})?;
		self.reader.set_position(target).map_err(|_| {
			CodecError::IndexOutOfBounds("Failed to set decoder position".to_string())
		})?;
		Ok(())
	}

	// A decoder clone only copies a slice, offsets and a marker. Commit a
	// speculative read on success without disturbing the caller's mark.
	fn read_checked<T>(
		&mut self,
		read: impl FnOnce(&mut Self) -> Result<T, CodecError>,
	) -> Result<T, CodecError> {
		let mut pending = self.clone();
		let result = read(&mut pending)?;
		self.reader = pending.reader;
		Ok(result)
	}

	/// Returns the number of unread bytes remaining.
	#[must_use]
	pub fn available(&self) -> usize {
		self.reader.remaining()
	}

	/// Returns the current read position.
	#[must_use]
	pub fn position(&self) -> usize {
		self.reader.position()
	}

	/// Reads an unsigned 8-bit integer, returning an error at EOF.
	pub fn read_u8_safe(&mut self) -> Result<u8, CodecError> {
		self.reader.read_u8().map_err(CodecError::from)
	}

	/// Reads a boolean, returning an error at EOF.
	pub fn read_bool_safe(&mut self) -> Result<bool, CodecError> {
		self.reader.read_bool().map_err(CodecError::from)
	}

	/// Reads a boolean. Panics at EOF.
	#[deprecated(note = "Use read_bool_safe instead — read_bool panics at EOF")]
	pub fn read_bool(&mut self) -> bool {
		match self.reader.read_u8() {
			Ok(b) => b == 1,
			Err(_) => panic!("read_bool: buffer underflow"),
		}
	}

	/// Reads an unsigned 8-bit integer. Panics at EOF.
	#[deprecated(note = "Use read_u8_safe instead — read_u8 panics at EOF")]
	pub fn read_u8(&mut self) -> u8 {
		match self.reader.read_u8() {
			Ok(b) => b,
			Err(_) => panic!("read_u8: buffer underflow"),
		}
	}

	/// Reads a little-endian unsigned 16-bit integer.
	pub fn read_u16(&mut self) -> Result<u16, CodecError> {
		self.reader.read_u16().map_err(CodecError::from)
	}

	/// Reads a little-endian signed 16-bit integer.
	pub fn read_i16(&mut self) -> Result<i16, CodecError> {
		self.reader.read_i16().map_err(CodecError::from)
	}

	/// Reads a little-endian unsigned 32-bit integer.
	pub fn read_u32(&mut self) -> Result<u32, CodecError> {
		self.reader.read_u32().map_err(CodecError::from)
	}

	/// Reads a little-endian signed 32-bit integer.
	pub fn read_i32(&mut self) -> Result<i32, CodecError> {
		self.reader.read_i32().map_err(CodecError::from)
	}

	/// Reads a little-endian unsigned 64-bit integer.
	pub fn read_u64(&mut self) -> Result<u64, CodecError> {
		self.reader.read_u64().map_err(CodecError::from)
	}

	/// Reads a little-endian signed 64-bit integer.
	pub fn read_i64(&mut self) -> Result<i64, CodecError> {
		self.reader.read_i64().map_err(CodecError::from)
	}

	/// Reads a legacy length-prefixed, little-endian sign-magnitude integer.
	///
	/// A prefix of 0 through 75 gives the payload size directly. For Neo N3 VM
	/// integer opcodes, use [Self::read_push_int].
	pub fn read_bigint(&mut self) -> Result<BigInt, CodecError> {
		let byte = self.read_u8_safe()?;

		let len = match byte {
			0 => return Ok(BigInt::from(0)),
			1..=0x4b => usize::from(byte),
			0x4c => self.read_u8_safe()? as usize,
			0x4d => self.read_u16()? as usize,
			0x4e => self.read_u32()? as usize,
			_ => return Err(CodecError::InvalidFormat),
		};

		if len == 0 {
			return Err(CodecError::InvalidFormat);
		}

		let bytes = self.read_bytes_ref(len)?;
		if bytes.last().is_some_and(|b| b & 0x80 != 0) {
			let mut magnitude = bytes.to_vec();
			magnitude[len - 1] &= 0x7f;
			Ok(BigInt::from_bytes_le(Sign::Minus, &magnitude))
		} else {
			Ok(BigInt::from_bytes_le(Sign::Plus, bytes))
		}
	}

	/// Reads an encoded EC point (33 bytes: 1-byte prefix + 32-byte X).
	pub fn read_encoded_ec_point(&mut self) -> Result<Vec<u8>, CodecError> {
		let prefix = self.read_u8_safe()?;
		match prefix {
			0x02 | 0x03 => {
				let coord = self.read_bytes_ref(32)?;
				let mut point = Vec::with_capacity(33);
				point.push(prefix);
				point.extend_from_slice(coord);
				Ok(point)
			},
			_ => Err(CodecError::InvalidEncoding("Invalid encoded EC point".to_string())),
		}
	}

	/// Reads `length` bytes into an owned vector.
	pub fn read_bytes(&mut self, length: usize) -> Result<Vec<u8>, CodecError> {
		self.read_bytes_ref(length).map(<[u8]>::to_vec)
	}

	/// Borrow exactly `length` bytes from the original input and advance the cursor.
	/// A failed bounds check leaves the cursor unchanged.
	pub fn read_bytes_ref(&mut self, length: usize) -> Result<&'a [u8], CodecError> {
		if length > self.available() {
			return Err(CodecError::IndexOutOfBounds(format!(
				"Attempt to read {length} bytes, but only {} bytes remain",
				self.available()
			)));
		}
		self.reader.read_bytes_ref(length).map_err(CodecError::from)
	}

	/// Read a length-prefixed byte vector.
	pub fn read_var_bytes(&mut self) -> Result<Vec<u8>, CodecError> {
		self.read_var_bytes_bounded(usize::MAX)
	}

	/// Read a length-prefixed byte vector with a maximum length.
	pub fn read_var_bytes_bounded(&mut self, max_len: usize) -> Result<Vec<u8>, CodecError> {
		self.read_var_bytes_ref(max_len).map(<[u8]>::to_vec)
	}

	/// Borrow a length-prefixed payload of at most `max_len` bytes.
	/// The length must use the shortest possible VarInt encoding. If the length
	/// is invalid or the payload is truncated, the cursor stays at the prefix.
	pub fn read_var_bytes_ref(&mut self, max_len: usize) -> Result<&'a [u8], CodecError> {
		self.read_checked(|input| {
			let len: usize = input
				.read_var_int()?
				.try_into()
				.map_err(|_| CodecError::InvalidEncoding("Invalid length".into()))?;
			if len > max_len {
				return Err(CodecError::InvalidEncoding(format!(
					"VarBytes length {len} exceeds maximum {max_len}"
				)));
			}
			input.read_bytes_ref(len)
		})
	}

	/// Read a fixed-width UTF-8 field, removing and validating trailing zero padding.
	pub fn read_fixed_string(&mut self, length: usize) -> Result<String, CodecError> {
		if length > self.available() {
			return Err(CodecError::IndexOutOfBounds("Truncated fixed string".into()));
		}
		self.reader.read_fixed_string(length).map_err(CodecError::from)
	}

	/// Reads a variable-length integer.
	///
	/// The wire-form decoding is delegated to the canonical `neo-io`
	/// implementation; the SDK keeps its stricter contract on top:
	/// multi-byte forms must not be used for values that fit in a shorter
	/// canonical form.
	pub fn read_var_int(&mut self) -> Result<i64, CodecError> {
		let mut reader = self.reader;
		let value = reader.read_var_int(u64::MAX).map_err(CodecError::from)?;
		let width = reader.position() - self.reader.position();
		if width != neo3_codec::var_int::encoded_len(value) {
			return Err(CodecError::InvalidEncoding(format!(
				"Non-canonical VarInt: {width}-byte form for {value}"
			)));
		}
		let value = i64::try_from(value).map_err(|_| {
			CodecError::InvalidEncoding("VarInt value too large for i64".to_string())
		})?;
		self.reader = reader;
		Ok(value)
	}

	/// Reads a variable-length UTF-8 string.
	pub fn read_var_string(&mut self) -> Result<String, CodecError> {
		self.read_var_string_bounded(usize::MAX)
	}

	/// Read a length-prefixed UTF-8 string, preserving all characters including trailing NULs.
	pub fn read_var_string_bounded(&mut self, max_len: usize) -> Result<String, CodecError> {
		std::str::from_utf8(self.read_var_bytes_ref(max_len)?)
			.map(str::to_owned)
			.map_err(|e| CodecError::InvalidEncoding(e.to_string()))
	}

	/// Reads a push byte slice (PUSHDATA1/PUSHDATA2/PUSHDATA4 opcode + length + data).
	pub fn read_push_bytes(&mut self) -> Result<Vec<u8>, CodecError> {
		let opcode = self.read_u8_safe()?;
		let len = match OpCode::try_from(opcode)? {
			OpCode::PUSHDATA1 => self.read_u8_safe()? as usize,
			OpCode::PUSHDATA2 => self
				.read_u16()
				.map_err(|e| CodecError::InvalidEncoding(format!("Failed to read u16: {e}")))?
				as usize,
			OpCode::PUSHDATA4 => self
				.read_u32()
				.map_err(|e| CodecError::InvalidEncoding(format!("Failed to read u32: {e}")))?
				as usize,
			_ => return Err(CodecError::InvalidOpCode),
		};
		self.read_bytes(len)
	}

	/// Reads a push integer (PUSH0..PUSH16 or PUSHINT8/16/32/64/128/256).
	pub fn read_push_int(&mut self) -> Result<BigInt, CodecError> {
		let byte = self.read_u8_safe()?;

		if (OpCode::PUSHM1 as u8..=OpCode::PUSH16 as u8).contains(&byte) {
			return Ok(BigInt::from(byte as i8 - OpCode::PUSH0 as i8));
		}

		let count = match OpCode::try_from(byte)? {
			OpCode::PUSHINT8 => 1,
			OpCode::PUSHINT16 => 2,
			OpCode::PUSHINT32 => 4,
			OpCode::PUSHINT64 => 8,
			OpCode::PUSHINT128 => 16,
			OpCode::PUSHINT256 => 32,
			_ => {
				return Err(CodecError::InvalidEncoding(
					"Couldn't parse PUSHINT OpCode".to_string(),
				));
			},
		};

		Ok(BigInt::from_signed_bytes_le(self.read_bytes_ref(count)?))
	}

	/// Reads a push string (PUSHDATA* + UTF-8 decode).
	pub fn read_push_string(&mut self) -> Result<String, CodecError> {
		let bytes = self.read_push_bytes()?;
		String::from_utf8(bytes)
			.map_err(|_| CodecError::InvalidEncoding("Invalid UTF-8".to_string()))
	}

	/// Read a value, leaving the cursor unchanged on failure.
	pub fn read_serializable<T: NeoSerializable>(&mut self) -> Result<T, CodecError> {
		self.read_checked(|input| T::decode(input).map_err(|_| CodecError::InvalidFormat))
	}

	/// Read one length-prefixed value, requiring exact consumption of the payload.
	/// A complete frame is consumed even when its contents are invalid.
	pub fn read_serializable_var_bytes<T: NeoSerializable>(&mut self) -> Result<T, CodecError> {
		self.read_serializable_var_bytes_bounded(usize::MAX)
	}

	/// Read a length-prefixed value of at most `max_bytes` bytes. An incomplete
	/// or oversized frame leaves the cursor at the length prefix.
	pub fn read_serializable_var_bytes_bounded<T: NeoSerializable>(
		&mut self,
		max_bytes: usize,
	) -> Result<T, CodecError> {
		let mut frame = Decoder::new(self.read_var_bytes_ref(max_bytes)?);
		let item = T::decode(&mut frame).map_err(|_| CodecError::InvalidFormat)?;
		if frame.available() != 0 {
			return Err(CodecError::InvalidFormat);
		}
		Ok(item)
	}

	fn read_list_item<T: NeoSerializable>(&mut self) -> Result<T, CodecError> {
		let before = self.reader.position();
		let item = T::decode(self).map_err(|_| CodecError::InvalidFormat)?;
		if self.reader.position() <= before {
			return Err(CodecError::InvalidFormat);
		}
		Ok(item)
	}

	/// Read a count-prefixed list of at most `max_len` items. On failure
	/// the cursor stays at the prefix, allowing a retry with a different limit.
	pub fn read_serializable_list_bounded<T: NeoSerializable>(
		&mut self,
		max_len: usize,
	) -> Result<Vec<T>, CodecError> {
		self.read_checked(|input| {
			let len = usize::try_from(input.read_var_int()?)
				.map_err(|_| CodecError::InvalidEncoding("Invalid list length".into()))?;
			if len > max_len {
				return Err(CodecError::InvalidEncoding(format!(
					"List length {len} exceeds maximum {max_len}"
				)));
			}
			if len > input.available() {
				return Err(CodecError::InvalidEncoding(
					"List length exceeds remaining bytes".to_string(),
				));
			}
			let mut list = Vec::new();
			for _ in 0..len {
				list.push(input.read_list_item()?);
			}
			Ok(list)
		})
	}

	/// Read a count-prefixed list.
	pub fn read_serializable_list<T: NeoSerializable>(&mut self) -> Result<Vec<T>, CodecError> {
		self.read_serializable_list_bounded(usize::MAX)
	}

	/// Read a byte-length-prefixed list, requiring exact consumption.
	pub fn read_serializable_list_var_bytes<T: NeoSerializable>(
		&mut self,
	) -> Result<Vec<T>, CodecError> {
		self.read_serializable_list_var_bytes_bounded(usize::MAX, usize::MAX)
	}

	/// Limit both the encoded payload size and the number of decoded items.
	/// Oversized or truncated frames leave the cursor at their prefix. A complete
	/// frame is consumed even if an item fails or the item limit is exceeded.
	pub fn read_serializable_list_var_bytes_bounded<T: NeoSerializable>(
		&mut self,
		max_bytes: usize,
		max_items: usize,
	) -> Result<Vec<T>, CodecError> {
		let mut frame = Decoder::new(self.read_var_bytes_ref(max_bytes)?);
		let mut list = Vec::new();
		while frame.available() > 0 {
			if list.len() == max_items {
				return Err(CodecError::InvalidEncoding(format!(
					"List exceeds maximum of {max_items} items"
				)));
			}
			list.push(frame.read_list_item()?);
		}
		Ok(list)
	}

	/// Read a canonical value, leaving the cursor unchanged on failure.
	pub fn read_canonical<S: neo3_codec::Serializable>(&mut self) -> Result<S, CodecError> {
		self.read_checked(|input| {
			S::deserialize(&mut input.reader).map_err(|e| CodecError::CanonicalIo(e.to_string()))
		})
	}

	/// Marks the current read position.
	pub fn mark(&mut self) {
		self.marker = self.reader.position();
	}

	/// Resets the read position to the last mark.
	pub fn reset(&mut self) {
		let _ = self.reader.set_position(self.marker);
	}
}

#[cfg(test)]
mod tests {
	use crate::codec::{CodecError, Decoder, Encoder};
	use neo3_primitives::UInt160;

	#[test]
	fn legacy_bigint_consumes_the_declared_payload_only() {
		for (bytes, value) in [
			(&[0, 42][..], 0),
			(&[1, 0x81, 42], -1),
			(&[2, 0xff, 0, 42], 255),
			(&[2, 1, 0x81, 42], -257),
			(&[0x4c, 2, 1, 1, 42], 257),
			(&[0x4d, 2, 0, 1, 1, 42], 257),
			(&[0x4e, 2, 0, 0, 0, 1, 1, 42], 257),
		] {
			let mut decoder = Decoder::new(bytes);
			assert_eq!(decoder.read_bigint().unwrap(), value.into());
			assert_eq!(decoder.read_u8_safe().unwrap(), 42);
		}
		assert!(Decoder::new(&[2, 1]).read_bigint().is_err());
	}

	#[test]
	fn test_read_var_int_rejects_non_canonical_forms() {
		let cases: [(&[u8], &str); 3] = [
			(&[0xfd, 0x01, 0x00], "3-byte form"),
			(&[0xfe, 0x01, 0x00, 0x00, 0x00], "5-byte form"),
			(&[0xff, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], "9-byte form"),
		];
		for (bytes, form) in cases {
			let err = Decoder::new(bytes).read_var_int().unwrap_err();
			assert!(
				matches!(err, CodecError::InvalidEncoding(_)),
				"expected non-canonical rejection for {form}"
			);
			assert!(
				err.to_string().contains("Non-canonical"),
				"missing diagnostic for {form}: {err}"
			);
		}
	}

	#[test]
	fn test_read_var_int_truncated_returns_error() {
		let cases: [&[u8]; 4] =
			[&[], &[0xfd], &[0xfe, 0x00, 0x00], &[0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]];
		for bytes in cases {
			assert!(Decoder::new(bytes).read_var_int().is_err());
		}
	}

	#[test]
	fn test_read_var_int_matches_canonical_reader() {
		// 256 encoded as VarInt: 0xfd 0x00 0x01 (u16 LE) — accepted identically
		// by the canonical MemoryReader.
		let bytes = [0xfd_u8, 0x00, 0x01];
		assert_eq!(Decoder::new(&bytes).read_var_int().unwrap(), 256);
		let mut canonical_reader = neo3_codec::MemoryReader::new(&bytes);
		assert_eq!(canonical_reader.read_var_uint().unwrap(), 256);
	}

	#[test]
	fn test_read_canonical_serializable_roundtrip() {
		let value = UInt160::from([0x44u8; 20]);

		let mut encoder = Encoder::new();
		encoder.write_bytes(&value.to_bytes());

		let bytes = encoder.to_bytes();
		let mut decoder = Decoder::new(&bytes);
		let back: UInt160 = decoder.read_canonical().unwrap();
		assert_eq!(back, value);
		assert_eq!(decoder.available(), 0);
	}

	#[test]
	fn test_read_u16_is_little_endian() {
		let bytes = [0x00_u8, 0x01_u8];
		assert_eq!(
			Decoder::new(&bytes)
				.read_u16()
				.expect("read_u16 should decode [0x00, 0x01] as 256"),
			256
		);

		let bytes = [0x01_u8, 0x00_u8];
		assert_eq!(
			Decoder::new(&bytes)
				.read_u16()
				.expect("read_u16 should decode [0x01, 0x00] as 1"),
			1
		);
	}

	#[test]
	fn test_read_var_int_u16_is_little_endian() {
		// 256 encoded as VarInt: 0xfd 0x00 0x01 (u16 LE)
		let bytes = [0xfd_u8, 0x00_u8, 0x01_u8];
		assert_eq!(
			Decoder::new(&bytes)
				.read_var_int()
				.expect("read_var_int should decode VarInt 256 (0xfd 0x00 0x01)"),
			256
		);
	}

	#[test]
	fn test_read_var_bytes_bounded_rejects_excess_length() {
		let bytes = [3_u8, b'a', b'b', b'c'];
		let err = Decoder::new(&bytes).read_var_bytes_bounded(2).unwrap_err();
		assert!(matches!(err, crate::codec::CodecError::InvalidEncoding(_)));
	}

	#[test]
	fn test_read_var_string_bounded_rejects_excess_length() {
		let bytes = [3_u8, b'a', b'b', b'c'];
		let err = Decoder::new(&bytes).read_var_string_bounded(2).unwrap_err();
		assert!(matches!(err, crate::codec::CodecError::InvalidEncoding(_)));
	}

	#[test]
	fn borrowed_reads_share_input_and_preserve_bounds_checks() {
		let input = [3, 4, 5, 6, 7];
		let mut reader = Decoder::new(&input);
		let payload = reader.read_var_bytes_ref(3).unwrap();
		assert_eq!(payload.as_ptr(), input[1..].as_ptr());
		assert!(reader.read_bytes_ref(usize::MAX).is_err());
		assert_eq!(reader.read_bytes_ref(1).unwrap(), &[7]);
		assert_eq!(payload, &[4, 5, 6]);
		assert!(Decoder::new(&input).read_var_bytes_ref(2).is_err());
		assert!(Decoder::new(&[0xfd, 1, 0, 7]).read_var_bytes_ref(10).is_err());
	}

	#[test]
	fn only_fixed_strings_strip_padding() {
		let mut writer = Encoder::new();
		writer.write_var_string("abc\0\0");
		writer.write_fixed_string(&Some("abc".into()), 5).unwrap();
		let mut reader = Decoder::new(writer.as_bytes());
		assert_eq!(reader.read_var_string().unwrap(), "abc\0\0");
		assert_eq!(reader.read_fixed_string(5).unwrap(), "abc");
		assert_eq!(reader.available(), 0);
		assert!(Decoder::new(b"a\0b").read_fixed_string(3).is_err());
		assert!(Decoder::new(&[1, 0xff]).read_var_string().is_err());
	}

	#[test]
	fn failed_length_and_count_reads_leave_the_cursor_and_mark_intact() {
		for bad in [&[0xfd, 1, 0][..], &[0xfe, 1], &[0xff; 9]] {
			let mut reader = Decoder::new(bad);
			assert!(reader.read_var_int().is_err());
			assert_eq!(reader.position(), 0);
		}
		let bytes = [0x77, 2, 1, 2];
		let mut reader = Decoder::new(&bytes);
		reader.mark();
		reader.advance(1).unwrap();
		assert!(reader.read_var_bytes_ref(1).is_err());
		assert_eq!(reader.position(), 1);
		assert!(reader.read_serializable_list_bounded::<u8>(1).is_err());
		assert_eq!(reader.position(), 1);
		assert!(reader.read_serializable_list::<UInt160>().is_err());
		assert_eq!(reader.position(), 1);
		assert_eq!(reader.read_serializable_list::<u8>().unwrap(), vec![1, 2]);
		reader.reset();
		assert_eq!(reader.read_u8_safe().unwrap(), 0x77);
		let mut truncated = Decoder::new(&[2, 1]);
		assert!(truncated.read_var_bytes().is_err());
		assert_eq!(truncated.position(), 0);
	}

	#[test]
	fn failed_witness_reads_do_not_consume_a_partial_value() {
		use crate::builder::Witness;
		let mut reader = Decoder::new(&[0, 1]);
		assert!(reader.read_serializable::<Witness>().is_err());
		assert_eq!(reader.position(), 0);
		assert!(reader.read_canonical::<Witness>().is_err());
		assert_eq!(reader.position(), 0);
	}

	#[test]
	fn byte_frames_round_trip_and_limits_preserve_field_boundaries() {
		let values = [UInt160::from([1; 20]), UInt160::from([2; 20])];
		let mut writer = Encoder::new();
		writer.write_serializable_variable_bytes(&values[0]).unwrap();
		writer.write_serializable_variable_list_bytes(&values).unwrap();
		writer.write_serializable_variable_list(&values).unwrap();
		writer.write_u8(42);
		let mut reader = Decoder::new(writer.as_bytes());
		assert!(reader.read_serializable_var_bytes_bounded::<UInt160>(19).is_err());
		assert_eq!(reader.read_serializable_var_bytes_bounded::<UInt160>(20).unwrap(), values[0]);
		assert!(reader.read_serializable_list_var_bytes_bounded::<UInt160>(39, 2).is_err());
		assert_eq!(
			reader.read_serializable_list_var_bytes_bounded::<UInt160>(40, 2).unwrap(),
			values
		);
		assert_eq!(reader.read_serializable_list_bounded::<UInt160>(2).unwrap(), values);
		assert_eq!(reader.read_u8_safe().unwrap(), 42);

		for bytes in [[2, 1, 2, 42], [2, 3, 4, 42]] {
			let mut reader = Decoder::new(&bytes);
			assert!(reader.read_serializable_var_bytes::<u8>().is_err());
			assert_eq!(reader.read_u8_safe().unwrap(), 42);
			let mut reader = Decoder::new(&bytes);
			assert!(reader.read_serializable_list_var_bytes_bounded::<u8>(2, 1).is_err());
			assert_eq!(reader.read_u8_safe().unwrap(), 42);
		}
		let mut empty = Decoder::new(&[0, 0, 0, 42]);
		assert!(empty.read_serializable_var_bytes::<u8>().is_err());
		assert!(empty.read_serializable_list_var_bytes_bounded::<u8>(0, 0).unwrap().is_empty());
		assert!(empty.read_serializable_list_bounded::<u8>(0).unwrap().is_empty());
		assert_eq!(empty.read_u8_safe().unwrap(), 42);
	}

	#[test]
	fn malformed_list_element_cannot_read_the_following_field() {
		let mut bytes = [0; 21];
		bytes[0] = 19;
		bytes[20] = 0xab;
		let mut reader = Decoder::new(&bytes);
		assert!(reader.read_serializable_list_var_bytes::<UInt160>().is_err());
		assert_eq!(reader.read_u8_safe().unwrap(), 0xab);
	}
}
