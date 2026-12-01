//! Script builder facade.
//!
//! The canonical [`ScriptBuilder`] now comes straight from the node's
//! `neo3_vm` crate; this module no longer defines its own builder. What
//! remains here is the SDK-facing, domain-level API — contract calls,
//! `ContractParameter` pushing, verification/multi-sig/deployment script
//! helpers — expressed as the [`ScriptBuilderExt`] extension trait so the
//! canonical builder stays the single source of truth for opcode emission.
//!
//! # Examples
//!
//! ```rust
//! use neo3::neo_builder::{ScriptBuilder, ScriptBuilderExt};
//! use neo3::neo_types::OpCode;
//! use num_bigint::BigInt;
//!
//! let mut builder = ScriptBuilder::new();
//! builder.push_integer(BigInt::from(42))
//!        .push_data("Hello, Neo!".as_bytes().to_vec())
//!        .op_code(&[OpCode::ADD]);
//!
//! let script = builder.to_bytes();
//! ```

use crate::{
	Bytes, ContractParameter, ContractParameterValue, OpCode, ScriptHashExtension,
	builder::{BuilderError, CallFlags, InteropService},
	crypto::{Secp256r1PublicKey, Secp256r1PublicKeyExt},
};
use num_bigint::BigInt;
use primitive_types::{H160, H256};

/// Canonical script builder re-exported from the node's VM crate.
pub use neo3_vm::ScriptBuilder;

/// SDK-facing, domain-level extensions for the canonical [`ScriptBuilder`].
///
/// The canonical builder exposes low-level emission primitives
/// (`emit_opcode`, `emit_push`, ...). This trait layers the SDK's
/// contract-oriented vocabulary on top of it without redefining the type:
/// `ContractParameter` pushing, `InteropService` syscalls, verification /
/// multi-sig / deployment script helpers, and iterator unwrapping.
pub trait ScriptBuilderExt {
	/// Appends one or more opcodes to the script.
	fn op_code(&mut self, op_codes: &[OpCode]) -> &mut Self;

	/// Appends an opcode with an argument to the script.
	fn op_code_with_arg(&mut self, opcode: OpCode, argument: Bytes) -> &mut Self;

	/// Appends a contract call operation to the script.
	///
	/// Pushes the parameters, the call flags, the method name, and the
	/// contract hash (as the node's little-endian `UInt160` bytes), then emits
	/// `System.Contract.Call`.
	fn contract_call(
		&mut self,
		hash160: &H160,
		method: &str,
		params: &[ContractParameter],
		call_flags: Option<CallFlags>,
	) -> Result<&mut Self, BuilderError>;

	/// Appends a system call operation to the script.
	///
	/// The syscall hash is computed with the node's `neo3_vm::interop_hash`,
	/// so the SDK and the VM agree on a single source of truth.
	fn sys_call(&mut self, operation: InteropService) -> &mut Self;

	/// Pushes an array of contract parameters to the script and packs it.
	fn push_params(&mut self, params: &[ContractParameter]) -> Result<&mut Self, BuilderError>;

	/// Pushes a single contract parameter to the script.
	fn push_param(&mut self, param: &ContractParameter) -> Result<&mut Self, BuilderError>;

	/// Adds a push operation with the given integer to the script.
	///
	/// The integer is encoded in its two's complement representation and
	/// little-endian byte order. It can be up to 32 bytes in length; larger
	/// values panic — use [`ScriptBuilderExt::try_push_integer`] for
	/// fallible handling.
	fn push_integer(&mut self, i: BigInt) -> &mut Self;

	/// Adds a push operation with the given integer, returning an error
	/// instead of panicking on values that exceed the Neo VM 32-byte limit.
	fn try_push_integer(&mut self, i: BigInt) -> Result<&mut Self, BuilderError>;

	/// Appends an opcode followed by raw operand bytes.
	fn push_opcode_bytes(&mut self, opcode: OpCode, argument: Vec<u8>) -> &mut Self;

	/// Pushes data to the script (PUSHDATA1/2/4 depending on length).
	fn push_data(&mut self, data: Vec<u8>) -> &mut Self;

	/// Pushes a boolean value to the script.
	fn push_bool(&mut self, b: bool) -> &mut Self;

	/// Pushes an array of contract parameters to the script.
	fn push_array(&mut self, arr: &[ContractParameter]) -> Result<&mut Self, BuilderError>;

	/// Pushes a map of contract parameters to the script and packs it.
	fn push_map(
		&mut self,
		entries: &[(ContractParameter, ContractParameter)],
	) -> Result<&mut Self, BuilderError>;

	/// Appends the `Pack` opcode to the script.
	fn pack(&mut self) -> &mut Self;

	/// Returns the script as bytes.
	fn to_bytes(&self) -> Bytes;

	/// Builds a verification script for the given public key.
	fn build_verification_script(pub_key: &Secp256r1PublicKey) -> Bytes;

	/// Builds a multi-signature script for the given public keys and threshold.
	///
	/// Keys are sorted by their compressed encoded bytes (canonical Neo N3
	/// ordering) before emission.
	fn build_multi_sig_script(
		pubkeys: &mut [Secp256r1PublicKey],
		threshold: u8,
	) -> Result<Bytes, BuilderError>;

	/// Builds a contract deployment script for the given sender, NEF
	/// checksum, and contract name.
	fn build_contract_script(
		sender: &H160,
		nef_checksum: u32,
		name: &str,
	) -> Result<Bytes, BuilderError>;

	/// Builds a script that calls a contract method and unwraps the iterator
	/// result into an array of up to `max_items` elements.
	fn build_contract_call_and_unwrap_iterator(
		contract_hash: &H160,
		method: &str,
		params: &[ContractParameter],
		max_items: u32,
		call_flags: Option<CallFlags>,
	) -> Result<Bytes, BuilderError>;
}

impl ScriptBuilderExt for ScriptBuilder {
	fn op_code(&mut self, op_codes: &[OpCode]) -> &mut Self {
		for opcode in op_codes {
			self.emit_opcode(*opcode);
		}
		self
	}

	fn op_code_with_arg(&mut self, opcode: OpCode, argument: Bytes) -> &mut Self {
		self.emit_opcode(opcode);
		self.emit_bytes(&argument);
		self
	}

	fn contract_call(
		&mut self,
		hash160: &H160,
		method: &str,
		params: &[ContractParameter],
		call_flags: Option<CallFlags>,
	) -> Result<&mut Self, BuilderError> {
		if params.is_empty() {
			self.op_code(&[OpCode::NEWARRAY0]);
		} else {
			self.push_params(params)?;
		}

		Ok(self
			.push_integer(BigInt::from(match call_flags {
				Some(flags) => flags.bits(),
				None => CallFlags::ALL.bits(),
			}))
			.push_data(method.as_bytes().to_vec())
			.push_data(hash160.to_le_vec())
			.sys_call(InteropService::SystemContractCall))
	}

	fn sys_call(&mut self, operation: InteropService) -> &mut Self {
		self.emit_syscall_hash(neo3_vm::interop_hash(&operation.to_string()))
	}

	fn push_params(&mut self, params: &[ContractParameter]) -> Result<&mut Self, BuilderError> {
		for param in params {
			self.push_param(param).map_err(|e| {
				BuilderError::IllegalArgument(format!("Failed to push parameter: {}", e))
			})?;
		}

		Ok(self.push_integer(BigInt::from(params.len())).op_code(&[OpCode::PACK]))
	}

	fn push_param(&mut self, param: &ContractParameter) -> Result<&mut Self, BuilderError> {
		match &param.value {
			ContractParameterValue::Boolean(value) => Ok(self.push_bool(*value)),
			ContractParameterValue::Integer(value) => Ok(self.push_integer(value.clone())),
			// The canonical values carry raw bytes; the legacy builder pushed
			// the hex text itself for hashes, signatures and public keys.
			ContractParameterValue::ByteArray(bytes) => Ok(self.push_data(bytes.clone())),
			ContractParameterValue::Signature(bytes) | ContractParameterValue::PublicKey(bytes) => {
				Ok(self.push_data(bytes.clone()))
			},
			ContractParameterValue::Hash160(hash) => Ok(self.push_data(hash.to_bytes().to_vec())),
			ContractParameterValue::Hash256(hash) => Ok(self.push_data(hash.to_bytes().to_vec())),
			ContractParameterValue::String(value) => Ok(self.push_data(value.as_bytes().to_vec())),
			ContractParameterValue::Array(items) => self
				.push_array(items)
				.map_err(|e| BuilderError::IllegalArgument(format!("Failed to push array: {}", e))),
			ContractParameterValue::Map(entries) => self
				.push_map(entries)
				.map_err(|e| BuilderError::IllegalArgument(format!("Failed to push map: {}", e))),
			ContractParameterValue::Any => {
				self.op_code(&[OpCode::PUSHNULL]);
				Ok(self)
			},
			ContractParameterValue::Void | ContractParameterValue::InteropInterface => {
				Err(BuilderError::IllegalArgument("Parameter value is None".to_string()))
			},
		}
	}

	fn push_integer(&mut self, i: BigInt) -> &mut Self {
		self.try_push_integer(i).unwrap_or_else(|err| {
			panic!(
				"integer exceeds Neo VM 32-byte limit; use ScriptBuilder::try_push_integer for fallible handling: {}",
				err
			)
		})
	}

	fn try_push_integer(&mut self, i: BigInt) -> Result<&mut Self, BuilderError> {
		self.emit_push_bigint(i)
			.map_err(|e| BuilderError::IllegalArgument(e.to_string()))
	}

	fn push_opcode_bytes(&mut self, opcode: OpCode, argument: Vec<u8>) -> &mut ScriptBuilder {
		self.emit_opcode(opcode);
		self.emit_bytes(&argument);
		self
	}

	fn push_data(&mut self, data: Vec<u8>) -> &mut Self {
		self.emit_push(&data)
	}

	fn push_bool(&mut self, b: bool) -> &mut Self {
		self.emit_push_bool(b)
	}

	fn push_array(&mut self, arr: &[ContractParameter]) -> Result<&mut Self, BuilderError> {
		if arr.is_empty() {
			self.op_code(&[OpCode::NEWARRAY0]);
		} else {
			self.push_params(arr)?;
		};
		Ok(self)
	}

	fn push_map(
		&mut self,
		entries: &[(ContractParameter, ContractParameter)],
	) -> Result<&mut Self, BuilderError> {
		for (key, value) in entries {
			self.push_param(value)?;
			self.push_param(key)?;
		}

		Ok(self.push_integer(BigInt::from(entries.len())).op_code(&[OpCode::PACKMAP]))
	}

	fn pack(&mut self) -> &mut Self {
		self.op_code(&[OpCode::PACK])
	}

	fn to_bytes(&self) -> Bytes {
		self.to_array()
	}

	fn build_verification_script(pub_key: &Secp256r1PublicKey) -> Bytes {
		let mut sb = ScriptBuilder::new();
		sb.push_data(pub_key.get_encoded(true))
			.sys_call(InteropService::SystemCryptoCheckSig);
		sb.to_bytes()
	}

	fn build_multi_sig_script(
		pubkeys: &mut [Secp256r1PublicKey],
		threshold: u8,
	) -> Result<Bytes, BuilderError> {
		let mut sb = ScriptBuilder::new();
		sb.push_integer(BigInt::from(threshold));
		// Canonical Neo N3 sort: by compressed encoded bytes (via Ord impl)
		pubkeys.sort();
		for pk in pubkeys.iter() {
			sb.push_data(pk.get_encoded(true));
		}
		sb.push_integer(BigInt::from(pubkeys.len()));
		sb.sys_call(InteropService::SystemCryptoCheckMultiSig);
		Ok(sb.to_bytes())
	}

	fn build_contract_script(
		sender: &H160,
		nef_checksum: u32,
		name: &str,
	) -> Result<Bytes, BuilderError> {
		let mut sb = ScriptBuilder::new();
		sb.op_code(&[OpCode::ABORT])
			.push_data(sender.to_le_vec())
			.push_integer(BigInt::from(nef_checksum))
			.push_data(name.as_bytes().to_vec());
		Ok(sb.to_bytes())
	}

	fn build_contract_call_and_unwrap_iterator(
		contract_hash: &H160,
		method: &str,
		params: &[ContractParameter],
		max_items: u32,
		call_flags: Option<CallFlags>,
	) -> Result<Bytes, BuilderError> {
		let mut sb = ScriptBuilder::new();
		sb.push_integer(BigInt::from(max_items));

		sb.contract_call(contract_hash, method, params, call_flags)?;

		sb.op_code(&[OpCode::NEWARRAY]);

		let cycle_start = sb.len();
		sb.op_code(&[OpCode::OVER]);
		sb.sys_call(InteropService::SystemIteratorNext);

		let jmp_if_not = sb.len();
		sb.op_code_with_arg(OpCode::JMPIF, vec![0]);

		sb.op_code(&[OpCode::DUP, OpCode::PUSH2, OpCode::PICK])
			.sys_call(InteropService::SystemIteratorValue)
			.op_code(&[
				OpCode::APPEND,
				OpCode::DUP,
				OpCode::SIZE,
				OpCode::PUSH3,
				OpCode::PICK,
				OpCode::GE,
			]);

		let jmp_if_max = sb.len();
		sb.op_code_with_arg(OpCode::JMPIF, vec![0]);

		let jmp_offset = sb.len();
		// Calculate backward jump as a signed offset
		let jmp_bytes = (cycle_start as i32 - jmp_offset as i32) as i8;
		sb.op_code_with_arg(OpCode::JMP, vec![jmp_bytes as u8]);

		let load_result = sb.len();
		sb.op_code(&[OpCode::NIP, OpCode::NIP]);

		let mut script = sb.to_bytes();
		let jmp_not_bytes = (load_result - jmp_if_not) as i8;
		script[jmp_if_not + 1] = jmp_not_bytes as u8;

		let jmp_max_bytes = (load_result - jmp_if_max) as i8;
		script[jmp_if_max + 1] = jmp_max_bytes as u8;

		Ok(script)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_crypto::utils::ToHexString;
	use crate::neo_types::ContractParameter;
	use num_bigint::BigInt;

	#[test]
	fn test_push_empty_array() {
		let mut builder = ScriptBuilder::new();
		builder.push_array(&[]).unwrap();
		assert_builder(&builder, &[OpCode::NEWARRAY0 as u8]);
	}

	#[test]
	fn test_push_byte_array() {
		let mut builder = ScriptBuilder::new();
		let data = vec![0x01, 0x02, 0x03];
		builder.push_data(data.clone());

		let mut expected = vec![OpCode::PUSHDATA1 as u8, data.len() as u8];
		expected.extend(data);
		assert_builder(&builder, &expected);
	}

	#[test]
	fn test_push_string() {
		let mut builder = ScriptBuilder::new();
		let string_data = "Hello, Neo!";
		builder.push_data(string_data.as_bytes().to_vec());

		let mut expected = vec![OpCode::PUSHDATA1 as u8, string_data.len() as u8];
		expected.extend(string_data.as_bytes());
		assert_builder(&builder, &expected);
	}

	#[test]
	fn test_push_integer() {
		let mut builder = ScriptBuilder::new();

		// Test small integers (-1 to 16)
		builder.push_integer(BigInt::from(0));
		assert_builder(&builder, &[OpCode::PUSH0 as u8]);

		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(16));
		assert_builder(&builder, &[OpCode::PUSH16 as u8]);

		// Test larger positive integers near sign boundaries
		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(127));
		assert_builder(&builder, &[OpCode::PUSHINT8 as u8, 0x7f]);

		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(128));
		assert_builder(&builder, &[OpCode::PUSHINT16 as u8, 0x80, 0x00]);

		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(255));
		assert_builder(&builder, &[OpCode::PUSHINT16 as u8, 0xff, 0x00]);

		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(256));
		assert_builder(&builder, &[OpCode::PUSHINT16 as u8, 0x00, 0x01]);

		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(32767));
		assert_builder(&builder, &[OpCode::PUSHINT16 as u8, 0xff, 0x7f]);

		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(32768));
		assert_builder(&builder, &[OpCode::PUSHINT32 as u8, 0x00, 0x80, 0x00, 0x00]);

		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(65535));
		assert_builder(&builder, &[OpCode::PUSHINT32 as u8, 0xff, 0xff, 0x00, 0x00]);

		// Test negative integers - PUSHINT64 (minimal width) with 0xFF padding
		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(-1000000000000000i64));
		let neg_bytes = BigInt::from(-1000000000000000i64).to_signed_bytes_le();
		let mut expected_neg = vec![OpCode::PUSHINT64 as u8];
		expected_neg.extend_from_slice(&neg_bytes);
		expected_neg.resize(9, 0xFF);
		assert_builder(&builder, &expected_neg);

		let mut builder = ScriptBuilder::new();
		builder.push_integer(BigInt::from(1000000000000000i64));
		let pos_bytes = BigInt::from(1000000000000000i64).to_signed_bytes_le();
		let mut expected_pos = vec![OpCode::PUSHINT64 as u8];
		expected_pos.extend_from_slice(&pos_bytes);
		expected_pos.resize(9, 0x00);
		assert_builder(&builder, &expected_pos);
	}

	#[test]
	fn test_try_push_integer_rejects_values_larger_than_32_bytes() {
		let mut builder = ScriptBuilder::new();
		let too_large = BigInt::from(1u8) << 256;

		let result = builder.try_push_integer(too_large);
		assert!(result.is_err());
	}

	#[test]
	#[should_panic(expected = "integer exceeds Neo VM 32-byte limit")]
	fn test_push_integer_panics_on_values_larger_than_32_bytes() {
		let mut builder = ScriptBuilder::new();
		let too_large = BigInt::from(1u8) << 256;

		builder.push_integer(too_large);
	}

	#[test]
	fn test_try_push_integer_matches_legacy_encoding_for_supported_values() {
		let value = BigInt::from(255);

		let mut legacy = ScriptBuilder::new();
		legacy.push_integer(value.clone());

		let mut fallible = ScriptBuilder::new();
		fallible
			.try_push_integer(value)
			.expect("supported integer should encode successfully");

		assert_eq!(legacy.to_bytes().to_vec(), fallible.to_bytes().to_vec());
	}

	#[test]
	fn test_verification_script() {
		let public_key = Secp256r1PublicKeyExt::from_bytes(
			&hex::decode("035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50")
				.unwrap(),
		)
		.unwrap();

		let script = ScriptBuilder::build_verification_script(&public_key);

		// The script should be: PushData1 (0x0c) + length (33/0x21) + public key (33 bytes) + Syscall (0x41) + SystemCryptoCheckSig hash
		let mut expected = vec![0x0c, 0x21]; // PushData1 + length 33
		expected.extend_from_slice(
			&hex::decode("035fdb1d1f06759547020891ae97c729327853aeb1256b6fe0473bc2e9fa42ff50")
				.unwrap(),
		);
		expected.push(0x41); // Syscall opcode
		expected
			.extend_from_slice(&hex::decode(&InteropService::SystemCryptoCheckSig.hash()).unwrap());

		assert_eq!(script.to_vec(), expected);
	}

	#[test]
	fn test_contract_call_pushes_the_hash_in_node_wire_order() {
		// `System.Contract.Call` pops the contract hash as `UInt160` bytes, the
		// node's little-endian form, however the hash reached the SDK (display
		// text, address, derived script or stack item).
		let hash = H160::from_hex("0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5").unwrap();
		let mut builder = ScriptBuilder::new();
		builder.contract_call(&hash, "symbol", &[], None).unwrap();
		let script = builder.to_bytes();

		let mut expected = vec![OpCode::NEWARRAY0 as u8];
		// `CallFlags::ALL` is 15, which the canonical builder emits as `PUSH15`.
		expected.push(OpCode::PUSH15 as u8);
		expected.extend_from_slice(&[OpCode::PUSHDATA1 as u8, 6]);
		expected.extend_from_slice(b"symbol");
		expected.extend_from_slice(&[OpCode::PUSHDATA1 as u8, 20]);
		expected.extend_from_slice(&hash.to_le_vec());
		expected.push(OpCode::SYSCALL as u8);
		expected
			.extend_from_slice(&hex::decode(&InteropService::SystemContractCall.hash()).unwrap());
		assert_eq!(script.to_vec(), expected);

		// The pushed bytes parse back into the same `UInt160`.
		let pushed = &script[script.len() - 25..script.len() - 5];
		assert_eq!(
			neo3_primitives::UInt160::from_bytes(pushed).unwrap().to_string(),
			hash.to_hex_big_endian()
		);
	}

	#[test]
	fn test_map() {
		let entries = vec![(
			ContractParameter::string("first".to_string()),
			ContractParameter::byte_array(hex::decode("7365636f6e64").unwrap()),
		)];

		let mut builder = ScriptBuilder::new();
		builder.push_map(&entries).unwrap();

		let expected = builder.to_bytes().to_hex_string();

		let mut builder2 = ScriptBuilder::new();
		builder2
			.push_data(hex::decode("7365636f6e64").unwrap())
			.push_data("first".as_bytes().to_vec())
			.push_integer(BigInt::from(1))
			.op_code(&[OpCode::PACKMAP]);

		let expected2 = builder2.to_bytes().to_hex_string();

		let builder3 = ScriptBuilder::new().push_map(&entries).unwrap().to_bytes().to_hex_string();

		assert_eq!(expected, expected2);
		assert_eq!(expected, builder3);
	}

	#[test]
	fn test_map_nested() {
		let inner = vec![(
			ContractParameter::string("inner_key".to_string()),
			ContractParameter::integer(42.into()),
		)];
		let outer = vec![(
			ContractParameter::string("outer_key".to_string()),
			ContractParameter::map(inner),
		)];

		let expected = ScriptBuilder::new().push_map(&outer).unwrap().to_bytes().to_hex_string();

		// Manually build the expected script
		let mut manual_builder = ScriptBuilder::new();
		manual_builder
			.push_integer(BigInt::from(42))
			.push_data("inner_key".as_bytes().to_vec())
			.push_integer(BigInt::from(1))
			.op_code(&[OpCode::PACKMAP])
			.push_data("outer_key".as_bytes().to_vec())
			.push_integer(BigInt::from(1))
			.op_code(&[OpCode::PACKMAP]);

		let manual_expected = manual_builder.to_bytes().to_hex_string();

		assert_eq!(expected, manual_expected);
	}

	fn assert_builder(builder: &ScriptBuilder, expected: &[u8]) {
		assert_eq!(builder.to_bytes().to_vec(), expected);
	}
}
