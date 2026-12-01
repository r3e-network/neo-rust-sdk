use crate::{Bytes, OpCode, builder::InteropService, neo_crypto::utils::ToHexString};
use neo3_vm::Instruction;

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

	/// Converts a byte script to a human-readable string of OpCodes.
	///
	/// # Arguments
	///
	/// * `script` - The byte script to convert.
	///
	/// # Returns
	///
	/// A string representation of the OpCodes in the script.
	///
	/// # Example
	///
	/// ```rust
	/// use neo3::neo_builder::ScriptReader;
	///
	/// let script = hex::decode("0c0548656c6c6f").unwrap();
	/// let op_code_string = ScriptReader::convert_to_op_code_string(&script);
	/// println!("OpCodes: {}", op_code_string);
	/// // Output: OpCodes: PUSHDATA1 5 48656c6c6f
	/// ```
	pub fn convert_to_op_code_string(script: &Bytes) -> String {
		let mut result = String::new();
		let mut position = 0usize;

		// Parsing walks the script with the canonical `neo3_vm::Instruction`,
		// so opcode metadata and PUSHDATA prefix decoding are the node VM's;
		// this type only owns the disassembly presentation.
		while position < script.len() {
			let instruction = match Instruction::parse(script, position) {
				Ok(instruction) => instruction,
				Err(_) => {
					result.push_str("<invalid instruction>");
					result.push('\n');
					break;
				},
			};

			result.push_str(&format!("{:?}", instruction.opcode()).to_uppercase());
			if !instruction.operand().is_empty() {
				if matches!(
					instruction.opcode(),
					OpCode::PUSHDATA1 | OpCode::PUSHDATA2 | OpCode::PUSHDATA4
				) {
					// The decoded prefix length equals the payload length.
					result.push_str(&format!(
						" {} {}",
						instruction.operand().len(),
						instruction.operand().to_hex_string()
					));
				} else {
					result.push_str(&format!(" {}", instruction.operand().to_hex_string()));
				}
			}
			result.push('\n');
			position += instruction.size();
		}
		result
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
