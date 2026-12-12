//! Node version and optional application configuration.

pub use neo3_rpc_client::models::{
	RpcProtocol as NeoProtocol, RpcServerSettings as NeoRpcSettings, RpcVersion as NeoVersion,
};

/// A fresh node version with any advertised application settings.
#[derive(Clone, Debug)]
pub struct NodeInfo {
	/// Standard version and protocol configuration.
	pub version: NeoVersion,
	/// Node extensions. Missing settings remain unknown.
	pub application: Option<NodeApplicationSettings>,
}

/// Optional node settings advertised by NeoGo's `getversion` response.
/// An omitted flag is not proof that a feature is enabled or disabled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeApplicationSettings {
	/// Records contract calls and their arguments when available.
	#[serde(alias = "saveinvocations")]
	pub save_invocations: Option<bool>,
	/// Retains only the most recent state in the trie.
	#[serde(alias = "keeponlylateststate")]
	pub keep_only_latest_state: Option<bool>,
	/// May prune old blocks, transactions and execution results.
	#[serde(alias = "removeuntraceableblocks")]
	pub remove_untraceable_blocks: Option<bool>,
}
