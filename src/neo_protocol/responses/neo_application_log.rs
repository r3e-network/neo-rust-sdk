//! `getapplicationlog` result.
//!
//! The wire type is the node's `RpcApplicationLog`, reached through
//! `Deref`; the SDK keeps only its accessor methods.

use std::ops::{Deref, DerefMut};

use neo3_rpc_client::models::RpcApplicationLog;
use serde::{Deserialize, Serialize};

use crate::TypeError;

/// A `getapplicationlog` result.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ApplicationLog {
	/// The application log as the node's RPC client models it.
	pub log: RpcApplicationLog,
}

/// A single execution of an application log; the node's `Execution`.
pub use neo3_rpc_client::models::Execution;
/// A notification raised by an execution; the node's `RpcNotifyEventArgs`.
pub use neo3_rpc_client::models::RpcNotifyEventArgs as LogNotification;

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
	fn an_empty_log_has_no_execution() {
		assert!(matches!(
			ApplicationLog::default().get_first_execution(),
			Err(TypeError::IndexOutOfBounds(_))
		));
	}
}
