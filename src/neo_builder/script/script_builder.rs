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
	Bytes, ContractParameter, ContractParameterValue, OpCode,
	builder::{BuilderError, CallFlags, InteropService},
	crypto::Secp256r1PublicKey,
};
use num_bigint::BigInt;
use primitive_types::{H160, H256};

/// Canonical script builder re-exported from the node's VM crate.
pub use neo3_vm::ScriptBuilder;

/// SDK-facing, domain-level extensions for the canonical [`ScriptBuilder`].
///
/// The canonical builder exposes low-level emission primitives
/// (`emit_opcode`, `emit_push`, ...). This trait layers the SDK's
/// contract-oriented vocabulary on top of it. Parameter pushes and contract
/// calls leave the existing script unchanged on error. This includes nested
/// arrays and maps. Other extensions include
/// `InteropService` syscalls, verification /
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
	/// Keys are sorted by X coordinate, then Y, before emission.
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
	/// A zero limit produces an empty array without invoking the contract.
	fn build_contract_call_and_unwrap_iterator(
		contract_hash: &H160,
		method: &str,
		params: &[ContractParameter],
		max_items: u32,
		call_flags: Option<CallFlags>,
	) -> Result<Bytes, BuilderError>;
}

fn emit_h160_le(sb: &mut ScriptBuilder, hash: &H160) {
	let mut wire = hash.0;
	wire.reverse();
	sb.emit_push(&wire);
}

fn emit_opcode_byte(sb: &mut ScriptBuilder, opcode: OpCode, byte: u8) {
	sb.emit_opcode(opcode);
	sb.emit_bytes(&[byte]);
}

pub(crate) fn emit_parameter(
	builder: &mut ScriptBuilder,
	param: &ContractParameter,
	limit: usize,
) -> Result<(), BuilderError> {
	emit_steps(builder, Step::Push(param), limit)
}

enum Step<'a> {
	Push(&'a ContractParameter),
	Array(&'a [ContractParameter], usize),
	Map(&'a [(ContractParameter, ContractParameter)], usize),
}

// Track nested arrays and maps explicitly. A witness may have only a few
// bytes left, so check large values before copying them into the script.
fn emit_steps(
	builder: &mut ScriptBuilder,
	first: Step<'_>,
	limit: usize,
) -> Result<(), BuilderError> {
	use ContractParameterValue as Value;
	let too_large =
		|| BuilderError::InvalidScript(format!("Parameter exceeds script limit of {limit} bytes"));
	let mut pending = Vec::new();
	let mut next = Some(first);
	while let Some(step) = next {
		// Even the shortest pending instruction will take at least one byte.
		let remaining = limit.saturating_sub(builder.len()).saturating_sub(pending.len());
		if remaining == 0 {
			return Err(too_large());
		}
		match step {
			Step::Array(_, 0) => {
				builder.emit_opcode(OpCode::NEWARRAY0);
			},
			Step::Map(_, 0) => {
				builder.emit_opcode(OpCode::NEWMAP);
			},
			Step::Array(items, len) => {
				if let Some((item, rest)) = items.split_last() {
					pending.push(Step::Array(rest, len));
					pending.push(Step::Push(item));
				} else {
					builder.push_integer(len.into()).op_code(&[OpCode::PACK]);
				}
			},
			Step::Map(entries, len) => {
				// PACKMAP pops the first key, then its value. Emit the last
				// pair first so iteration matches the original entry order.
				if entries.len() == len {
					crate::neo_types::validate_map_keys(entries)
						.map_err(BuilderError::IllegalArgument)?;
				}
				if let Some(((key, value), rest)) = entries.split_last() {
					pending.push(Step::Map(rest, len));
					pending.push(Step::Push(key));
					pending.push(Step::Push(value));
				} else {
					builder.push_integer(len.into()).op_code(&[OpCode::PACKMAP]);
				}
			},
			Step::Push(value) => match &value.value {
				Value::Boolean(value) => {
					builder.push_bool(*value);
				},
				Value::Integer(value) => {
					if !crate::neo_types::fits_vm_integer(value) {
						return Err(BuilderError::IllegalArgument(
							"Integer exceeds PUSHINT256 capacity".into(),
						));
					}
					builder.try_push_integer(value.clone())?;
				},
				Value::ByteArray(bytes) | Value::Signature(bytes) | Value::PublicKey(bytes) => {
					if bytes.len() > remaining {
						return Err(too_large());
					}
					builder.emit_push(bytes);
				},
				Value::Hash160(hash) => {
					builder.emit_push(&hash.to_bytes());
				},
				Value::Hash256(hash) => {
					builder.emit_push(&hash.to_bytes());
				},
				Value::String(value) => {
					if value.len() > remaining {
						return Err(too_large());
					}
					builder.emit_push(value.as_bytes());
				},
				Value::Array(items) => {
					if items.len() >= remaining {
						return Err(too_large());
					}
					pending.push(Step::Array(items, items.len()));
				},
				Value::Map(entries) => {
					if entries.len().saturating_mul(2) >= remaining {
						return Err(too_large());
					}
					pending.push(Step::Map(entries, entries.len()));
				},
				Value::Any | Value::Null(_) => {
					builder.emit_opcode(OpCode::PUSHNULL);
				},
				Value::Void | Value::InteropInterface => {
					return Err(BuilderError::IllegalArgument(
						"Parameter value is None".to_string(),
					));
				},
			},
		}
		if builder.len() > limit {
			return Err(too_large());
		}
		next = pending.pop();
	}
	Ok(())
}

// Keep a failed array, map or contract call from leaving operand pushes in
// the caller's script. The common case starts with an empty builder and can
// take ownership of the finished buffer.
fn append_composite(
	builder: &mut ScriptBuilder,
	emit: impl FnOnce(&mut ScriptBuilder) -> Result<(), BuilderError>,
) -> Result<&mut ScriptBuilder, BuilderError> {
	let mut staged = ScriptBuilder::new();
	emit(&mut staged)?;
	if builder.is_empty() {
		*builder = staged;
	} else {
		builder.emit_bytes(&staged.to_array());
	}
	Ok(builder)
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
		self.push_params(params)?;
		self.push_integer(BigInt::from(call_flags.unwrap_or(CallFlags::ALL).bits()));
		self.emit_push(method.as_bytes());
		emit_h160_le(self, hash160);
		Ok(self.sys_call(InteropService::SystemContractCall))
	}

	fn sys_call(&mut self, operation: InteropService) -> &mut Self {
		self.emit_syscall_hash(operation.hash_u32())
	}

	fn push_params(&mut self, params: &[ContractParameter]) -> Result<&mut Self, BuilderError> {
		append_composite(self, |builder| {
			emit_steps(builder, Step::Array(params, params.len()), usize::MAX)
		})
	}

	fn push_param(&mut self, param: &ContractParameter) -> Result<&mut Self, BuilderError> {
		if matches!(param.value, ContractParameterValue::Map(_) | ContractParameterValue::Array(_))
		{
			return append_composite(self, |builder| emit_parameter(builder, param, usize::MAX));
		}
		emit_parameter(self, param, usize::MAX)?;
		Ok(self)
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
		self.op_code_with_arg(opcode, argument)
	}

	fn push_data(&mut self, data: Vec<u8>) -> &mut Self {
		self.emit_push(&data)
	}

	fn push_bool(&mut self, b: bool) -> &mut Self {
		self.emit_push_bool(b)
	}

	fn push_array(&mut self, arr: &[ContractParameter]) -> Result<&mut Self, BuilderError> {
		self.push_params(arr)
	}

	fn push_map(
		&mut self,
		entries: &[(ContractParameter, ContractParameter)],
	) -> Result<&mut Self, BuilderError> {
		append_composite(self, |builder| {
			emit_steps(builder, Step::Map(entries, entries.len()), usize::MAX)
		})
	}

	fn pack(&mut self) -> &mut Self {
		self.op_code(&[OpCode::PACK])
	}

	fn to_bytes(&self) -> Bytes {
		self.to_array()
	}

	fn build_verification_script(pub_key: &Secp256r1PublicKey) -> Bytes {
		crate::builder::VerificationScript::from_public_key(pub_key).into_script()
	}

	fn build_multi_sig_script(
		pubkeys: &mut [Secp256r1PublicKey],
		threshold: u8,
	) -> Result<Bytes, BuilderError> {
		Ok(crate::builder::VerificationScript::try_from_multi_sig(pubkeys, threshold)?
			.into_script())
	}

	fn build_contract_script(
		sender: &H160,
		nef_checksum: u32,
		name: &str,
	) -> Result<Bytes, BuilderError> {
		let mut sb = ScriptBuilder::new();
		sb.op_code(&[OpCode::ABORT]);
		emit_h160_le(&mut sb, sender);
		sb.push_integer(BigInt::from(nef_checksum)).emit_push(name.as_bytes());
		Ok(sb.to_bytes())
	}

	fn build_contract_call_and_unwrap_iterator(
		contract_hash: &H160,
		method: &str,
		params: &[ContractParameter],
		max_items: u32,
		call_flags: Option<CallFlags>,
	) -> Result<Bytes, BuilderError> {
		if max_items == 0 {
			return Ok(vec![OpCode::NEWARRAY0 as u8]);
		}
		let mut sb = ScriptBuilder::new();
		sb.push_integer(BigInt::from(max_items));

		sb.contract_call(contract_hash, method, params, call_flags)?;

		sb.op_code(&[OpCode::NEWARRAY0]);

		let cycle_start = sb.len();
		sb.op_code(&[OpCode::OVER]);
		sb.sys_call(InteropService::SystemIteratorNext);

		let jmp_if_not = sb.len();
		emit_opcode_byte(&mut sb, OpCode::JMPIFNOT, 0);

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
		emit_opcode_byte(&mut sb, OpCode::JMPIF, 0);

		let jmp_offset = sb.len();
		// Calculate backward jump as a signed offset
		let jmp_bytes = (cycle_start as i32 - jmp_offset as i32) as i8;
		emit_opcode_byte(&mut sb, OpCode::JMP, jmp_bytes as u8);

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
#[path = "script_builder_tests.rs"]
mod tests;
