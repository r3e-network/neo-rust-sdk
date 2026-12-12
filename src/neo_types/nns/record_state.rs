use serde::{Deserialize, Serialize};

use crate::neo_types::{StackItem, StackValueExt};

use super::RecordType;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Hash)]
pub struct RecordState {
	pub name: String,
	pub record_type: RecordType,
	pub data: String,
}

impl RecordState {
	pub fn new(name: String, record_type: RecordType, data: String) -> Self {
		Self { name, record_type, data }
	}

	/// Decode a NeoNS record without coercing non-text values or truncating the type code.
	pub fn from_stack_item(item: &StackItem) -> Result<Self, &'static str> {
		let Some([name, StackItem::Integer(code), data]) = item.as_array_ref() else {
			return Err("Expected a three-field record with an integer type");
		};
		let record_type = u8::try_from(*code)
			.ok()
			.and_then(|byte| RecordType::try_from(byte).ok())
			.ok_or("Unknown record type")?;
		fn text(item: &StackItem) -> Result<&str, &'static str> {
			let (StackItem::ByteString(bytes) | StackItem::Buffer(bytes)) = item else {
				return Err("Expected a byte string in NNS record");
			};
			std::str::from_utf8(bytes).map_err(|_| "Invalid UTF-8 in NNS record")
		}
		Ok(Self::new(text(name)?.to_owned(), record_type, text(data)?.to_owned()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn malformed_record_types_and_non_utf8_fields_are_rejected() {
		let text = StackItem::ByteString(b"alice.neo".to_vec());
		for invalid in [
			StackItem::Integer(257),
			StackItem::Integer(-240),
			StackItem::Boolean(true),
			StackItem::Pointer(16),
		] {
			let item = StackItem::Array(vec![text.clone(), invalid, text.clone()]);
			assert!(RecordState::from_stack_item(&item).is_err(), "{item:?}");
		}
		for invalid in [StackItem::Buffer(vec![0xff]), StackItem::Boolean(false)] {
			let item = StackItem::Array(vec![text.clone(), StackItem::Integer(16), invalid]);
			assert!(RecordState::from_stack_item(&item).is_err());
		}
	}

	#[test]
	fn record_struct_and_array_share_the_same_shape() {
		let values = vec![
			StackItem::ByteString(b"alice.neo".to_vec()),
			StackItem::Integer(16),
			StackItem::Buffer(b"message".to_vec()),
		];
		for item in [StackItem::Array(values.clone()), StackItem::Struct(values)] {
			let record = RecordState::from_stack_item(&item).unwrap();
			assert_eq!(
				record,
				RecordState::new("alice.neo".into(), RecordType::TXT, "message".into())
			);
		}
	}
}
