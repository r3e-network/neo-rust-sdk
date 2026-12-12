use crate::{
	Bytes,
	builder::{BuilderError, InteropService},
};
pub use neo3_vm::Instruction;
use std::{fmt::Write, iter::FusedIterator};

/// A malformed instruction and the byte offset of its opcode.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Invalid NeoVM instruction at byte {offset}: {reason}")]
pub struct ScriptParseError {
	pub offset: usize,
	pub reason: String,
}

impl From<ScriptParseError> for BuilderError {
	fn from(err: ScriptParseError) -> Self {
		Self::InvalidScript(err.to_string())
	}
}

/// A utility struct for reading and interpreting Neo smart contract scripts.
pub struct ScriptReader;

impl ScriptReader {
	/// Retrieves the InteropService code from a given hash.
	///
	/// # Arguments
	///
	/// * `_hash` - A string representation of the hash.
	///
	/// # Returns
	///
	/// An Option containing the InteropService if found, or None if not found.
	///
	/// # Example
	///
	/// ```rust
	/// use neo3::neo_builder::ScriptReader;
	///
	/// let hash = "9bf667ce".to_string();
	/// if let Some(_service) = ScriptReader::get_interop_service_code(hash) {
	///     println!("InteropService found");
	/// } else {
	///     println!("InteropService not found");
	/// }
	/// ```
	pub fn get_interop_service_code(_hash: String) -> Option<InteropService> {
		InteropService::from_hash(_hash)
	}

	/// Decode instructions lazily in byte order, stopping after the first
	/// error. `Instruction::pointer` gives the byte offset. Operands are
	/// consumed with their opcodes, including PUSHDATA length prefixes.
	/// This checks instruction encoding only, without executing the script.
	///
	/// ```
	/// use neo3::{builder::ScriptReader, neo_types::OpCode};
	/// let mut instructions = ScriptReader::instructions(&[0x00, 0xff, 0x40]);
	/// let first = instructions.next().unwrap()?;
	/// assert_eq!(first.opcode(), OpCode::PUSHINT8);
	/// assert_eq!(first.operand(), &[0xff]);
	/// assert_eq!(instructions.next().unwrap()?.pointer(), 2);
	/// assert!(instructions.next().is_none());
	/// # Ok::<(), neo3::builder::ScriptParseError>(())
	/// ```
	pub fn instructions(
		script: &[u8],
	) -> impl FusedIterator<Item = Result<Instruction, ScriptParseError>> + '_ {
		let mut position = 0;
		std::iter::from_fn(move || {
			if position >= script.len() {
				return None;
			}
			let offset = position;
			Some(match Instruction::parse(script, offset) {
				Ok(instruction) => {
					position += instruction.size();
					Ok(instruction)
				},
				Err(err) => {
					position = script.len();
					Err(ScriptParseError { offset, reason: err.to_string() })
				},
			})
		})
		.fuse()
	}

	fn disassemble(script: &[u8], output: &mut String) -> Result<(), ScriptParseError> {
		for instruction in Self::instructions(script) {
			let instruction = instruction?;
			let opcode = instruction.opcode();
			output.push_str(opcode.name());
			let operand = instruction.operand();
			if !operand.is_empty() {
				if opcode.operand_prefix() != 0 {
					write!(output, " {}", operand.len())
						.expect("writing to a String is infallible");
				}
				output.push(' ');
				output.push_str(&hex::encode(operand));
			}
			output.push('\n');
		}
		Ok(())
	}

	/// Disassemble a complete script or return the first invalid byte offset.
	///
	/// ```
	/// use neo3::builder::ScriptReader;
	/// let script = hex::decode("0c0548656c6c6f").unwrap();
	/// assert_eq!(ScriptReader::try_convert_to_op_code_string(&script).unwrap(),
	///            "PUSHDATA1 5 48656c6c6f\n");
	/// assert_eq!(ScriptReader::try_convert_to_op_code_string(&[0x10,0x00]).unwrap_err().offset,1);
	/// ```
	pub fn try_convert_to_op_code_string(script: &[u8]) -> Result<String, ScriptParseError> {
		let mut output = String::new();
		Self::disassemble(script, &mut output)?;
		Ok(output)
	}

	/// Render a disassembly for display. An invalid instruction ends the
	/// output with `<invalid instruction>`. Use [`Self::try_convert_to_op_code_string`]
	/// to receive the exact error and offset instead.
	pub fn convert_to_op_code_string(script: &Bytes) -> String {
		let mut output = String::new();
		if Self::disassemble(script, &mut output).is_err() {
			output.push_str("<invalid instruction>\n");
		}
		output
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_convert_to_op_code_string() {
		// Test script in hexadecimal format
		let script =
			hex::decode("0c0548656c6c6f0c05576f726c642150419bf667ce41e63f18841140").unwrap();

		// Expected output after conversion
		let expected_op_code_string = "PUSHDATA1 5 48656c6c6f\nPUSHDATA1 5 576f726c64\nNOP\nSWAP\nSYSCALL 9bf667ce\nSYSCALL e63f1884\nPUSH1\nRET\n";

		// Convert the script to OpCode string
		let op_code_string = ScriptReader::convert_to_op_code_string(&script);

		// Assert that the conversion matches the expected output
		assert_eq!(op_code_string.as_str(), expected_op_code_string);
	}
}
