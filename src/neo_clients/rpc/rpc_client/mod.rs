use crate::{
	Address,
	neo_clients::{Http, JsonRpcProvider, ProviderError, RwClient},
	neo_protocol::NeoVersion,
};
use getset::Getters;
use primitive_types::H160;
use std::{fmt::Display, str::FromStr, sync::Arc, time::Duration};
use tokio::sync::OnceCell;
use url::Url;

mod api;
mod helpers;

pub(super) use helpers::encode_hex_parameter_as_base64;
pub(crate) use helpers::{check_peers, decode_node_version, decode_raw_transaction};

/// Node Clients
#[derive(Copy, Clone)]
pub enum NeoClient {
	/// RNEO
	NEO,
}

impl FromStr for NeoClient {
	type Err = ProviderError;

	fn from_str(s: &str) -> Result<Self, Self::Err> {
		let first_segment = s
			.split('/')
			.next()
			.ok_or(ProviderError::ParseError("Invalid client string format".to_string()))?;
		match first_segment.to_lowercase().as_str() {
			"neo" => Ok(NeoClient::NEO),
			_ => Err(ProviderError::UnsupportedNodeClient),
		}
	}
}

/// An abstract provider for interacting with the [Neo JSON RPC
/// API](https://github.com/neo/wiki/JSON-RPC). Must be instantiated
/// with a data transport which implements the `JsonRpcClient` trait
/// (e.g. HTTP, Websockets etc.)
///
/// # Example
///
/// ```no_run
/// use neo3::neo_clients::{HttpProvider, RpcClient, APITrait};
/// use neo3::neo_config::NeoConstants;
///
/// async fn foo() -> Result<(), Box<dyn std::error::Error>> {
///     let provider = HttpProvider::new(NeoConstants::SEED_1)?;
///     let client = RpcClient::new(provider);
///
///     let block = client.get_block_by_index(100u32, false).await?;
///     println!("Got block: {}", serde_json::to_string(&block)?);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Getters)]
pub struct RpcClient<P> {
	/// The underlying JSON-RPC provider used to send requests.
	provider: P,
	/// The default polling interval for event filters and pending transactions.
	interval: Option<Duration>,
	/// The default sender address used when building transactions.
	from: Option<Address>,
	/// This client's resolver, if set. The global default is read only on fallback.
	nns_resolver_override: Option<H160>,
	/// Cached node version used to avoid redundant `getversion` calls.
	node_version: Arc<OnceCell<NeoVersion>>,
	/// A configured network must match the node even after an endpoint change.
	expected_network_magic: Option<u32>,
}

impl<P> AsRef<P> for RpcClient<P> {
	fn as_ref(&self) -> &P {
		&self.provider
	}
}

impl<P: JsonRpcProvider> RpcClient<P> {
	/// Set the polling interval for transaction tracking. The default is one second.
	/// Durations shorter than one millisecond are treated as one millisecond.
	pub fn set_interval<T: Into<Duration>>(&mut self, interval: T) -> &mut Self {
		self.interval = Some(interval.into());
		self
	}

	/// Set the polling interval for transaction tracking. The default is one second.
	/// Durations shorter than one millisecond are treated as one millisecond.
	#[must_use]
	pub fn interval<T: Into<Duration>>(mut self, interval: T) -> Self {
		self.set_interval(interval);
		self
	}
}

#[cfg(all(feature = "ipc", any(unix, windows)))]
impl RpcClient<crate::neo_clients::Ipc> {
	#[cfg_attr(unix, doc = "Connects to the Unix socket at the provided path.")]
	#[cfg_attr(windows, doc = "Connects to the named pipe at the provided path.\n")]
	#[cfg_attr(
		windows,
		doc = r"Note: the path must be the fully qualified, like: `\\.\pipe\<name>`."
	)]
	pub async fn connect_ipc(path: impl AsRef<std::path::Path>) -> Result<Self, ProviderError> {
		let ipc = crate::neo_clients::Ipc::connect(path).await?;
		Ok(Self::new(ipc))
	}
}

impl RpcClient<Http> {
	/// The Url to which requests are made
	pub fn url(&self) -> &Url {
		self.provider.url()
	}

	/// Mutably access the RPC URL. Detach the node cache before the URL can
	/// change. Other clones continue to use the original node and its snapshot.
	pub fn url_mut(&mut self) -> &mut Url {
		self.node_version = Arc::default();
		self.provider.url_mut()
	}
}

impl<Read, Write> RpcClient<RwClient<Read, Write>>
where
	Read: JsonRpcProvider + 'static,
	<Read as JsonRpcProvider>::Error: Sync + Send + 'static + Display,
	Write: JsonRpcProvider + 'static,
	<Write as JsonRpcProvider>::Error: Sync + Send + 'static + Display,
{
	/// Creates a new [RpcClient] with a [RwClient]
	pub fn rw(r: Read, w: Write) -> Self {
		Self::new(RwClient::new(r, w))
	}
}

#[cfg(test)]
mod tests;
