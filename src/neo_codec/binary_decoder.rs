//! Binary decoder for the Neo N3 wire format.
//!
//! All primitive reads delegate to the canonical [`neo3_codec::MemoryReader`],
//! so the SDK and the node can never disagree on var-int, fixed-size integer,
//! or byte-array decoding.

use crate::codec::{CodecError, NeoSerializable};
use num_bigint::{BigInt, Sign};
use neo3_codec::MemoryReader;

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
            neo3_codec::IoError::Io(e) => CodecError::CanonicalIo(e.to_string()),
        }
    }
}

/// A binary decoder that reads from a byte slice.
///
/// Every read delegates to [`MemoryReader`](neo3_codec::MemoryReader), so the
/// SDK and the node produce identical decoding.

#[derive(Debug, Clone)]
pub struct Decoder<'a> {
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
        Self { reader: MemoryReader::new(data), marker: 0 }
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
    pub fn read_bool(&mut self) -> bool {
        match self.reader.read_u8() {
            Ok(b) => b == 1,
            Err(_) => panic!("read_bool: buffer underflow"),
        }
    }

    /// Reads an unsigned 8-bit integer. Panics at EOF.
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

    /// Reads a NEO BigInteger (variable-length little-endian with sign bit).
    pub fn read_bigint(&mut self) -> Result<BigInt, CodecError> {
        let byte = self.read_u8_safe()?;

        let negative = byte & 0x80 != 0;
        let len = match byte {
            0..=0x4b => 1,
            0x4c => self.read_u8_safe()? as usize,
            0x4d => self.read_u16()? as usize,
            0x4e => self.read_u32()? as usize,
            _ => return Err(CodecError::InvalidFormat),
        };

        let mut bytes = self.read_bytes(len)?;
        if negative {
            if let Some(byte) = bytes.last_mut() {
                *byte ^= 0x80;
            } else if len == 0 {
                return Err(CodecError::InvalidFormat);
            }
        }
        let sign = if negative { Sign::Minus } else { Sign::Plus };
        Ok(BigInt::from_bytes_le(sign, &bytes))
    }

    /// Reads an encoded EC point (33 bytes: 1-byte prefix + 32-byte X).
    pub fn read_encoded_ec_point(&mut self) -> Result<Vec<u8>, CodecError> {
        let prefix = self.read_u8_safe()?;
        match prefix {
            0x02 | 0x03 => {
                let coord = self.read_bytes(32)?;
                let mut point = Vec::with_capacity(33);
                point.push(prefix);
                point.extend_from_slice(&coord);
                Ok(point)
            },
            _ => Err(CodecError::InvalidEncoding("Invalid encoded EC point".to_string())),
        }
    }

    /// Reads `length` bytes into an owned vector.
    pub fn read_bytes(&mut self, length: usize) -> Result<Vec<u8>, CodecError> {
        self.reader.read_bytes(length).map_err(CodecError::from)
    }

    /// Reads a variable-length byte slice (var-int length prefix + bytes).
    pub fn read_var_bytes(&mut self) -> Result<Vec<u8>, CodecError> {
        let len: usize = self
            .read_var_int()?
            .try_into()
            .map_err(|_| CodecError::InvalidEncoding("Invalid length".into()))?;
        self.read_bytes(len)
    }

    /// Reads a variable-length byte slice with a maximum length.
    pub fn read_var_bytes_bounded(&mut self, max_len: usize) -> Result<Vec<u8>, CodecError> {
        let len: usize = self
            .read_var_int()?
            .try_into()
            .map_err(|_| CodecError::InvalidEncoding("Invalid length".into()))?;
        if len > max_len {
            return Err(CodecError::InvalidEncoding(format!(
                "VarBytes length {len} exceeds maximum {max_len}"
            )));
        }
        self.read_bytes(len)
    }

    /// Reads a variable-length integer.
    ///
    /// The wire-form decoding is delegated to the canonical `neo-io`
    /// implementation; the SDK keeps its stricter contract on top:
    /// multi-byte forms must not be used for values that fit in a shorter
    /// canonical form.
    pub fn read_var_int(&mut self) -> Result<i64, CodecError> {
        let pos_before = self.reader.position();
        let value = self.reader.read_var_int(u64::MAX).map_err(CodecError::from)?;
        let width = self.reader.position() - pos_before;

        match width {
            3 if value < 0xFD => {
                return Err(CodecError::InvalidEncoding(
                    "Non-canonical VarInt: 3-byte form used for value < 0xFD".to_string(),
                ));
            },
            5 if value < 0x10000 => {
                return Err(CodecError::InvalidEncoding(
                    "Non-canonical VarInt: 5-byte form used for value < 0x10000".to_string(),
                ));
            },
            9 if value < 0x100000000 => {
                return Err(CodecError::InvalidEncoding(
                    "Non-canonical VarInt: 9-byte form used for value < 0x100000000".to_string(),
                ));
            },
            _ => {},
        }
        i64::try_from(value)
            .map_err(|_| CodecError::InvalidEncoding("VarInt value too large for i64".to_string()))
    }

    /// Reads a variable-length UTF-8 string.
    pub fn read_var_string(&mut self) -> Result<String, CodecError> {
        let bytes = self.read_var_bytes()?;
        let string =
            String::from_utf8(bytes).map_err(|e| CodecError::InvalidEncoding(e.to_string()))?;
        Ok(string.trim_end_matches(char::from(0)).to_string())
    }

    /// Reads a variable-length UTF-8 string with a maximum length.
    pub fn read_var_string_bounded(&mut self, max_len: usize) -> Result<String, CodecError> {
        let bytes = self.read_var_bytes_bounded(max_len)?;
        let string =
            String::from_utf8(bytes).map_err(|e| CodecError::InvalidEncoding(e.to_string()))?;
        Ok(string.trim_end_matches(char::from(0)).to_string())
    }

    /// Reads a push byte slice (PUSHDATA1/PUSHDATA2/PUSHDATA4 opcode + length + data).
    pub fn read_push_bytes(&mut self) -> Result<Vec<u8>, CodecError> {
        let opcode = self.read_u8_safe()?;
        let len = match OpCode::try_from(opcode)? {
            OpCode::PUSHDATA1 => self.read_u8_safe()? as usize,
            OpCode::PUSHDATA2 => self.read_u16().map_err(|e| {
                CodecError::InvalidEncoding(format!("Failed to read u16: {e}"))
            })? as usize,
            OpCode::PUSHDATA4 => self.read_u32().map_err(|e| {
                CodecError::InvalidEncoding(format!("Failed to read u32: {e}"))
            })? as usize,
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

        let bytes = self.read_bytes(count)?;
        Ok(BigInt::from_signed_bytes_le(&bytes))
    }

    /// Reads a push string (PUSHDATA* + UTF-8 decode).
    pub fn read_push_string(&mut self) -> Result<String, CodecError> {
        let bytes = self.read_push_bytes()?;
        String::from_utf8(bytes)
            .map_err(|_| CodecError::InvalidEncoding("Invalid UTF-8".to_string()))
    }

    /// Reads a `NeoSerializable` value from the decoder.
    pub fn read_serializable<T: NeoSerializable>(&mut self) -> Result<T, CodecError> {
        T::decode(self).map_err(|_e| CodecError::InvalidFormat)
    }

    fn read_serializable_list_len(&mut self) -> Result<usize, CodecError> {
        let len = self.read_var_int()?;
        len.try_into()
            .map_err(|_| CodecError::InvalidEncoding("Invalid list length".into()))
    }

    /// Reads a bounded list of `NeoSerializable` values.
    pub fn read_serializable_list_bounded<T: NeoSerializable>(
        &mut self,
        max_len: usize,
    ) -> Result<Vec<T>, CodecError> {
        let len = self.read_serializable_list_len()?;
        if len > max_len {
            return Err(CodecError::InvalidEncoding(format!(
                "List length {len} exceeds maximum {max_len}"
            )));
        }
        if len > self.available() {
            return Err(CodecError::InvalidEncoding(
                "List length exceeds remaining bytes".to_string(),
            ));
        }

        let mut list = Vec::with_capacity(len);
        for _ in 0..len {
            list.push(T::decode(self).map_err(|_e| CodecError::InvalidFormat)?);
        }
        Ok(list)
    }

    /// Reads a list of `NeoSerializable` values.
    pub fn read_serializable_list<T: NeoSerializable>(&mut self) -> Result<Vec<T>, CodecError> {
        let len = self.read_serializable_list_len()?;
        if len > self.available() {
            return Err(CodecError::InvalidEncoding(
                "List length exceeds remaining bytes".to_string(),
            ));
        }

        let mut list = Vec::with_capacity(len);
        for _ in 0..len {
            list.push(T::decode(self).map_err(|_e| CodecError::InvalidFormat)?);
        }
        Ok(list)
    }

    /// Reads a list of `NeoSerializable` values, validating exact consumption.
    pub fn read_serializable_list_var_bytes<T: NeoSerializable>(
        &mut self,
    ) -> Result<Vec<T>, CodecError> {
        let len = self.read_serializable_list_len()?;
        if len > self.available() {
            return Err(CodecError::InvalidEncoding(
                "List length exceeds remaining bytes".to_string(),
            ));
        }

        let start = self.reader.position();
        let end = start.checked_add(len).ok_or_else(|| {
            CodecError::InvalidEncoding("List length overflow".into())
        })?;

        let mut list = Vec::with_capacity(len);
        while self.reader.position() < end {
            let before = self.reader.position();
            list.push(T::decode(self).map_err(|_e| CodecError::InvalidFormat)?);
            if self.reader.position() == before {
                return Err(CodecError::InvalidFormat);
            }
        }

        if self.reader.position() != end {
            return Err(CodecError::InvalidFormat);
        }

        Ok(list)
    }

    /// Reads a value implementing the canonical `neo-io` `Serializable` trait.
    pub fn read_canonical<S: neo3_codec::Serializable>(&mut self) -> Result<S, CodecError> {
        S::deserialize(&mut self.reader)
            .map_err(|e| CodecError::CanonicalIo(e.to_string()))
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
    use num_bigint::BigInt;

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
}
