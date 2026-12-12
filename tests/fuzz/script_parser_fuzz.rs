//! Fuzz testing for NeoVM script parsing
//! This test validates that the SDK correctly handles malformed or edge-case scripts
//! Uses real SDK APIs from neo_types for genuine code exercise.

use neo3::{
	builder::{
		InvocationScript, ScriptBuilder, ScriptBuilderExt, ScriptReader, VerificationScript,
		Witness,
	},
	codec::{Decoder, Encoder, NeoSerializable},
	config::NeoConstants,
	neo_types::{OpCode, StackItem},
};

use proptest::prelude::*;

proptest! {
	#[test]
	fn witness_scripts_have_exact_length_prefixes(
		raw in prop::collection::vec(any::<u8>(), 0..=NeoConstants::MAX_WITNESS_SCRIPT_SIZE as usize),
		tail in any::<u8>(),
	) {
		let script = InvocationScript::new_with_script(raw.clone());
		let mut encoded = script.try_to_array().unwrap();
		prop_assert_eq!(encoded.len(), script.size());
		let parsed = InvocationScript::try_from_serialized_script(&encoded).unwrap();
		prop_assert_eq!(parsed.into_script(), raw.clone());
		let verification = VerificationScript::try_from_serialized_script(&encoded).unwrap();
		prop_assert_eq!(verification.into_script(), raw);
		let truncated = &encoded[..encoded.len()-1];
		prop_assert!(InvocationScript::try_from_serialized_script(truncated).is_err());
		prop_assert!(VerificationScript::try_from_serialized_script(truncated).is_err());
		encoded.push(tail);
		prop_assert!(InvocationScript::try_from_serialized_script(&encoded).is_err());
		prop_assert!(VerificationScript::try_from_serialized_script(&encoded).is_err());
		let mut reader = Decoder::new(&encoded);
		prop_assert_eq!(reader.read_serializable::<InvocationScript>().unwrap(),script);
		prop_assert_eq!(reader.remaining_slice(), &[tail]);
	}

	#[test]
	fn framed_witness_lists_never_consume_the_next_field(
		pairs in prop::collection::vec(
			(prop::collection::vec(any::<u8>(),0..40),prop::collection::vec(any::<u8>(),0..40)),
			1..12,
		),
		tail in any::<u8>(),
	) {
		let witnesses: Vec<_> = pairs.into_iter().map(|(a,b)| Witness::new_with_scripts(a,b)).collect();
		let size: usize = witnesses.iter().map(NeoSerializable::size).sum();
		let mut out = Encoder::new();
		out.write_serializable_variable_list_bytes(&witnesses).unwrap();
		out.write_u8(tail);
		let mut reader = Decoder::new(out.as_bytes());
		prop_assert!(reader.read_serializable_list_var_bytes_bounded::<Witness>(size-1,witnesses.len()).is_err());
		prop_assert_eq!(reader.position(), 0);
		let mut copy = reader.clone();
		prop_assert!(copy.read_serializable_list_var_bytes_bounded::<Witness>(size,witnesses.len()-1).is_err());
		prop_assert_eq!(copy.remaining_slice(), &[tail]);
		let decoded = reader.read_serializable_list_var_bytes_bounded::<Witness>(size,witnesses.len()).unwrap();
		prop_assert_eq!(decoded,witnesses);
		prop_assert_eq!(reader.remaining_slice(), &[tail]);
	}
}

proptest! {
	#[test]
	fn decoded_instructions_are_contiguous_or_report_the_first_error(script in prop::collection::vec(any::<u8>(),0..512)) {
		let mut offset=0;
		let mut iter=ScriptReader::instructions(&script);
		for instruction in iter.by_ref() {
			match instruction {
				Ok(instruction)=>{
					prop_assert_eq!(instruction.pointer(),offset);
					prop_assert_eq!(instruction.opcode().byte(),script[offset]);
					let next=offset+instruction.size();
					prop_assert!(next>offset && next<=script.len());
					let operand=offset+1+instruction.opcode().operand_prefix();
					prop_assert_eq!(&script[operand..next],instruction.operand());
					offset=next;
				}
				Err(err)=>{
					prop_assert_eq!(err.offset,offset);
					prop_assert!(offset<script.len());
					prop_assert_eq!(ScriptReader::try_convert_to_op_code_string(&script).unwrap_err(),err);
					prop_assert!(ScriptReader::convert_to_op_code_string(&script).ends_with("<invalid instruction>\n"));
					break;
				}
			}
		}
		prop_assert!(iter.next().is_none());
		if offset==script.len() {
			prop_assert_eq!(ScriptReader::try_convert_to_op_code_string(&script).unwrap(), ScriptReader::convert_to_op_code_string(&script));
		}
	}
}

/// Test NEP-17 balance response parsing with real types
#[test]
fn test_stack_item_deserialization_edge_cases() {
	use serde_json::json;

	let stack_cases = vec![
		json!({"type": "Any"}),
		json!({"type": "Boolean", "value": true}),
		json!({"type": "Integer", "value": "42"}),
		json!({"type": "Integer", "value": "-123"}),
		json!({"type": "ByteString", "value": "SGVsbG8gV29ybGQ="}), // base64 encoded "Hello World"
		json!({"type": "Buffer", "value": "AQIDBA=="}),
		json!({"type": "Array", "value": [{"type": "Integer", "value": "1"}, {"type": "Boolean", "value": false}]}),
		json!({"type": "Struct", "value": []}),
		json!({"type": "Map", "value": [{"key": {"type": "Integer", "value": "0"}, "value": {"type": "Any"}}]}),
	];

	for json_val in stack_cases {
		let item: StackItem = serde_json::from_value(json_val.clone()).unwrap();
		assert_eq!(serde_json::to_value(item).unwrap(), json_val);
	}
}

#[test]
fn pushdata_lengths_and_operands_survive_disassembly() {
	for len in [0, 1, 254, 255, 256, 257, 65534, 65535, 65536] {
		let mut builder = ScriptBuilder::new();
		builder.push_data(vec![0xff; len]).op_code(&[OpCode::RET]);
		let script = builder.to_bytes();
		let first = ScriptReader::instructions(&script).next().unwrap().unwrap();
		let expected = match len {
			0..=255 => OpCode::PUSHDATA1,
			256..=65535 => OpCode::PUSHDATA2,
			_ => OpCode::PUSHDATA4,
		};
		assert_eq!(first.opcode(), expected);
		assert_eq!(first.operand(), vec![0xff; len]);
		assert_eq!(first.size() + 1, script.len());
		assert_eq!(
			ScriptReader::instructions(&script).nth(1).unwrap().unwrap().opcode(),
			OpCode::RET
		);
		for end in [1, expected.operand_prefix(), first.size() - 1] {
			assert_eq!(
				ScriptReader::try_convert_to_op_code_string(&script[..end]).unwrap_err().offset,
				0
			);
		}
	}
}

#[cfg(test)]
mod edge_cases {
	use super::*;

	#[test]
	fn empty_script_has_no_instructions() {
		assert!(ScriptReader::instructions(&[]).next().is_none());
		assert_eq!(ScriptReader::try_convert_to_op_code_string(&[]).unwrap(), "");
	}

	#[test]
	fn opcode_like_operands_are_not_instructions() {
		let script = [0x00, 0xff, 0x41, 0x40, 0x01, 0xfe, 0x02];
		let instructions =
			ScriptReader::instructions(&script).collect::<Result<Vec<_>, _>>().unwrap();
		assert_eq!(instructions.len(), 2);
		assert_eq!(instructions[0].operand(), [0xff]);
		assert_eq!(instructions[1].pointer(), 2);
		assert_eq!(instructions[1].operand(), &script[3..]);
		assert_eq!(
			ScriptReader::try_convert_to_op_code_string(&script).unwrap(),
			"PUSHINT8 ff\nSYSCALL 4001fe02\n"
		);
	}

	#[test]
	fn reports_unknown_opcodes_and_truncated_fixed_operands() {
		for tail in [&[0xfe][..], &[0xff], &[0x00], &[0x41, 1, 2, 3], &[0x0e, 255, 255, 255, 255]] {
			let mut script = vec![0x10, 0x40];
			script.extend_from_slice(tail);
			let err = ScriptReader::try_convert_to_op_code_string(&script).unwrap_err();
			assert_eq!(err.offset, 2);
			assert_eq!(
				ScriptReader::convert_to_op_code_string(&script),
				"PUSH0\nRET\n<invalid instruction>\n"
			);
		}
	}

	#[test]
	fn error_ends_the_instruction_stream() {
		let mut instructions = ScriptReader::instructions(&[0xff, 0x10]);
		assert_eq!(instructions.next().unwrap().unwrap_err().offset, 0);
		assert!(instructions.next().is_none());
		assert!(instructions.next().is_none());
	}

	#[test]
	fn large_script_streams_with_correct_offsets() {
		let script = vec![OpCode::PUSH0.byte(); 65536];
		let mut count = 0;
		for instruction in ScriptReader::instructions(&script) {
			let instruction = instruction.unwrap();
			assert_eq!(instruction.pointer(), count);
			assert_eq!(instruction.opcode(), OpCode::PUSH0);
			count += 1;
		}
		assert_eq!(count, script.len());
	}

	#[test]
	fn test_stack_item_bad_json() {
		use serde_json::json;

		let bad_cases = vec![
			json!(null),
			json!("string"),
			json!(123),
			json!(["not", "a", "stackitem"]),
			json!({"unknown": "type"}),
		];

		for bad_case in bad_cases {
			let result: Result<StackItem, _> = serde_json::from_value(bad_case);
			assert!(result.is_err(), "Should reject invalid JSON structure");
		}
	}
}
