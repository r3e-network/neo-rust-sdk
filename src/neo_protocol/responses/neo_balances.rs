//! `getnep11balances` / `getnep17balances` results; the node's RPC client
//! owns the wire types.

pub use neo3_rpc_client::models::{
	RpcNep11Balance as Nep11Balance, RpcNep11Balances as Nep11Balances,
	RpcNep11TokenBalance as Nep11Token, RpcNep17Balance as Nep17Balance,
	RpcNep17Balances as Nep17Balances,
};
