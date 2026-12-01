//! `findstates` / `findstorage` result; the node's RPC client owns the wire type.
//! Each result is a raw `(key, value)` byte pair.

pub use neo3_rpc_client::models::RpcFoundStates as States;
