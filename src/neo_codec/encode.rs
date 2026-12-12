use std::fmt::Debug;

use crate::codec::{CodecError, Decoder, Encoder};
use neo3_codec::var_int;
use neo3_primitives::{UInt160, UInt256};
use primitive_types::{H160, H256};

/// SDK binary serialization for standalone values and composite payloads.
///
/// Implement `encode_checked` for types whose encoding can fail. Existing
/// infallible implementations only need `encode`.
pub trait NeoSerializable {
	type Error: Send + Sync + Debug;

	fn size(&self) -> usize;
	/// Legacy encoding without a return value.
	fn encode(&self, writer: &mut Encoder);

	/// Encode a value, reporting invalid data to the enclosing serializer.
	/// The default delegates to `encode` for existing infallible types.
	fn encode_checked(&self, writer: &mut Encoder) -> Result<(), Self::Error> {
		self.encode(writer);
		Ok(())
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized;
	fn to_array(&self) -> Vec<u8>;
}

// The canonical node wires hash primitives little-endian (`UInt160` in
// `neo-io`), while the SDK `H160` stores big-endian display order, so the
// bytes are reversed on both directions.
impl NeoSerializable for H160 {
	type Error = CodecError;
	fn size(&self) -> usize {
		UInt160::LENGTH
	}
	fn encode(&self, writer: &mut Encoder) {
		let mut wire = *self.as_fixed_bytes();
		wire.reverse();
		writer.write_bytes(&wire);
	}

	fn decode(reader: &mut Decoder) -> Result<Self, Self::Error>
	where
		Self: Sized,
	{
		let mut display = <[u8; 20]>::try_from(reader.read_bytes_ref(UInt160::LENGTH)?)
			.map_err(|_| CodecError::InvalidFormat)?;
		display.reverse();
		Ok(H160(display))
	}

	fn to_array(&self) -> Vec<u8> {
		let mut wire = self.as_fixed_bytes().to_vec();
		wire.reverse();
		wire
	}
}

// Mirrors the canonical `UInt256` wire form: little-endian bytes, reversed
// from the SDK `H256` big-endian display order.
impl NeoSerializable for H256 {
	type Error = CodecError;

	fn size(&self) -> usize {
		UInt256::LENGTH
	}
	fn encode(&self, writer: &mut Encoder) {
		let mut wire = *self.as_fixed_bytes();
		wire.reverse();
		writer.write_bytes(&wire);
	}

	fn decode(reader: &mut Decoder) -> Result<Self, CodecError>
	where
		Self: Sized,
	{
		let mut display = <[u8; 32]>::try_from(reader.read_bytes_ref(UInt256::LENGTH)?)
			.map_err(|_| CodecError::InvalidFormat)?;
		display.reverse();
		Ok(H256(display))
	}

	fn to_array(&self) -> Vec<u8> {
		let mut wire = self.as_fixed_bytes().to_vec();
		wire.reverse();
		wire
	}
}

impl NeoSerializable for u8 {
	type Error = CodecError;

	fn size(&self) -> usize {
		1
	}
	fn encode(&self, writer: &mut Encoder) {
		writer.write_u8(*self);
	}

	fn decode(reader: &mut Decoder) -> Result<Self, CodecError>
	where
		Self: Sized,
	{
		reader.read_u8_safe()
	}

	fn to_array(&self) -> Vec<u8> {
		vec![*self]
	}
}

// Compat mapping: canonical neo-primitives hashes (see [`crate::neo_core`])
// implement the SDK wire format, mirroring the canonical `Serializable` impls
// in `neo-io` — raw fixed-width bytes, no length prefix.
impl NeoSerializable for UInt160 {
	type Error = CodecError;

	fn size(&self) -> usize {
		UInt160::LENGTH
	}

	fn encode(&self, writer: &mut Encoder) {
		writer.write_bytes(&self.to_array());
	}

	fn decode(reader: &mut Decoder) -> Result<Self, CodecError>
	where
		Self: Sized,
	{
		let bytes = reader.read_bytes_ref(UInt160::LENGTH)?;
		Self::from_bytes(bytes).map_err(|_| CodecError::InvalidFormat)
	}

	fn to_array(&self) -> Vec<u8> {
		self.to_bytes()
	}
}

impl NeoSerializable for UInt256 {
	type Error = CodecError;

	fn size(&self) -> usize {
		UInt256::LENGTH
	}

	fn encode(&self, writer: &mut Encoder) {
		writer.write_bytes(&self.to_array());
	}

	fn decode(reader: &mut Decoder) -> Result<Self, CodecError>
	where
		Self: Sized,
	{
		let bytes = reader.read_bytes_ref(UInt256::LENGTH)?;
		Self::from_bytes(bytes).map_err(|_| CodecError::InvalidFormat)
	}

	fn to_array(&self) -> Vec<u8> {
		self.to_bytes()
	}
}

pub trait VarSizeTrait {
	fn var_size(&self) -> usize;

	/// Wire-size table delegated to the canonical `neo-io` implementation (see
	/// [`crate::neo_core`]): 1 byte below `0xFD`, then `0xFD`+u16, `0xFE`+u32,
	/// `0xFF`+u64.
	fn get_var_size(i: usize) -> usize {
		var_int::encoded_len(i as u64)
	}
}

impl<T: NeoSerializable> VarSizeTrait for Vec<T> {
	fn var_size(&self) -> usize {
		let count_var_size = Self::get_var_size(self.len());
		count_var_size + self.iter().map(|item| item.size()).sum::<usize>()
	}
}

impl<T: NeoSerializable> VarSizeTrait for &[T] {
	fn var_size(&self) -> usize {
		let count_var_size = Self::get_var_size(self.len());
		count_var_size + self.iter().map(|item| item.size()).sum::<usize>()
	}
}

// fn var_size_of_serializables<T: NeoSerializable>(elements: &[T]) -> usize {
// 	let count_var_size = elements.len();
// 	count_var_size + elements.iter().map(|item| item.size()).sum::<usize>()
// }

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_uint160_matches_h160_wire_format() {
		let h160 = H160::from([0x11u8; 20]);
		let uint160 = UInt160::from([0x11u8; 20]);

		let mut encoder = Encoder::new();
		uint160.encode(&mut encoder);
		assert_eq!(encoder.to_bytes(), h160.to_array());

		// The SDK and canonical wire formats must be byte-identical.
		let canonical =
			<UInt160 as neo3_codec::SerializableExtensions>::to_array(&uint160).unwrap();
		assert_eq!(encoder.to_bytes(), canonical);

		let bytes = h160.to_array();
		let mut decoder = Decoder::new(&bytes);
		assert_eq!(UInt160::decode(&mut decoder).unwrap(), uint160);
		assert_eq!(decoder.available(), 0);
	}

	#[test]
	fn test_uint256_matches_h256_wire_format() {
		let h256 = H256::from([0x22u8; 32]);
		let uint256 = UInt256::from([0x22u8; 32]);

		let mut encoder = Encoder::new();
		uint256.encode(&mut encoder);
		assert_eq!(encoder.to_bytes(), h256.to_array());

		let bytes = h256.to_array();
		let mut decoder = Decoder::new(&bytes);
		assert_eq!(UInt256::decode(&mut decoder).unwrap(), uint256);
		assert_eq!(decoder.available(), 0);
	}

	#[test]
	fn test_uint160_decode_rejects_truncated_input() {
		let bytes = [0x01u8; 19];
		let mut decoder = Decoder::new(&bytes);
		assert!(matches!(UInt160::decode(&mut decoder), Err(CodecError::IndexOutOfBounds(_))));
	}
}
