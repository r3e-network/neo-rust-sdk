//! Invocation diagnostics; the node's RPC client owns the wire type.

pub use neo3_rpc_client::models::{
	RpcInvocationDiagnostics as Diagnostics, RpcInvokedContract as InvokedContract,
	RpcStorageChange as StorageChange,
};
