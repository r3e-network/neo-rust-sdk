//! `getapplicationlog` result.
//!
//! Exposes the node's `RpcApplicationLog` through `Deref`. The SDK checks
//! every execution and notification before publishing the result so that
//! missing entries cannot shift the indexes used by event cursors.

use std::ops::{Deref, DerefMut};

/// Trigger that started a VM execution.
pub use neo3_primitives::TriggerType;
use neo3_rpc_client::models::RpcApplicationLog;
use serde::{Deserialize, Serialize};

use crate::{
	TypeError,
	neo_types::{WireNotification, WireStackItem, uint256_from_h256},
};

/// A standard `getapplicationlog` result. For optional contract call
/// records use [super::ApplicationTrace] instead.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "WireLog<WireExecution>")]
pub struct ApplicationLog {
	/// The application log as the node's RPC client models it.
	pub log: RpcApplicationLog,
}

/// A single execution of an application log; the node's `Execution`.
pub use neo3_rpc_client::models::Execution;
/// A notification raised by an execution; the node's `RpcNotifyEventArgs`.
pub use neo3_rpc_client::models::RpcNotifyEventArgs as LogNotification;

// Decode arrays directly. The upstream JSON adapter skips individual rows
// that fail to decode, which can hide a fault or move a notification.
#[derive(Deserialize)]
pub(super) struct WireLog<T> {
	#[serde(default, deserialize_with = "super::optional_rpc_hash")]
	pub(super) txid: Option<primitive_types::H256>,
	#[serde(default, deserialize_with = "super::optional_rpc_hash")]
	pub(super) blockhash: Option<primitive_types::H256>,
	pub(super) executions: Vec<T>,
}

#[derive(Deserialize)]
pub(crate) struct WireExecution<T = serde::de::IgnoredAny> {
	trigger: String,
	vmstate: String,
	gasconsumed: serde_json::Value,
	exception: Option<String>,
	#[serde(default)]
	stack: Vec<WireStackItem>,
	// NeoGo can emit null for a nil notification slice on a live execution.
	notifications: Option<Vec<WireNotification>>,
	// Standard logs skip the optional extension without allocating call data.
	pub(super) invocations: Option<T>,
}

impl<T> WireExecution<T> {
	pub(crate) fn decode(self) -> Result<Execution, String> {
		use neo3_vm::VmState;
		let vm_state = match self.vmstate.trim() {
			state if state.eq_ignore_ascii_case("HALT") => VmState::Halt,
			state if state.eq_ignore_ascii_case("FAULT") => VmState::Fault,
			state => return Err(format!("Invalid VM state {state}")),
		};
		let gas_consumed = crate::neo_types::gas_consumed_text(self.gasconsumed)?;
		crate::neo_builder::parse_gas_consumed(&gas_consumed)
			.map_err(|_| "Invalid gasconsumed in execution")?;
		Ok(Execution {
			trigger: self.trigger.parse().map_err(|err| format!("Invalid trigger: {err}"))?,
			vm_state,
			gas_consumed,
			exception_message: self.exception,
			stack: self.stack.into_iter().map(|item| item.0).collect(),
			notifications: self
				.notifications
				.unwrap_or_default()
				.into_iter()
				.map(Into::into)
				.collect(),
		})
	}
}

impl TryFrom<WireLog<WireExecution>> for ApplicationLog {
	type Error = String;

	fn try_from(log: WireLog<WireExecution>) -> Result<Self, String> {
		let mut executions = Vec::with_capacity(log.executions.len());
		for (index, item) in log.executions.into_iter().enumerate() {
			executions.push(item.decode().map_err(|err| format!("{err} at execution {index}"))?);
		}
		Ok(Self::new(RpcApplicationLog {
			tx_id: log.txid.as_ref().map(uint256_from_h256),
			block_hash: log.blockhash.as_ref().map(uint256_from_h256),
			executions,
		}))
	}
}

impl Serialize for ApplicationLog {
	fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		// The upstream serializer requires a final state and panics otherwise.
		if self.executions.iter().any(|exec| exec.vm_state.final_name().is_none()) {
			return Err(serde::ser::Error::custom("Application logs require a final VM state"));
		}
		self.log.serialize(serializer)
	}
}

impl Deref for ApplicationLog {
	type Target = RpcApplicationLog;

	fn deref(&self) -> &Self::Target {
		&self.log
	}
}

impl DerefMut for ApplicationLog {
	fn deref_mut(&mut self) -> &mut Self::Target {
		&mut self.log
	}
}

impl From<RpcApplicationLog> for ApplicationLog {
	fn from(log: RpcApplicationLog) -> Self {
		Self { log }
	}
}

impl ApplicationLog {
	/// Wraps a decoded node application log.
	#[must_use]
	pub fn new(log: RpcApplicationLog) -> Self {
		Self::from(log)
	}

	/// The transaction ID in SDK byte order, or None for a block log.
	#[must_use]
	pub fn transaction_hash(&self) -> Option<primitive_types::H256> {
		self.tx_id.as_ref().map(crate::neo_types::h256_from_uint256)
	}

	/// The block hash in SDK byte order, or `None` for a transaction log.
	#[must_use]
	pub fn block_hash(&self) -> Option<primitive_types::H256> {
		self.log.block_hash.as_ref().map(crate::neo_types::h256_from_uint256)
	}

	// An empty list can mean the requested log is still being indexed.
	// Callers that require a final outcome must also check for executions.
	pub(crate) fn validate_transaction(&self, hash: primitive_types::H256) -> Result<(), String> {
		super::ExecutionContainer::Transaction(hash).check(
			self.transaction_hash(),
			self.block_hash(),
			self.executions.iter().map(|e| e.trigger),
		)
	}

	pub(crate) fn validate_block(&self, hash: primitive_types::H256) -> Result<(), String> {
		super::ExecutionContainer::Block(hash).check(
			self.transaction_hash(),
			self.block_hash(),
			self.executions.iter().map(|e| e.trigger),
		)
	}

	/// Whether the log contains at least one execution and all halted without exceptions.
	/// This checks VM execution, not a contract's return value.
	#[must_use]
	pub fn is_successful(&self) -> bool {
		!self.executions.is_empty() && self.first_failed_execution().is_none()
	}

	/// Check a transaction log for a single NEP-11 or NEP-17 transfer.
	///
	/// Requires one application execution, a clean halt and exactly one
	/// Boolean true. This does not verify the token, sender, recipient or
	/// amount. Check the notifications for those details.
	pub fn require_transfer_success(&self) -> Result<(), TypeError> {
		let hash = self.transaction_hash().ok_or_else(|| {
			TypeError::InvalidData("Transfer confirmation requires a transaction log".into())
		})?;
		self.validate_transaction(hash).map_err(TypeError::InvalidData)?;
		let [execution] = self.executions.as_slice() else {
			return Err(TypeError::UnexpectedReturnType(
				"Expected a single application execution for the transfer".into(),
			));
		};
		if self.first_failed_execution().is_some() {
			return Err(TypeError::Transaction(format!(
				"Transfer execution failed ({:?}): {}",
				execution.vm_state,
				execution.exception_message.as_deref().unwrap_or("no VM exception supplied")
			)));
		}
		crate::InvocationResult::require_transfer_stack(&execution.stack)
	}

	/// The first execution that did not halt cleanly. An empty log also returns `None`.
	#[must_use]
	pub fn first_failed_execution(&self) -> Option<&Execution> {
		self.executions.iter().find(|exec| {
			exec.vm_state != neo3_vm::VmState::Halt || exec.exception_message.is_some()
		})
	}

	/// Returns the first execution of the transaction.
	pub fn get_first_execution(&self) -> Result<&Execution, TypeError> {
		if self.executions.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
				"This transaction does not have any executions.".to_string(),
			));
		}
		self.get_execution(0)
	}

	/// Returns the execution at `index`.
	pub fn get_execution(&self, index: usize) -> Result<&Execution, TypeError> {
		if index >= self.executions.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"This transaction has only {} executions.",
				self.executions.len()
			)));
		}
		Ok(&self.executions[index])
	}
}

impl Default for ApplicationLog {
	fn default() -> Self {
		Self::new(RpcApplicationLog { tx_id: None, block_hash: None, executions: vec![] })
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use neo3_primitives::{TriggerType, UInt256};
	use neo3_vm::VmState;

	#[test]
	fn application_log_is_the_node_wire_form() {
		let log = ApplicationLog::new(RpcApplicationLog {
			tx_id: Some(UInt256::zero()),
			block_hash: None,
			executions: vec![Execution {
				trigger: TriggerType::Application,
				vm_state: VmState::Halt,
				gas_consumed: "0.0984060".to_string(),
				exception_message: None,
				stack: vec![],
				notifications: vec![],
			}],
		});

		// The wrapper is transparent on the wire.
		let rendered = serde_json::to_value(&log).unwrap();
		assert_eq!(rendered["txid"], UInt256::zero().to_string());
		assert_eq!(rendered["executions"][0]["gasconsumed"], "0.0984060");

		let parsed: ApplicationLog = serde_json::from_value(rendered).unwrap();
		assert_eq!(parsed, log);
		assert!(parsed.get_first_execution().is_ok());
		assert!(matches!(parsed.get_execution(1), Err(TypeError::IndexOutOfBounds(_))));
	}

	#[test]
	fn transfer_results_require_one_clean_application_execution_in_a_transaction() {
		use serde_json::json;
		let good = json!({"trigger":"Application", "vmstate":"HALT", "gasconsumed":"1",
			"stack":[{"type":"Boolean","value":true}]});
		let hash = UInt256::zero().to_string();
		let mut log: ApplicationLog =
			serde_json::from_value(json!({"txid":hash, "executions":[good]})).unwrap();
		log.require_transfer_success().unwrap();
		log.executions[0].exception_message = Some("transfer declined".into());
		assert!(
			log.require_transfer_success()
				.unwrap_err()
				.to_string()
				.contains("transfer declined")
		);
		for invalid in [
			json!({"blockhash":hash, "executions":[good]}),
			json!({"txid":hash, "blockhash":hash, "executions":[good]}),
			json!({"txid":hash, "executions":[]}),
			json!({"txid":hash, "executions":[good,good]}),
		] {
			let log: ApplicationLog = serde_json::from_value(invalid).unwrap();
			assert!(log.require_transfer_success().is_err());
		}
		log.executions[0].exception_message = None;
		log.executions[0].trigger = TriggerType::OnPersist;
		assert!(log.require_transfer_success().is_err());
	}

	#[test]
	fn invalid_execution_rows_do_not_disappear_from_application_logs() {
		use serde_json::json;
		let good = json!({"trigger":"Application","vmstate":"HALT","gasconsumed":"0.10000000",
            "stack":[],"notifications":[]});
		for invalid in [
			json!(null),
			json!({}),
			json!({"trigger":"Application","vmstate":"UNKNOWN","gasconsumed":"1"}),
		] {
			let log = json!({"txid":UInt256::zero().to_string(),"executions":[good,invalid]});
			assert!(serde_json::from_value::<ApplicationLog>(log).is_err());
		}
		for (field, value) in [
			("stack", json!([null])),
			("notifications", json!([{}])),
			("notifications", json!(false)),
			("exception", json!([])),
		] {
			let mut row = good.clone();
			row[field] = value;
			assert!(
				serde_json::from_value::<ApplicationLog>(json!({"executions":[row]})).is_err(),
				"{field}"
			);
		}
	}

	#[test]
	fn neo_go_nil_notifications_are_empty_but_invalid_entries_fail() {
		for (notifications, valid) in [
			(serde_json::json!(null), true),
			(serde_json::json!([]), true),
			(serde_json::json!([null]), false),
			(serde_json::json!({}), false),
		] {
			let result = serde_json::from_value::<ApplicationLog>(serde_json::json!({
				"executions":[{"trigger":"PostPersist","vmstate":"HALT","gasconsumed":"0","stack":[],"notifications":notifications}]
			}));
			assert_eq!(result.is_ok(), valid);
			if let Ok(log) = result {
				assert!(log.executions[0].notifications.is_empty());
			}
		}
	}

	#[test]
	fn notification_contract_requires_a_full_script_hash() {
		use serde_json::json;
		let reply = |contract: serde_json::Value| {
			json!({
				"executions":[{"trigger":"Application","vmstate":"HALT","gasconsumed":"0",
				"notifications":[{"contract":contract,"eventname":"Transfer","state":{"type":"Array","value":[]}}]}]
			})
		};
		for invalid in [
			json!(format!("{}  ", "AB".repeat(19))),
			json!(vec![0u8; 20]),
			json!("0x01"),
			json!(format!("0X0x{}", "12".repeat(20))),
		] {
			assert!(
				serde_json::from_value::<ApplicationLog>(reply(invalid.clone())).is_err(),
				"{invalid}"
			);
		}
		for prefix in ["", "0x", "0X"] {
			let log: ApplicationLog =
				serde_json::from_value(reply(json!(format!("{prefix}{}", "AB".repeat(20)))))
					.unwrap();
			assert_eq!(log.executions[0].notifications[0].contract.to_array(), [0xab; 20]);
		}
	}

	#[test]
	fn application_log_rejects_unknown_nested_types_in_stack_and_notifications() {
		use serde_json::json;
		let invalid = json!({"type":"Array","value":[{"type":"FutureType","value":"1"}]});
		let notification = json!({"contract":primitive_types::H160::zero(),"eventname":"Transfer","state":invalid});
		for (field, items) in
			[("stack", json!([invalid])), ("notifications", json!([notification]))]
		{
			let mut row = json!({"trigger":"Application","vmstate":"HALT","gasconsumed":"1"});
			row[field] = items;
			assert!(
				serde_json::from_value::<ApplicationLog>(json!({"executions":[row]})).is_err(),
				"{field}"
			);
		}
	}

	#[test]
	fn exact_rpc_log_values_never_truncate_decimals() {
		use serde_json::json;
		for (gas, item) in
			[(json!("0"), json!(1.9)), (json!(1.25), json!(1)), (json!("-1"), json!(1))]
		{
			let log = json!({"executions":[{"trigger":"Application","vmstate":"HALT","gasconsumed":gas,
				"stack":[{"type":"Integer","value":item}]}]});
			assert!(serde_json::from_value::<ApplicationLog>(log.clone()).is_err(), "{log}");
		}
	}

	#[test]
	fn exact_numeric_gas_and_nonfinal_serialization_are_checked() {
		let mut log: ApplicationLog = serde_json::from_value(serde_json::json!({
			"txid":UInt256::zero().to_string(),"executions":[{"trigger":"Application","vmstate":"halt",
			"gasconsumed":9_007_199_254_740_993u64,"stack":[],"notifications":[]}]
		}))
		.unwrap();
		assert_eq!(log.executions[0].gas_consumed, "9007199254740993");
		log.executions[0].vm_state = VmState::None;
		assert!(serde_json::to_value(log).is_err());
	}

	#[test]
	fn an_empty_log_has_no_execution() {
		assert!(matches!(
			ApplicationLog::default().get_first_execution(),
			Err(TypeError::IndexOutOfBounds(_))
		));
	}
}
