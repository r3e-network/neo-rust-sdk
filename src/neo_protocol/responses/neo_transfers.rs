//! `getnep11transfers` / `getnep17transfers` results; the node's RPC client
//! owns the wire types.

pub use neo3_rpc_client::models::{
	RpcNep11Transfer as Nep11Transfer, RpcNep11Transfers as Nep11Transfers,
	RpcNep17Transfer as Nep17Transfer, RpcNep17Transfers as Nep17Transfers,
};
