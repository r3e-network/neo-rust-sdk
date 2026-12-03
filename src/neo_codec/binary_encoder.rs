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
        self.writer.write_var_int(value as u64).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::Other, e.to_string())
        })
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
        let mut padded = vec![0; length];
        padded[0..bytes.len()].copy_from_slice(bytes);
        self.write_bytes(&padded);
        Ok(())
    }

    /// Writes a length-prefixed byte slice (var-int length + bytes).
    pub fn write_var_bytes(&mut self, bytes: &[u8]) -> Result<(), std::io::Error> {
        self.writer.write_var_bytes(bytes).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::Other, e.to_string())
        })
    }

    /// Writes a fixed `NeoSerializable` value.
    pub fn write_serializable_fixed<S: NeoSerializable>(&mut self, value: &S) {
        value.encode(self);
    }

    /// Writes a fixed list of `NeoSerializable` values.
    pub fn write_serializable_list_fixed<S: NeoSerializable>(&mut self, value: &[S]) {
        value.iter().for_each(|v| v.encode(self));
    }

    /// Writes a variable-length `NeoSerializable` byte payload.
    pub fn write_serializable_variable_bytes<S: NeoSerializable>(
        &mut self,
        values: &S,
    ) -> Result<(), std::io::Error> {
        self.write_var_int(values.to_array().len() as i64)?;
        values.encode(self);
        Ok(())
    }

    /// Writes a variable-length list of `NeoSerializable` values.
    pub fn write_serializable_variable_list<S: NeoSerializable>(
        &mut self,
        values: &[S],
    ) -> Result<(), std::io::Error> {
        self.write_var_int(values.len() as i64)?;
        self.write_serializable_list_fixed(values);
        Ok(())
    }

    /// Writes a variable-length list of `NeoSerializable` values with a byte-length prefix.
    pub fn write_serializable_variable_list_bytes<S: NeoSerializable>(
        &mut self,
        values: &[S],
    ) -> Result<(), std::io::Error> {
        let total_size: usize = values.iter().map(|item| item.to_array().len()).sum();
        self.write_var_int(total_size as i64)?;
        self.write_serializable_list_fixed(values);
        Ok(())
    }

    /// Writes a value implementing the canonical `neo-io` `Serializable` trait.
    pub fn write_canonical<S: Serializable>(&mut self, value: &S) -> Result<(), CodecError> {
        value
            .serialize(&mut self.writer)
            .map_err(|e| CodecError::CanonicalIo(e.to_string()))
    }

    /// Clears the internal buffer.
    pub fn reset(&mut self) {
        self.writer = BinaryWriter::new();
    }

    /// Returns the written bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.writer.to_bytes()
    }
}

impl Hasher for Encoder {
    fn finish(&self) -> u64 {
        let mut hash = 0u64;
        for (i, &byte) in self.writer.as_bytes().iter().enumerate() {
            hash = hash.wrapping_mul(31).wrapping_add(byte as u64);
            if i >= 8 {
                break;
            }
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
}