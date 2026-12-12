//! Facade over the canonical NeoVM stack value defined by the node (`neo3_vm`).
//!
//! [`StackItem`] is a re-export of [`StackValue`]: the SDK keeps the familiar
//! name and adds the [`StackValueExt`] accessors on top of the node type. The
//! serde form uses the node's JSON-RPC envelope. For standalone RPC input,
//! use [`crate::neo_types::parse_rpc_stack_item`] to check integer precision
//! and VM map keys before accessing the value.
//!
//! - Integer, Boolean, ByteString and Buffer carry their payload as a tuple:
//!   `StackItem::Integer(5)`, `StackItem::ByteString(b"Neo".to_vec())`.
//! - Byte payloads are raw bytes, never Base64 text.
//! - A map is a list of `(key, value)` pairs.
//! - `StackItem::Any` is a type tag only: absent values arrive as `StackItem::Null`.

use std::collections::HashMap;

use num_traits::Zero;
use primitive_types::{H160, H256};

use crate::crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt};
use neo3::prelude::{Address, ScriptHashExtension};

/// SDK name for the canonical NeoVM stack value.
pub use StackValue as StackItem;
/// The canonical NeoVM stack item type tag.
///
/// ```rust
/// use neo3::neo_types::StackItemType;
///
/// assert_eq!(StackItemType::ByteString.to_byte(), 0x28);
/// assert_eq!(StackItemType::from_byte(0x28), Some(StackItemType::ByteString));
/// assert_eq!(StackItemType::InteropInterface.name(), "InteropInterface");
/// ```
pub use neo3_vm::StackItemType;
/// The canonical NeoVM stack value.
pub use neo3_vm::StackValue;

/// SDK accessors for the canonical [`StackValue`].
///
/// Only behaviour the node does not define lives here. For anything the node
/// provides, use the inherent method directly:
///
/// - [`StackValue::as_bytes`] borrows the bytes of `BigInteger`, `ByteString`
///   and `Buffer` values.
/// - [`StackValue::to_bigint`] converts integers, including byte-encoded ones.
/// - [`StackValue::item_type`] reports the NeoVM type tag.
/// - `format!("{item:?}")` renders the debug form.
///
/// ```rust
/// use neo3::neo_types::{StackItem, StackValueExt};
///
/// let name = StackItem::ByteString(b"Neo".to_vec());
/// assert_eq!(name.as_string().as_deref(), Some("Neo"));
///
/// let state = StackItem::Array(vec![StackItem::Integer(7), StackItem::Boolean(true)]);
/// assert_eq!(state.get(0).and_then(|item| item.as_int()), Some(7));
/// assert_eq!(state.get(1).and_then(|item| item.as_bool()), Some(true));
/// ```
pub trait StackValueExt {
	/// Returns the boolean value of a `Boolean` or non-zero `Integer`.
	fn as_bool(&self) -> Option<bool>;

	/// Returns the text of a `ByteString`, `Buffer`, `Integer`, `Boolean` or `BigInteger`.
	fn as_string(&self) -> Option<String>;

	/// Returns a clone of the items of an `Array` or `Struct`.
	fn as_array(&self) -> Option<Vec<StackItem>>;

	/// Returns the items of an `Array` or `Struct` without cloning.
	fn as_array_ref(&self) -> Option<&[StackItem]>;

	/// Returns the `i64` value of an `Integer`, `Boolean`, `Pointer` or a fitting `BigInteger`.
	fn as_int(&self) -> Option<i64>;

	/// Returns the entries of a `Map` as a `HashMap`, cloning every entry.
	fn as_map(&self) -> Option<HashMap<StackItem, StackItem>>;

	/// Returns the entries of a `Map` without cloning.
	fn as_map_entries(&self) -> Option<&[(StackItem, StackItem)]>;

	/// Returns the `Address` of a 20-byte `ByteString` or `Buffer`.
	fn as_address(&self) -> Option<Address>;

	/// Returns the `Secp256r1PublicKey` of a 33-byte `ByteString` or `Buffer`.
	fn as_public_key(&self) -> Option<Secp256r1PublicKey>;

	/// Returns the `H160` of a 20-byte `ByteString` or `Buffer`.
	///
	/// The VM carries a `UInt160` as its little-endian wire bytes; the result
	/// holds the same hash in the SDK display order.
	fn as_hash160(&self) -> Option<H160>;

	/// Returns the `H256` of a 32-byte `ByteString` or `Buffer`.
	///
	/// The VM carries a `UInt256` as its little-endian wire bytes; the result
	/// holds the same hash in the SDK display order.
	fn as_hash256(&self) -> Option<H256>;

	/// Returns the item count of an `Array` or `Struct`.
	fn len(&self) -> Option<usize>;

	/// Returns whether an `Array` or `Struct` is empty.
	fn is_empty(&self) -> Option<bool>;

	/// Returns a clone of the item at `index` of an `Array` or `Struct`.
	fn get(&self, index: usize) -> Option<StackItem>;
}

// StackValue::as_bytes also borrows the representation of BigInteger.
// Hashes and keys require a byte string or buffer, regardless of length.
fn binary_value(item: &StackItem) -> Option<&[u8]> {
	match item {
		StackItem::ByteString(bytes) | StackItem::Buffer(bytes) => Some(bytes),
		_ => None,
	}
}

impl StackValueExt for StackValue {
	fn as_bool(&self) -> Option<bool> {
		match self {
			StackItem::Boolean(value) => Some(*value),
			StackItem::Integer(value) => Some(*value != 0),
			StackItem::BigInteger(_) => self.to_bigint().map(|value| !value.is_zero()),
			_ => None,
		}
	}

	fn as_string(&self) -> Option<String> {
		match self {
			StackItem::ByteString(bytes) | StackItem::Buffer(bytes) => {
				Some(String::from_utf8_lossy(bytes).into_owned())
			},
			StackItem::Integer(value) => Some(value.to_string()),
			StackItem::Boolean(value) => Some(value.to_string()),
			StackItem::BigInteger(_) => self.to_bigint().map(|value| value.to_string()),
			_ => None,
		}
	}

	fn as_array(&self) -> Option<Vec<StackItem>> {
		match self {
			StackItem::Array(value) | StackItem::Struct(value) => Some(value.clone()),
			_ => None,
		}
	}

	fn as_array_ref(&self) -> Option<&[StackItem]> {
		match self {
			StackItem::Array(value) | StackItem::Struct(value) => Some(value.as_slice()),
			_ => None,
		}
	}

	fn as_int(&self) -> Option<i64> {
		match self {
			StackItem::Integer(value) => Some(*value),
			StackItem::Boolean(value) => Some(i64::from(*value)),
			StackItem::Pointer(value) => Some(*value),
			StackItem::BigInteger(_) => self.to_i128()?.try_into().ok(),
			_ => None,
		}
	}

	fn as_map(&self) -> Option<HashMap<StackItem, StackItem>> {
		self.as_map_entries().map(|entries| entries.iter().cloned().collect())
	}

	fn as_map_entries(&self) -> Option<&[(StackItem, StackItem)]> {
		match self {
			StackItem::Map(entries) => Some(entries.as_slice()),
			_ => None,
		}
	}

	fn as_address(&self) -> Option<Address> {
		Some(self.as_hash160()?.to_address())
	}

	fn as_public_key(&self) -> Option<Secp256r1PublicKey> {
		Secp256r1PublicKeyExt::from_bytes(binary_value(self)?).ok()
	}

	fn as_hash160(&self) -> Option<H160> {
		// The node writes little-endian wire bytes. Reverse a fixed array
		// directly into SDK display order without a temporary allocation.
		let mut bytes: [u8; 20] = binary_value(self)?.try_into().ok()?;
		bytes.reverse();
		Some(H160(bytes))
	}

	fn as_hash256(&self) -> Option<H256> {
		let mut bytes: [u8; 32] = binary_value(self)?.try_into().ok()?;
		bytes.reverse();
		Some(H256(bytes))
	}

	fn len(&self) -> Option<usize> {
		self.as_array_ref().map(<[StackItem]>::len)
	}

	fn is_empty(&self) -> Option<bool> {
		self.len().map(|len| len == 0)
	}

	fn get(&self, index: usize) -> Option<StackItem> {
		self.as_array_ref()?.get(index).cloned()
	}
}

#[cfg(test)]
mod tests {
	use neo3::prelude::ScriptHash;

	use super::*;

	#[test]
	fn scalar_accessors_follow_the_node_value_shape() {
		assert_eq!(StackItem::Boolean(true).as_bool(), Some(true));
		assert_eq!(StackItem::Integer(0).as_bool(), Some(false));
		assert_eq!(StackItem::Integer(7).as_int(), Some(7));
		assert_eq!(StackItem::Boolean(true).as_int(), Some(1));
		assert_eq!(StackItem::Pointer(3).as_int(), Some(3));
		assert_eq!(StackItem::BigInteger(vec![0xff, 0x00]).as_int(), Some(255));
		assert_eq!(StackItem::BigInteger(vec![0x00; 17]).as_int(), None);
		assert_eq!(StackItem::Integer(-1).as_string().as_deref(), Some("-1"));
		assert_eq!(StackItem::Boolean(true).as_string().as_deref(), Some("true"));
		assert_eq!(StackItem::ByteString(b"Neo".to_vec()).as_string().as_deref(), Some("Neo"));
		assert_eq!(StackItem::Buffer(b"n4".to_vec()).as_string().as_deref(), Some("n4"));
		assert_eq!(StackItem::BigInteger(vec![0x0a]).as_string().as_deref(), Some("10"));
		assert_eq!(StackItem::Null.as_string(), None);
	}

	#[test]
	fn byte_accessors_only_accept_exact_widths() {
		let hash_bytes = vec![0xab; 20];
		let hash = StackItem::ByteString(hash_bytes.clone());
		assert_eq!(hash.as_hash160(), Some(H160::from_slice(&hash_bytes)));
		assert_eq!(hash.as_hash256(), None);
		assert_eq!(
			StackItem::Buffer(vec![0xcd; 32]).as_hash256(),
			Some(H256::from_slice(&[0xcd; 32]))
		);
		assert_eq!(StackItem::Integer(5).as_hash160(), None);
		assert_eq!(StackItem::Null.as_public_key(), None);
		assert_eq!(StackItem::Integer(5).as_address(), None);
	}

	#[test]
	fn hash_accessors_read_the_node_wire_order() {
		// A UInt160 on the stack is little-endian; the SDK keeps the display order.
		let display = "23ba2703c53263e8d6e522dc32203339dcd8eee9";
		let mut wire = hex::decode(display).unwrap();
		wire.reverse();
		let item = StackItem::ByteString(wire.clone());
		assert_eq!(item.as_hash160().map(|hash| hash.to_hex()), Some(display.to_string()));
		let canonical = neo3_primitives::UInt160::from_bytes(&wire).unwrap();
		assert_eq!(item.as_hash160().map(|hash| hash.to_address()), Some(canonical.to_address()));
		// Same for a UInt256.
		let mut wire256 = vec![0x01; 16];
		wire256.extend_from_slice(&[0x02; 16]);
		let hash256 = StackItem::Buffer(wire256.clone()).as_hash256().unwrap();
		let mut expected = wire256;
		expected.reverse();
		assert_eq!(hash256.as_fixed_bytes(), expected.as_slice());
	}

	#[test]
	fn compound_accessors_cover_arrays_structs_and_maps() {
		let array = StackItem::Array(vec![StackItem::Integer(1), StackItem::Integer(2)]);
		assert_eq!(array.len(), Some(2));
		assert_eq!(array.is_empty(), Some(false));
		assert_eq!(array.get(1), Some(StackItem::Integer(2)));
		assert_eq!(array.get(2), None);
		assert_eq!(array.as_array_ref().map(<[StackItem]>::len), Some(2));
		assert_eq!(
			StackItem::Struct(vec![StackItem::Null]).as_array(),
			Some(vec![StackItem::Null])
		);

		let map = StackItem::Map(vec![
			(StackItem::ByteString(b"to".to_vec()), StackItem::Integer(7)),
			(StackItem::ByteString(b"from".to_vec()), StackItem::Null),
		]);
		let entries = map.as_map_entries().expect("map entries");
		assert_eq!(
			entries,
			&[
				(StackItem::ByteString(b"to".to_vec()), StackItem::Integer(7)),
				(StackItem::ByteString(b"from".to_vec()), StackItem::Null),
			]
		);
		assert_eq!(
			map.as_map()
				.and_then(|values| values.get(&StackItem::ByteString(b"to".to_vec())).cloned()),
			Some(StackItem::Integer(7))
		);
		assert_eq!(StackItem::Null.len(), None);
	}

	#[test]
	fn wire_form_is_the_json_rpc_envelope() {
		let text = r#"{"type":"Map","value":[{"key":{"type":"ByteString","value":"bmFtZQ=="},"value":{"type":"Integer","value":"5"}}]}"#;
		let item: StackItem = serde_json::from_str(text).expect("wire stack item");
		let entries = item.as_map_entries().expect("map entries");
		assert_eq!(entries[0].0.as_string().as_deref(), Some("name"));
		assert_eq!(entries[0].1.as_int(), Some(5));
		assert_eq!(serde_json::to_string(&item).unwrap(), text);
	}

	#[test]
	fn binary_accessors_reject_integers_with_matching_byte_lengths() {
		let large = StackItem::BigInteger(vec![0x11; 20]);
		assert_eq!(large.as_hash160(), None);
		assert_eq!(large.as_address(), None);
		assert_eq!(StackItem::BigInteger(vec![0x11; 32]).as_hash256(), None);
		assert_eq!(StackItem::Buffer(vec![0x11; 20]).as_hash160(), Some(H160::repeat_byte(0x11)));
		assert_eq!(
			StackItem::ByteString(vec![0x11; 32]).as_hash256(),
			Some(H256::repeat_byte(0x11))
		);
	}

	#[test]
	fn address_accessor_decodes_version_bytes() {
		let hash = H160::repeat_byte(0x11);
		let mut reversed = hash.as_bytes().to_vec();
		reversed.reverse();
		let item = StackItem::ByteString(reversed);
		let expected = ScriptHash::from_slice(hash.as_bytes()).to_address();
		assert_eq!(item.as_address(), Some(expected));
	}
}
