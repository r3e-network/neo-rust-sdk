//! `getversion` result; the node's RPC client owns the wire type.

pub use neo3_rpc_client::models::{
	RpcProtocol as NeoProtocol, RpcServerSettings as NeoRpcSettings, RpcVersion as NeoVersion,
};
