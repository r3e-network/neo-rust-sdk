use super::{BlockId, contract_reply::Lookup};
use crate::neo_clients::token_response::{TokenResponse, token_id_digits};
use async_trait::async_trait;
use getset::Getters;
use primitive_types::{H160, H256};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use serde_with::{DisplayFromStr, PickFirst, serde_as};
use std::{
	collections::HashMap,
	fmt::{Debug, Display},
	future::Future,
	pin::Pin,
	str::FromStr,
	sync::Arc,
	time::Duration,
};
use tokio::sync::OnceCell;
use tracing::trace;
use tracing_futures::Instrument;
use url::Url;

// Replace the generic import with specific imports
use crate::{
	neo_builder::{
		BuilderError, ScriptBuilder, ScriptBuilderExt, TransactionBuilder, TransactionSigner,
	},
	neo_clients::{APITrait, Http, JsonRpcProvider, ProviderError, RwClient},
};

use crate::{
	Address, ContractManifest, ContractParameter, ContractState, InvocationResult,
	NativeContractState, NefFile, NefFileExt, StackItem, ValueExtension,
	builder::{Signer, Transaction, TransactionSendToken},
	config::neo_config_lock,
	neo_protocol::*,
	neo_types::ScriptHashExtension,
	prelude::{Base64Encode, TryBase64Encode},
};

pub(crate) fn check_peers(peers: &Peers) -> Result<(), ProviderError> {
	for peer in peers.connected.iter().chain(&peers.unconnected).chain(&peers.bad) {
		if peer.address.trim().is_empty() || u16::try_from(peer.port).is_err() {
			return Err(ProviderError::ParseError("Invalid getpeers address or port".into()));
		}
	}
	Ok(())
}

struct VerifiedTransaction {
	encoded: String,
	bytes: Vec<u8>,
	canonical: neo3_protocol::payloads::Transaction,
}

pub(crate) fn decode_raw_transaction(
	encoded: &str,
	hash: H256,
) -> Result<(Vec<u8>, neo3_protocol::payloads::Transaction), ProviderError> {
	use crate::builder::{decode_exact_transaction, transaction_id_from_unsigned};
	use base64::{Engine as _, engine::general_purpose::STANDARD};

	// Bound the allocation before asking the Base64 decoder to reserve space.
	let max = crate::config::NeoConstants::MAX_TRANSACTION_SIZE as usize;
	if encoded.len() > max.div_ceil(3) * 4 {
		return Err(ProviderError::ParseError("Raw transaction exceeds the size limit".into()));
	}
	let bytes = STANDARD
		.decode(encoded)
		.map_err(|err| ProviderError::ParseError(format!("Invalid Base64 transaction: {err}")))?;
	let (canonical, unsigned_len) = decode_exact_transaction(&bytes)
		.map_err(|err| ProviderError::ParseError(err.to_string()))?;
	let actual = transaction_id_from_unsigned(&bytes[..unsigned_len]);
	if actual != hash {
		return Err(ProviderError::ParseError(format!(
			"Requested transaction hash {hash:#x}, received {actual:#x}"
		)));
	}
	Ok((bytes, canonical))
}

pub(super) fn encode_hex_parameter_as_base64(
	value: &str,
	field_name: &str,
) -> Result<String, ProviderError> {
	value
		.try_to_base64()
		.map_err(|err| ProviderError::ParseError(format!("Invalid {field_name}: {err}")))
}

fn provider_error_from_builder(err: BuilderError) -> ProviderError {
	match err {
		BuilderError::ProviderError(err) => err,
		other => ProviderError::IllegalState(other.to_string()),
	}
}

fn validate_invocation_params(params: &[ContractParameter]) -> Result<(), ProviderError> {
	for (index, param) in params.iter().enumerate() {
		crate::neo_types::validate_rpc_parameter(param, 0)
			.map_err(|err| ProviderError::ParseError(format!("params[{index}] {err}")))?;
	}
	Ok(())
}

fn try_transaction_signers(signers: &[Signer]) -> Result<Vec<TransactionSigner>, ProviderError> {
	Signer::validate_identities(signers)
		.map_err(|err| ProviderError::IllegalState(err.to_string()))?;
	signers
		.iter()
		.map(Signer::try_to_transaction_signer)
		.collect::<Result<Vec<_>, _>>()
		.map_err(provider_error_from_builder)
}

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

// JSON RPC bindings
impl<P: JsonRpcProvider> RpcClient<P> {
	/// Instantiate a new provider with a backend.
	pub fn new(provider: P) -> Self {
		Self {
			provider,
			interval: None,
			from: None,
			nns_resolver_override: None,
			node_version: Arc::default(),
			expected_network_magic: None,
		}
	}

	/// Fetch version and advertised log and state retention settings in a
	/// single `getversion` call. Applies the same network check as
	/// [APITrait::get_version] without replacing the cached snapshot.
	pub async fn get_node_info(&self) -> Result<NodeInfo, ProviderError> {
		let mut raw: serde_json::Value =
			self.request("getversion", Vec::<serde_json::Value>::new()).await?;
		let application = raw.as_object_mut().and_then(|obj| obj.remove("application"));
		let version = self.checked_version(raw)?;
		let application = match application {
			None | Some(serde_json::Value::Null) => None,
			Some(value @ serde_json::Value::Object(_)) => {
				Some(serde_json::from_value(value).map_err(|err| {
					ProviderError::ParseError(format!("Invalid getversion application: {err}"))
				})?)
			},
			_ => {
				return Err(ProviderError::ParseError(
					"Expected a getversion application object".into(),
				));
			},
		};
		Ok(NodeInfo { version, application })
	}

	fn checked_version(&self, raw: serde_json::Value) -> Result<NeoVersion, ProviderError> {
		let version = decode_node_version(raw)?;
		if let Some(expected) = self.expected_network_magic
			&& version.protocol.network != expected
		{
			return Err(ProviderError::ParseError(format!(
				"Expected network magic {expected}, node reported {}",
				version.protocol.network
			)));
		}
		Ok(version)
	}

	/// Return a cached snapshot of the connected node. Concurrent callers and
	/// clones share a single successful request. Failures are never cached.
	/// The snapshot supplies the signing network, block interval and maximum
	/// validity increment. [`APITrait::get_version`] reads fresh data without
	/// replacing the snapshot. Reconnect to adopt changed node policy.
	pub async fn get_node_version(&self) -> Result<NeoVersion, ProviderError> {
		self.node_version_ref().await.cloned()
	}

	pub(crate) async fn node_version_ref(&self) -> Result<&NeoVersion, ProviderError> {
		self.node_version.get_or_try_init(|| self.get_version()).await
	}

	pub(crate) fn reported_validity_increment(&self) -> Option<u32> {
		self.node_version.get().map(|v| v.protocol.max_valid_until_block_increment)
	}

	/// Require the node to report this magic for version queries, signing and transaction submission.
	/// This takes precedence over the global offline network setting.
	/// Call [`Self::get_node_version`] to verify the endpoint before reading
	/// chain data. Ordinary read requests do not implicitly query the version.
	#[must_use]
	pub fn with_expected_network_magic(mut self, magic: u32) -> Self {
		if self.node_version.get().is_none_or(|v| v.protocol.network != magic) {
			self.node_version = Arc::default();
		}
		self.expected_network_magic = Some(magic);
		self
	}

	/// A wallet constraint must agree with both the configured signing
	/// network and the endpoint, even when a global offline magic is set.
	pub(crate) async fn signing_network(
		&self,
		expected: Option<u32>,
	) -> Result<u32, ProviderError> {
		let magic = self.network().await?;
		if let Some(expected) = expected {
			if magic != expected {
				return Err(ProviderError::ParseError(format!(
					"Expected wallet network {expected}, signing network is {magic}"
				)));
			}
			let reported = self.node_version_ref().await?.protocol.network;
			if reported != expected {
				return Err(ProviderError::ParseError(format!(
					"Expected wallet network {expected}, node reported {reported}"
				)));
			}
		}
		Ok(magic)
	}

	/// Check an explicit network constraint before building or submitting a transaction.
	pub(crate) async fn verify_expected_network(&self) -> Result<(), ProviderError> {
		if self.expected_network_magic.is_some() {
			self.node_version_ref().await?;
		}
		Ok(())
	}

	/// Explicit tracking cadence or the historical one-second default.
	pub(crate) fn tracking_interval(&self) -> Duration {
		self.interval.unwrap_or(Duration::from_secs(1)).max(Duration::from_millis(1))
	}

	/// Use this network's NeoNS contract for name lookups and token transfers.
	/// Clones inherit the setting. Other clients and global defaults are unchanged.
	#[must_use]
	pub fn with_nns_resolver(mut self, resolver: H160) -> Self {
		self.nns_resolver_override = Some(resolver);
		self
	}

	#[must_use]
	/// Set the default sender on the provider
	pub fn with_sender(mut self, address: impl Into<Address>) -> Self {
		self.from = Some(address.into());
		self
	}

	/// Makes an RPC request via the internal connection, and return the result.
	///
	/// # Arguments
	///
	/// * `method` - The JSON-RPC method name to call
	/// * `params` - The parameters to send with the request
	///
	/// # Returns
	///
	/// The deserialized result of type `R` from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the response cannot be deserialized.
	pub async fn request<T, R>(&self, method: &str, params: T) -> Result<R, ProviderError>
	where
		T: Debug + Serialize + Send + Sync,
		R: DeserializeOwned + Send,
	{
		let span =
			tracing::trace_span!("rpc", method = method, params_type = core::any::type_name::<T>());
		// https://docs.rs/tracing/0.1.22/tracing/span/struct.Span.html#in-asynchronous-code
		let res = async move {
			let fetched = self.provider.fetch(method, params).await;
			let res: R = fetched.map_err(Into::into)?;
			trace!(rx_type = core::any::type_name::<R>());
			Ok::<_, ProviderError>(res)
		}
		.instrument(span)
		.await?;
		Ok(res)
	}

	async fn request_invocation<T: Debug + Serialize + Send + Sync>(
		&self,
		method: &str,
		params: T,
	) -> Result<InvocationResult, ProviderError> {
		let raw: serde_json::Value = self.request(method, params).await?;
		// If decoding fails the caller cannot see or close the allocated session.
		let session = raw
			.get("session")
			.and_then(serde_json::Value::as_str)
			.filter(|id| !id.trim().is_empty())
			.map(str::to_owned);
		match InvocationResult::from_rpc_value(method, raw) {
			Ok(result) => Ok(result),
			Err(err) => {
				if let Some(session) = session
					&& !matches!(self.terminate_session(&session).await, Ok(true))
				{
					tracing::warn!("Failed to close session after malformed invocation");
				}
				Err(ProviderError::ParseError(format!("{method}: {err}")))
			},
		}
	}

	/// Return the latest block index. Genesis has height zero.
	///
	/// This makes one `getblockcount` request. An empty chain has no latest
	/// block and returns [`ProviderError::ParseError`]. Use [`APITrait::get_block_count`]
	/// for the number of blocks, including genesis.
	pub async fn get_block_height(&self) -> Result<u32, ProviderError> {
		self.get_block_count().await?.checked_sub(1).ok_or_else(|| {
			ProviderError::ParseError(
				"Cannot determine block height from a zero block count".into(),
			)
		})
	}

	async fn fetch_block(&self, lookup: BlockId, full: bool) -> Result<NeoBlock, ProviderError> {
		let method = if full { "getblock" } else { "getblockheader" };
		let block: NeoBlock = self.request_block(method, lookup, 1).await?;
		Self::checked_block(lookup, full, block)
	}

	pub(super) fn checked_block(
		lookup: BlockId,
		full: bool,
		block: NeoBlock,
	) -> Result<NeoBlock, ProviderError> {
		lookup.check(block.index, block.hash)?;
		if full && block.transactions.is_none() {
			return Err(ProviderError::ParseError(format!(
				"Missing transaction list in block {}",
				block.index
			)));
		}
		if full && !block.verify_merkle_root() {
			return Err(ProviderError::ParseError(format!(
				"Duplicate transaction ID or invalid Merkle root in block {}",
				block.index
			)));
		}
		Ok(block)
	}

	/// Read a transaction log with any contract invocations recorded by the node.
	/// The call uses the standard `getapplicationlog` method and makes one request.
	/// Missing invocation data does not imply that no contracts were called.
	///
	/// ```no_run
	/// use neo3::{neo_clients::{HttpProvider,RpcClient}, prelude::*};
	/// # async fn inspect(client:&RpcClient<HttpProvider>,tx:H256)->Result<(),ProviderError> {
	/// let trace = client.get_application_trace(tx).await?;
	/// for (index,call) in trace.calls() {
	///     println!("{index} {:#x} {} ({} arguments)", call.hash, call.method, call.arguments_count);
	/// }
	/// # Ok(()) }
	/// ```
	pub async fn get_application_trace(
		&self,
		hash: H256,
	) -> Result<ApplicationTrace, ProviderError> {
		self.request_trace(ExecutionContainer::Transaction(hash)).await
	}

	/// Read a block's persistence executions with any recorded contract calls.
	/// This does not fetch the transactions inside the block.
	pub async fn get_block_application_trace(
		&self,
		hash: H256,
	) -> Result<ApplicationTrace, ProviderError> {
		self.request_trace(ExecutionContainer::Block(hash)).await
	}

	pub(super) async fn request_trace(
		&self,
		expected: ExecutionContainer,
	) -> Result<ApplicationTrace, ProviderError> {
		let trace: ApplicationTrace =
			self.request("getapplicationlog", [hex::encode(expected.hash())]).await?;
		if trace.container != expected {
			return Err(ProviderError::ParseError(format!(
				"Application trace does not match {expected:?}"
			)));
		}
		Ok(trace)
	}

	/// Fetch a block application log. A transaction log cannot satisfy a block lookup.
	pub async fn get_block_application_log(
		&self,
		hash: H256,
	) -> Result<ApplicationLog, ProviderError> {
		let log: ApplicationLog = self.request("getapplicationlog", [hex::encode(hash)]).await?;
		log.validate_block(hash).map_err(ProviderError::ParseError)?;
		Ok(log)
	}

	/// Close the session attached to a raw invocation, if any.
	///
	/// All iterators in a response share its session. After a successful close
	/// their IDs are removed and any buffered prefixes are marked incomplete.
	/// A failed close leaves the result intact so the caller can retry it.
	pub async fn close_invocation_session(
		&self,
		result: &mut InvocationResult,
	) -> Result<(), ProviderError> {
		let Some(id) = result.session.as_deref().filter(|id| !id.trim().is_empty()) else {
			return Ok(());
		};
		if !self.terminate_session(id).await? {
			return Err(ProviderError::IllegalState(
				"Node did not terminate the invocation session".into(),
			));
		}
		result.result.session = None;
		for (index, id) in result.iterator_ids.iter_mut().enumerate() {
			if id.take().is_some()
				&& let Some(expansion) = result.iterator_expansions.get_mut(&index)
			{
				expansion.truncated = true;
			}
		}
		Ok(())
	}

	/// Read an iterator batch without copying the session and iterator IDs.
	pub async fn traverse_iterator_ref(
		&self,
		session_id: &str,
		iterator_id: &str,
		count: u32,
	) -> Result<Vec<StackItem>, ProviderError> {
		if count == 0 {
			return Ok(Vec::new());
		}
		if session_id.trim().is_empty() || iterator_id.trim().is_empty() {
			return Err(ProviderError::IllegalState(
				"Iterator and session IDs must be nonempty".into(),
			));
		}
		let items: serde_json::Value =
			self.request("traverseiterator", (session_id, iterator_id, count)).await?;
		if let Some(batch) = items.as_array()
			&& batch.len() > count as usize
		{
			return Err(ProviderError::ParseError(format!(
				"Requested at most {count} iterator items, received {}",
				batch.len()
			)));
		}
		crate::neo_types::decode_iterator_values(items)
			.map_err(|err| ProviderError::ParseError(format!("traverseiterator: {err}")))
	}

	/// Retrieve the complete wire bytes of a transaction after checking its ID.
	///
	/// This checks encoding and identity. The transaction ID excludes witnesses,
	/// so this does not authenticate signatures or establish inclusion in a block.
	pub async fn get_transaction_bytes(&self, hash: H256) -> Result<Vec<u8>, ProviderError> {
		Ok(self.read_transaction(hash).await?.bytes)
	}

	/// Retrieve a transaction by ID and decode its wire representation.
	///
	/// The returned transaction has no RPC client or wallet attached. To retrieve
	/// confirmation metadata instead, use `APITrait::get_transaction`.
	pub async fn get_decoded_transaction(
		&self,
		hash: H256,
	) -> Result<Transaction<'static, P>, ProviderError>
	where
		P: 'static,
	{
		Ok(Transaction::from_canonical(self.read_transaction(hash).await?.canonical))
	}

	async fn read_transaction(&self, hash: H256) -> Result<VerifiedTransaction, ProviderError> {
		let encoded: String = self.request("getrawtransaction", (hex::encode(hash), 0)).await?;
		let (bytes, canonical) = decode_raw_transaction(&encoded, hash)?;
		Ok(VerifiedTransaction { encoded, bytes, canonical })
	}

	/// Submit a serialized, signed transaction using the node's Base64 wire format.
	/// Honors the configured network pin. Use [APITrait::send_transaction]
	/// to also check standard witnesses and the returned transaction ID.
	pub async fn send_raw_transaction_bytes(
		&self,
		bytes: &[u8],
	) -> Result<RawTransaction, ProviderError> {
		self.submit_encoded_transaction(bytes.to_base64()).await
	}

	async fn submit_encoded_transaction(
		&self,
		encoded: String,
	) -> Result<RawTransaction, ProviderError> {
		self.verify_expected_network().await?;
		self.request("sendrawtransaction", [encoded]).await
	}

	pub(crate) async fn send_prepared_transaction(
		&self,
		bytes: &[u8],
		expected: H256,
	) -> Result<RawTransaction, ProviderError> {
		let result = self.send_raw_transaction_bytes(bytes).await?;
		if result.hash != expected {
			return Err(ProviderError::BroadcastHashMismatch { expected, actual: result.hash });
		}
		Ok(result)
	}

	/// Calculate the network fee directly from serialized transaction bytes.
	pub async fn calculate_network_fee_bytes(
		&self,
		bytes: &[u8],
	) -> Result<NeoNetworkFee, ProviderError> {
		self.request_network_fee(bytes.to_base64()).await
	}

	async fn request_network_fee(&self, encoded: String) -> Result<NeoNetworkFee, ProviderError> {
		// Nodes return either integer base units or their decimal spelling.
		// Going through JToken would round large integers via f64.
		#[serde_as]
		#[derive(Debug, Deserialize, Serialize)]
		struct Quote {
			#[serde_as(as = "PickFirst<(_, DisplayFromStr)>")]
			networkfee: u64,
		}
		let quote: Quote = self.request("calculatenetworkfee", [encoded]).await?;
		let network_fee = i64::try_from(quote.networkfee)
			.map_err(|_| ProviderError::ParseError("networkfee exceeds i64::MAX".into()))?;
		Ok(NeoNetworkFee { network_fee })
	}

	/// Invoke a binary script with diagnostics enabled.
	pub async fn invoke_script_diagnostics_bytes(
		&self,
		script: &[u8],
		signers: &[Signer],
	) -> Result<InvocationResult, ProviderError> {
		let signers = try_transaction_signers(signers)?;
		self.request_invocation("invokescript", (script.to_base64(), signers, true))
			.await
	}

	/// Query NEP-11 properties by the token ID's original bytes.
	/// The client hex-encodes the ID once. No conversion to UTF-8 is required.
	/// For a domain name such as `neo.com` pass `b"neo.com"`.
	///
	/// ```no_run
	/// use neo3::{neo_clients::{HttpProvider, RpcClient}, prelude::*};
	/// # async fn read(client:&RpcClient<HttpProvider>, contract:H160)->Result<(),ProviderError> {
	/// let properties = client.get_nep11_properties_bytes(contract, b"neo.com").await?;
	/// if let Some(name) = properties.name() {
	///     println!("{name}");
	/// }
	/// # Ok(()) }
	/// ```
	pub async fn get_nep11_properties_bytes(
		&self,
		script_hash: H160,
		token_id: &[u8],
	) -> Result<Nep11Properties, ProviderError> {
		self.request_nep11_properties(script_hash, hex::encode(token_id)).await
	}

	async fn request_nep11_properties(
		&self,
		script_hash: H160,
		token_id_hex: String,
	) -> Result<Nep11Properties, ProviderError> {
		self.request("getnep11properties", (script_hash.to_hex(), token_id_hex)).await
	}

	async fn request_token_response<R: TokenResponse>(
		&self,
		account: H160,
		times: &[u64],
	) -> Result<R, ProviderError> {
		if let [from, to] = times
			&& from > to
		{
			return Err(ProviderError::IllegalState("Transfer start time exceeds end time".into()));
		}
		let address = account.to_address();
		let mut params = Vec::with_capacity(1 + times.len());
		params.push(serde_json::Value::String(address.clone()));
		params.extend(times.iter().copied().map(serde_json::Value::from));
		let raw: serde_json::Value = self.request(R::METHOD, params).await?;
		R::decode(&address, &raw).map_err(ProviderError::ParseError)
	}

	async fn request_wire_array<T, R, F>(
		&self,
		method: &str,
		params: T,
		mut parse: F,
	) -> Result<Vec<R>, ProviderError>
	where
		T: Debug + Serialize + Send + Sync,
		F: FnMut(&neo3_json::JObject) -> Result<R, String>,
	{
		let raw: serde_json::Value = self.request(method, params).await?;
		let token: neo3_json::JToken = serde_json::from_value(raw)?;
		let arr = token.as_array().ok_or_else(|| {
			ProviderError::ParseError(format!("expected JSON array in RPC response, got {token}"))
		})?;
		let mut items = Vec::with_capacity(arr.len());
		for entry in arr.iter() {
			let Some(inner) = entry.as_ref() else {
				return Err(ProviderError::ParseError(
					"expected JSON object element in RPC response array, got null".to_string(),
				));
			};
			let obj = inner.as_object().ok_or_else(|| {
				ProviderError::ParseError(format!(
					"expected JSON object element in RPC response array, got {inner}"
				))
			})?;
			items.push(parse(obj).map_err(ProviderError::ParseError)?);
		}
		Ok(items)
	}
}

// The legacy JObject adapter converts numbers through f64, truncates
// protocol values and silently skips malformed hardforks. Normalize the
// two node wire formats before decoding directly into the typed model.
pub(crate) fn decode_node_version(
	mut value: serde_json::Value,
) -> Result<NeoVersion, ProviderError> {
	use serde_json::{Map, Value};
	let invalid =
		|field: &str| ProviderError::ParseError(format!("Invalid getversion field {field}"));
	if let Some(Value::String(port)) = value.get("wsport") {
		let port = port.parse::<u16>().map_err(|_| invalid("wsport"))?;
		value["wsport"] = Value::from(port);
	}
	for field in ["tcpport", "wsport"] {
		if let Some(port) = value.get(field)
			&& !(field == "wsport" && port.is_null())
			&& !port.as_u64().is_some_and(|n| u16::try_from(n).is_ok())
		{
			return Err(invalid(field));
		}
	}
	let protocol = value
		.get_mut("protocol")
		.and_then(Value::as_object_mut)
		.ok_or_else(|| invalid("protocol"))?;
	for (field, min, max) in [
		("network", 0, u32::MAX),
		("msperblock", 1, u32::MAX),
		("maxvaliduntilblockincrement", 1, u32::MAX),
		("addressversion", 0, u32::from(u8::MAX)),
	] {
		if !protocol
			.get(field)
			.and_then(Value::as_u64)
			.is_some_and(|n| (min..=u64::from(max)).contains(&n))
		{
			return Err(invalid(field));
		}
	}
	for field in ["seedlist", "standbycommittee"] {
		protocol.entry(field).or_insert_with(|| Value::Array(Vec::new()));
	}
	let forks = protocol.entry("hardforks").or_insert_with(|| Value::Object(Map::new()));
	if let Value::Array(entries) = forks {
		let mut map = Map::new();
		for mut entry in std::mem::take(entries) {
			let name = entry
				.get_mut("name")
				.map(Value::take)
				.ok_or_else(|| invalid("hardforks.name"))?;
			let Value::String(name) = name else {
				return Err(invalid("hardforks.name"));
			};
			let height = entry
				.get_mut("blockheight")
				.map(Value::take)
				.ok_or_else(|| invalid("hardforks.blockheight"))?;
			if name.is_empty() || map.insert(name, height).is_some() {
				return Err(invalid("hardforks.name"));
			}
		}
		*forks = Value::Object(map);
	}
	serde_json::from_value(value)
		.map_err(|e| ProviderError::ParseError(format!("Invalid getversion response: {e}")))
}

#[cfg_attr(target_arch = "wasm32", async_trait(? Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<P: JsonRpcProvider> APITrait for RpcClient<P> {
	type Error = ProviderError;
	type Provider = P;

	fn rpc_client(&self) -> &RpcClient<Self::Provider> {
		self
	}

	fn nns_resolver(&self) -> H160 {
		self.nns_resolver_override
			.unwrap_or_else(|| crate::config::neo_config_lock().nns_resolver)
	}

	async fn network(&self) -> Result<u32, ProviderError> {
		if self.expected_network_magic.is_none()
			&& let Some(magic) = neo_config_lock().network
		{
			return Ok(magic);
		}
		Ok(self.node_version_ref().await?.protocol.network)
	}

	fn block_interval(&self) -> u32 {
		self.node_version.get().map_or_else(
			|| neo_config_lock().milliseconds_per_block,
			|v| v.protocol.milliseconds_per_block,
		)
	}

	fn polling_interval(&self) -> u32 {
		self.interval.map_or_else(
			|| self.block_interval(),
			|duration| duration.as_millis().clamp(1, u128::from(u32::MAX)) as u32,
		)
	}

	fn max_valid_until_block_increment(&self) -> u32 {
		self.reported_validity_increment()
			.unwrap_or_else(|| neo_config_lock().get_max_valid_until_block_increment())
	}

	//////////////////////// Neo methods////////////////////////////

	// Blockchain methods
	/// Gets the hash of the latest block in the blockchain.
	/// - Returns: The request object
	async fn get_best_block_hash(&self) -> Result<H256, ProviderError> {
		let hash: RpcHash = self.request("getbestblockhash", Vec::<H256>::new()).await?;
		Ok(hash.0)
	}

	/// Gets the block hash of the corresponding block based on the specified block index.
	/// - Parameter blockIndex: The block index
	/// - Returns: The request object
	async fn get_block_hash(&self, block_index: u32) -> Result<H256, ProviderError> {
		let hash: RpcHash = self.request("getblockhash", [block_index]).await?;
		Ok(hash.0)
	}

	/// Gets the corresponding block information according to the specified block hash.
	/// - Parameters:
	///   - blockHash: The block hash
	///   - returnFullTransactionObjects: Whether to get block information with all transaction objects or just the block header
	/// - Returns: The request object
	async fn get_block(&self, block_hash: H256, full_tx: bool) -> Result<NeoBlock, ProviderError> {
		self.fetch_block(BlockId::Hash(block_hash), full_tx).await
	}

	/// Gets the block by hash string.
	/// - Parameters:
	///   - hash: The block hash as a string
	///   - full_tx: Whether to get block information with all transaction objects or just the block header
	/// - Returns: The request object
	async fn get_block_by_hash(
		&self,
		hash: &str,
		full_tx: bool,
	) -> Result<NeoBlock, ProviderError> {
		let Ok(BlockId::Hash(block_hash)) = hash.parse() else {
			return Err(ProviderError::ParseError("Invalid block hash: expected 32 bytes".into()));
		};
		self.get_block(block_hash, full_tx).await
	}

	/// Gets the corresponding block information for the specified block hash.
	/// - Parameter blockHash: The block hash
	/// - Returns: The request object
	async fn get_raw_block(&self, block_hash: H256) -> Result<String, ProviderError> {
		self.raw_block_base64(block_hash.into()).await
	}

	// Node methods
	/// Gets the block header count of the blockchain.
	/// - Returns: The request object
	async fn get_block_header_count(&self) -> Result<u32, ProviderError> {
		self.request("getblockheadercount", Vec::<u32>::new()).await
	}

	/// Gets the block count of the blockchain.
	/// - Returns: The request object
	async fn get_block_count(&self) -> Result<u32, ProviderError> {
		self.request("getblockcount", Vec::<u32>::new()).await
	}

	/// Gets the corresponding block header information according to the specified block hash.
	/// - Parameter blockHash: The block hash
	/// - Returns: The request object
	async fn get_block_header(&self, block_hash: H256) -> Result<NeoBlock, ProviderError> {
		self.fetch_block(BlockId::Hash(block_hash), false).await
	}

	/// Gets the corresponding block header information according to the specified index.
	/// - Parameter blockIndex: The block index
	/// - Returns: The request object
	async fn get_block_header_by_index(&self, index: u32) -> Result<NeoBlock, ProviderError> {
		self.fetch_block(BlockId::Index(index), false).await
	}

	/// Gets the corresponding block header information according to the specified block hash.
	/// - Parameter blockHash: The block hash
	/// - Returns: The request object
	async fn get_raw_block_header(&self, block_hash: H256) -> Result<String, ProviderError> {
		self.raw_header_base64(block_hash.into()).await
	}

	/// Gets the corresponding block header information according to the specified index.
	/// - Parameter blockIndex: The block index
	/// - Returns: The request object
	async fn get_raw_block_header_by_index(&self, index: u32) -> Result<String, ProviderError> {
		self.raw_header_base64(index.into()).await
	}

	/// Gets the native contracts list, which includes the basic information of native contracts and the contract descriptive file `manifest.json`.
	/// - Returns: The request object
	async fn get_native_contracts(&self) -> Result<Vec<NativeContractState>, ProviderError> {
		self.request_native_contracts().await
	}

	/// Gets the contract information.
	/// - Parameter contractHash: The contract script hash
	/// - Returns: The request object
	async fn get_contract_state(&self, hash: H160) -> Result<ContractState, ProviderError> {
		self.request_contract(Lookup::Hash(hash)).await
	}

	/// Fetch the contract whose signed 32-bit ID matches the request.
	async fn get_contract_state_by_id(&self, id: i64) -> Result<ContractState, ProviderError> {
		let expected = i32::try_from(id).map_err(|_| {
			ProviderError::ParseError(format!("Contract ID {id} does not fit in i32"))
		})?;
		self.request_contract(Lookup::Id(expected)).await
	}

	/// Gets the native contract information by its name.
	///
	/// This RPC only works for native contracts.
	/// - Parameter contractName: The name of the native contract
	/// - Returns: The request object
	async fn get_native_contract_state(&self, name: &str) -> Result<ContractState, ProviderError> {
		self.request_contract(Lookup::Native(name)).await
	}

	/// Gets a list of unconfirmed or confirmed transactions in memory.
	/// - Returns: The request object
	async fn get_mem_pool(&self) -> Result<MemPoolDetails, ProviderError> {
		// Validate every hash instead of silently filtering invalid entries.
		#[serde_as]
		#[derive(Debug, Deserialize, Serialize)]
		struct Pool {
			#[serde_as(as = "PickFirst<(_, DisplayFromStr)>")]
			height: u32,
			verified: Vec<RpcHash>,
			unverified: Vec<RpcHash>,
		}
		let pool: Pool = self.request("getrawmempool", [1]).await?;
		let hashes = |items: Vec<RpcHash>| {
			items
				.into_iter()
				.map(|hash| crate::neo_types::uint256_from_h256(&hash.0))
				.collect()
		};
		Ok(MemPoolDetails {
			height: pool.height,
			verified: hashes(pool.verified),
			unverified: hashes(pool.unverified),
		})
	}

	/// Gets the transaction IDs currently in the memory pool.
	/// - Returns: The request object
	async fn get_raw_mem_pool(&self) -> Result<Vec<H256>, ProviderError> {
		let hashes: Vec<RpcHash> = self.request("getrawmempool", Vec::<H256>::new()).await?;
		Ok(hashes.into_iter().map(|hash| hash.0).collect())
	}

	/// Gets the corresponding transaction information based on the specified transaction hash.
	/// - Parameter txHash: The transaction hash
	/// - Returns: The request object
	async fn get_transaction(&self, hash: H256) -> Result<RTransaction, ProviderError> {
		let tx: RTransaction = self.request("getrawtransaction", (hex::encode(hash), 1)).await?;
		if tx.hash != hash {
			return Err(ProviderError::ParseError(format!(
				"Requested transaction hash {hash:#x}, received {:#x}",
				tx.hash
			)));
		}
		Ok(tx)
	}

	/// Gets the corresponding transaction information based on the specified transaction hash.
	/// - Parameter txHash: The transaction hash
	/// - Returns: The request object
	async fn get_raw_transaction(&self, tx_hash: H256) -> Result<String, ProviderError> {
		Ok(self.read_transaction(tx_hash).await?.encoded)
	}

	/// Gets the stored value according to the contract hash and the key.
	/// - Parameters:
	///   - contractHash: The contract hash
	///   - keyHexString: The key to look up in storage as a hexadecimal string
	/// - Returns: The request object
	async fn get_storage(&self, contract_hash: H160, key: &str) -> Result<String, ProviderError> {
		let key = encode_hex_parameter_as_base64(key, "storage key")?;
		Ok(self.read_binary("getstorage", (contract_hash.to_hex(), key)).await?.encoded)
	}

	/// Finds the storage entries of a contract based on the prefix and  start index.
	/// - Parameters:
	///   - contractHash: The contract hash
	///   - prefix_hex_string: The prefix to filter the storage entries
	///   - start_index: the start index
	/// - Returns: The request object
	async fn find_storage(
		&self,
		contract_hash: H160,
		prefix_hex_string: &str,
		start_index: u64,
	) -> Result<FindStorageResult, ProviderError> {
		self.storage_cursor(contract_hash, prefix_hex_string, start_index)?
			.fetch_page(start_index)
			.await
	}

	/// Finds the storage entries of a contract based on the prefix and  start index.
	/// - Parameters:
	///   - contract_id: The contract id
	///   - prefix_hex_string: The prefix to filter the storage entries
	///   - start_index: the start index
	/// - Returns: The request object
	async fn find_storage_with_id(
		&self,
		contract_id: i64,
		prefix_hex_string: &str,
		start_index: u64,
	) -> Result<FindStorageResult, ProviderError> {
		self.storage_cursor_by_id(contract_id, prefix_hex_string, start_index)?
			.fetch_page(start_index)
			.await
	}

	/// Gets the transaction height with the specified transaction hash.
	/// - Parameter txHash: The transaction hash
	/// - Returns: The request object
	async fn get_transaction_height(&self, tx_hash: H256) -> Result<u32, ProviderError> {
		let params = [tx_hash.to_value()];
		self.request("gettransactionheight", params.to_vec()).await
	}

	/// Gets the validators of the next block.
	/// - Returns: The request object
	async fn get_next_block_validators(&self) -> Result<Vec<Validator>, ProviderError> {
		self.request_wire_array(
			"getnextblockvalidators",
			Vec::<serde_json::Value>::new(),
			Validator::from_json,
		)
		.await
	}

	/// Gets the public key list of current Neo committee members.
	/// - Returns: The request object
	async fn get_committee(&self) -> Result<Vec<String>, ProviderError> {
		self.request("getcommittee", Vec::<String>::new()).await
	}

	/// Gets the current number of connections for the node.
	/// - Returns: The request object
	async fn get_connection_count(&self) -> Result<u32, ProviderError> {
		self.request("getconnectioncount", Vec::<u32>::new()).await
	}

	/// Gets a list of nodes that the node is currently connected or disconnected from.
	/// - Returns: The request object
	async fn get_peers(&self) -> Result<Peers, ProviderError> {
		let peers = self.request("getpeers", Vec::<Peers>::new()).await?;
		check_peers(&peers)?;
		Ok(peers)
	}

	/// Gets the version information of the node.
	/// - Returns: The request object
	async fn get_version(&self) -> Result<NeoVersion, ProviderError> {
		let raw = self.request("getversion", Vec::<serde_json::Value>::new()).await?;
		self.checked_version(raw)
	}

	/// Broadcasts a transaction over the NEO network.
	/// - Parameter rawTransactionHex: The raw transaction in hexadecimal
	/// - Returns: The request object
	async fn send_raw_transaction(&self, hex: String) -> Result<RawTransaction, ProviderError> {
		let encoded = encode_hex_parameter_as_base64(&hex, "raw transaction")?;
		self.submit_encoded_transaction(encoded).await
	}

	/// Sends a transaction to the network
	///
	/// # Arguments
	///
	/// * `tx` - The transaction to send
	///
	/// # Returns
	///
	/// A `Result` containing the transaction hash or a `ProviderError`
	async fn send_transaction<'a>(&self, tx: Transaction<'a, P>) -> Result<H256, ProviderError> {
		let (tx_bytes, expected, _) =
			tx.prepare_for_network(self).await.map_err(|err| match err {
				crate::neo_builder::TransactionError::ProviderError(error) => error,
				other => {
					ProviderError::ParseError(format!("Invalid transaction for broadcast: {other}"))
				},
			})?;
		Ok(self.send_prepared_transaction(&tx_bytes, expected).await?.hash)
	}

	/// Broadcasts a new block over the NEO network.
	/// - Parameter serializedBlockAsHex: The block in hexadecimal
	/// - Returns: The request object
	async fn submit_block(&self, hex: String) -> Result<SubmitBlock, ProviderError> {
		let encoded = encode_hex_parameter_as_base64(&hex, "serialized block")?;
		self.request("submitblock", vec![encoded.to_value()]).await
	}

	/// Broadcasts the node's address to the network
	async fn broadcast_address(&self) -> Result<bool, ProviderError> {
		self.request("broadcastaddr", Vec::<String>::new()).await
	}

	/// Broadcasts a block to the network
	async fn broadcast_block(&self, block: NeoBlock) -> Result<bool, ProviderError> {
		let block_json = serde_json::to_string(&block)
			.map_err(|e| ProviderError::ParseError(format!("Failed to serialize block: {}", e)))?;

		self.request("broadcastblock", vec![block_json.to_value()]).await
	}

	/// Broadcasts a request for blocks to the network
	///
	/// # Arguments
	///
	/// * `hash` - The hash of the block to start from
	/// * `count` - The number of blocks to request
	///
	/// # Returns
	///
	/// A `Result` containing a boolean indicating success or a `ProviderError`
	async fn broadcast_get_blocks(&self, hash: &str, count: u32) -> Result<bool, ProviderError> {
		let hash_obj = H256::from_str(hash)
			.map_err(|e| ProviderError::ParseError(format!("Invalid block hash: {}", e)))?;

		self.request("broadcastgetblocks", vec![hash_obj.to_value(), count.to_value()])
			.await
	}

	/// Broadcasts a transaction to the network
	///
	/// # Arguments
	///
	/// * `tx` - The transaction to broadcast
	///
	/// # Returns
	///
	/// A `Result` containing a boolean indicating success or a `ProviderError`
	async fn broadcast_transaction(&self, tx: RTransaction) -> Result<bool, ProviderError> {
		let tx_json = serde_json::to_string(&tx).map_err(|e| {
			ProviderError::ParseError(format!("Failed to serialize transaction: {}", e))
		})?;

		self.request("broadcasttransaction", vec![tx_json.to_value()]).await
	}

	/// Creates a contract deployment transaction
	async fn create_contract_deployment_transaction(
		&self,
		nef: NefFile,
		manifest: ContractManifest,
		signers: Vec<Signer>,
	) -> Result<TransactionBuilder<P>, ProviderError> {
		let nef_bytes = nef
			.try_to_array()
			.map_err(|e| ProviderError::ParseError(format!("Failed to serialize NEF: {}", e)))?;
		let manifest_json = serde_json::to_string(&manifest).map_err(|e| {
			ProviderError::ParseError(format!("Failed to serialize manifest: {}", e))
		})?;
		let contract_management = H160::from_str(
			crate::constants::native_contracts::CONTRACT_MANAGEMENT,
		)
		.map_err(|e| ProviderError::ParseError(format!("Invalid ContractManagement hash: {e}")))?;

		let mut script_builder = ScriptBuilder::new();
		script_builder
			.contract_call(
				&contract_management,
				"deploy",
				&[
					ContractParameter::byte_array(nef_bytes),
					ContractParameter::byte_array(manifest_json.into_bytes()),
				],
				None,
			)
			.map_err(|e| {
				ProviderError::ParseError(format!("Failed to create contract deploy script: {e}"))
			})?;

		let builder = TransactionBuilder::with_client(self)
			.extend_script(script_builder.to_bytes())
			.set_signers(signers)
			.map_err(|e| ProviderError::IllegalState(e.to_string()))?;

		Ok(builder)
	}

	/// Creates a contract update transaction
	async fn create_contract_update_transaction(
		&self,
		contract_hash: H160,
		nef: NefFile,
		manifest: ContractManifest,
		signers: Vec<Signer>,
	) -> Result<TransactionBuilder<P>, ProviderError> {
		let nef_bytes = nef
			.try_to_array()
			.map_err(|e| ProviderError::ParseError(format!("Failed to serialize NEF: {}", e)))?;
		let manifest_json = serde_json::to_string(&manifest).map_err(|e| {
			ProviderError::ParseError(format!("Failed to serialize manifest: {}", e))
		})?;

		let mut script_builder = ScriptBuilder::new();
		script_builder
			.contract_call(
				&contract_hash,
				"update",
				&[
					ContractParameter::byte_array(nef_bytes),
					ContractParameter::byte_array(manifest_json.into_bytes()),
				],
				None,
			)
			.map_err(|e| {
				ProviderError::ParseError(format!("Failed to create contract update script: {e}"))
			})?;

		let builder = TransactionBuilder::with_client(self)
			.extend_script(script_builder.to_bytes())
			.set_signers(signers)
			.map_err(|e| ProviderError::IllegalState(e.to_string()))?;

		Ok(builder)
	}

	/// Creates an invocation transaction
	async fn create_invocation_transaction(
		&self,
		contract_hash: H160,
		method: &str,
		parameters: Vec<ContractParameter>,
		signers: Vec<Signer>,
	) -> Result<TransactionBuilder<P>, ProviderError> {
		let mut script_builder = ScriptBuilder::new();
		script_builder
			.contract_call(&contract_hash, method, &parameters, None)
			.map_err(|e| {
				ProviderError::ParseError(format!("Failed to create contract call: {}", e))
			})?;

		let builder = TransactionBuilder::with_client(self)
			.extend_script(script_builder.to_bytes())
			.set_signers(signers)
			.map_err(|e| ProviderError::IllegalState(e.to_string()))?;

		Ok(builder)
	}

	// MARK: SmartContract Methods

	/// Invokes the function with `functionName` of the smart contract with the specified contract hash.
	/// - Parameters:
	///   - contractHash: The contract hash to invoke
	///   - functionName: The function to invoke
	///   - contractParams: The parameters of the function
	///   - signers: The signers
	/// - Returns: The request object
	async fn invoke_function(
		&self,
		contract_hash: &H160,
		method: String,
		params: Vec<ContractParameter>,
		signers: Option<Vec<Signer>>,
	) -> Result<InvocationResult, ProviderError> {
		validate_invocation_params(&params)?;
		let signers =
			signers.as_deref().map(try_transaction_signers).transpose()?.unwrap_or_default();
		self.request_invocation("invokefunction", (contract_hash.to_hex(), method, params, signers))
			.await
	}

	/// Invokes a script.
	/// - Parameters:
	///   - scriptHex: The script to invoke
	///   - signers: The signers
	/// - Returns: The request object
	async fn invoke_script(
		&self,
		hex: String,
		signers: Vec<Signer>,
	) -> Result<InvocationResult, ProviderError> {
		let script = hex::decode(hex)
			.map_err(|e| ProviderError::ParseError(format!("Failed to parse hex: {e}")))?;
		self.invoke_script_bytes(&script, &signers).await
	}

	async fn invoke_script_bytes(
		&self,
		script: &[u8],
		signers: &[Signer],
	) -> Result<InvocationResult, ProviderError> {
		let signers = try_transaction_signers(signers)?;
		self.request_invocation("invokescript", (script.to_base64(), signers)).await
	}

	/// Gets the unclaimed GAS of the account with the specified script hash.
	/// - Parameter scriptHash: The account's script hash
	/// - Returns: The request object
	async fn get_unclaimed_gas(&self, hash: H160) -> Result<UnclaimedGas, ProviderError> {
		self.request("getunclaimedgas", [hash.to_address()]).await
	}

	/// Gets a list of plugins loaded by the node.
	/// - Returns: The request object
	async fn list_plugins(&self) -> Result<Vec<Plugin>, ProviderError> {
		self.request("listplugins", Vec::<u32>::new()).await
	}

	/// Verifies whether the address is a valid NEO address.
	/// - Parameter address: The address to verify
	/// - Returns: The request object
	async fn validate_address(&self, address: &str) -> Result<ValidateAddress, ProviderError> {
		#[derive(Debug, Deserialize, Serialize)]
		struct Validation {
			address: String,
			isvalid: bool,
		}
		let result: Validation = self.request("validateaddress", [address]).await?;
		if result.address != address {
			return Err(ProviderError::ParseError(
				"validateaddress returned a different address".into(),
			));
		}
		Ok(ValidateAddress { address: result.address, is_valid: result.isvalid })
	}

	/// Closes the current wallet.
	/// - Returns: The request object
	async fn close_wallet(&self) -> Result<bool, ProviderError> {
		self.request("closewallet", Vec::<u32>::new()).await
	}

	/// Exports the private key of the specified script hash.
	/// - Parameter scriptHash: The account's script hash
	/// - Returns: The request object
	async fn dump_priv_key(&self, script_hash: H160) -> Result<String, ProviderError> {
		let params = [script_hash.to_address()].to_vec();
		self.request("dumpprivkey", params).await
	}

	/// Gets the wallet balance of the corresponding token.
	/// - Parameter tokenHash: The token hash
	/// - Returns: The request object
	async fn get_wallet_balance(&self, token_hash: H160) -> Result<WalletBalance, ProviderError> {
		self.request("getwalletbalance", vec![token_hash.to_value()]).await
	}

	/// Creates a new address.
	/// - Returns: The request object
	async fn get_new_address(&self) -> Result<String, ProviderError> {
		self.request("getnewaddress", Vec::<u32>::new()).await
	}

	/// Gets the amount of unclaimed GAS in the wallet.
	/// - Returns: The request object
	async fn get_wallet_unclaimed_gas(&self) -> Result<String, ProviderError> {
		self.request("getwalletunclaimedgas", Vec::<String>::new()).await
	}

	/// Gets the current wallet height.
	/// - Returns: The request object
	async fn get_wallet_height(&self) -> Result<u32, ProviderError> {
		self.request("getwalletheight", Vec::<u32>::new()).await
	}

	/// Imports a private key to the wallet.
	/// - Parameter privateKeyInWIF: The private key in WIF-format
	/// - Returns: The request object
	async fn import_priv_key(&self, priv_key: String) -> Result<NeoAddress, ProviderError> {
		let params = [priv_key.to_value()].to_vec();
		self.request("importprivkey", params).await
	}

	/// Calculates the network fee for the specified transaction.
	/// - Parameter tx_hex: The transaction in hexadecimal
	/// - Returns: The request object
	async fn calculate_network_fee(&self, tx_hex: String) -> Result<NeoNetworkFee, ProviderError> {
		self.request_network_fee(encode_hex_parameter_as_base64(&tx_hex, "transaction")?)
			.await
	}

	/// Lists all the addresses in the current wallet.
	/// - Returns: The request object
	async fn list_address(&self) -> Result<Vec<NeoAddress>, ProviderError> {
		self.request("listaddress", Vec::<NeoAddress>::new()).await
	}

	/// Opens the specified wallet.
	/// - Parameters:
	///   - walletPath: The wallet file path
	///   - password: The password for the wallet
	/// - Returns: The request object
	async fn open_wallet(&self, path: String, password: String) -> Result<bool, ProviderError> {
		self.request("openwallet", vec![path.to_value(), password.to_value()]).await
	}

	/// Transfers an amount of a token from an account to another account.
	/// - Parameters:
	///   - tokenHash: The token hash of the NEP-17 contract
	///   - from: The transferring account's script hash
	///   - to: The recipient
	///   - amount: The transfer amount in token fractions
	/// - Returns: The request object
	async fn send_from(
		&self,
		token_hash: H160,
		from: H160,
		to: H160,
		amount: u32,
	) -> Result<RTransaction, ProviderError> {
		let params = json!([token_hash.to_hex(), from.to_address(), to.to_address(), amount,]);
		self.request("sendfrom", params).await
	}

	/// Initiates multiple transfers to multiple accounts from one specific account in a transaction.
	/// - Parameters:
	///   - from: The transferring account's script hash
	///   - txSendTokens: a list of ``TransactionSendToken`` objects, that each contains the token hash, the recipient and the transfer amount.
	/// - Returns: The request object
	async fn send_many(
		&self,
		from: Option<H160>,
		send_tokens: Vec<TransactionSendToken>,
	) -> Result<RTransaction, ProviderError> {
		let params = match from {
			Some(f) => json!([f.to_address(), send_tokens]),
			None => json!([send_tokens]),
		};
		self.request("sendmany", params).await
	}

	/// Transfers an amount of a token to another account.
	/// - Parameters:
	///   - tokenHash: The token hash of the NEP-17 contract
	///   - to: The recipient
	///   - amount: The transfer amount in token fractions
	/// - Returns: The request object
	async fn send_to_address(
		&self,
		token_hash: H160,
		to: H160,
		amount: u32,
	) -> Result<RTransaction, ProviderError> {
		let params = json!([token_hash.to_hex(), to.to_address(), amount]);
		self.request("sendtoaddress", params).await
	}

	async fn cancel_transaction(
		&self,
		tx_hash: H256,
		signers: Vec<H160>,
		extra_fee: Option<u64>,
	) -> Result<RTransaction, ProviderError> {
		if signers.is_empty() {
			return Err(ProviderError::CustomError("signers must not be empty".into()));
		}
		let signer_addresses: Vec<String> =
			signers.into_iter().map(|signer| signer.to_address()).collect();
		let params = json!([
			hex::encode(tx_hash.0),
			signer_addresses,
			extra_fee.map_or("".to_string(), |fee| fee.to_string())
		]);
		self.request("canceltransaction", params).await
	}

	/// Gets the application logs of the specified transaction hash.
	/// - Parameter txHash: The transaction hash
	/// - Returns: The request object
	async fn get_application_log(&self, tx_hash: H256) -> Result<ApplicationLog, ProviderError> {
		let log: ApplicationLog = self.request("getapplicationlog", [hex::encode(tx_hash)]).await?;
		log.validate_transaction(tx_hash).map_err(ProviderError::ParseError)?;
		Ok(log)
	}

	/// Gets the balance of all NEP-17 token assets in the specified script hash.
	/// - Parameter scriptHash: The account's script hash
	/// - Returns: The request object
	async fn get_nep17_balances(&self, script_hash: H160) -> Result<Nep17Balances, ProviderError> {
		self.request_token_response(script_hash, &[]).await
	}

	/// Gets all the NEP-17 transaction information occurred in the specified script hash.
	/// - Parameter scriptHash: The account's script hash
	/// - Returns: The request object
	async fn get_nep17_transfers(
		&self,
		script_hash: H160,
	) -> Result<Nep17Transfers, ProviderError> {
		self.request_token_response(script_hash, &[]).await
	}

	/// Gets all the NEP17 transaction information occurred in the specified script hash since the specified time.
	/// - Parameters:
	///   - scriptHash: The account's script hash
	///   - from: The timestamp transactions occurred since
	/// - Returns: The request object
	async fn get_nep17_transfers_from(
		&self,
		script_hash: H160,
		from: u64,
	) -> Result<Nep17Transfers, ProviderError> {
		self.request_token_response(script_hash, &[from]).await
	}

	/// Gets all the NEP17 transaction information occurred in the specified script hash in the specified time range.
	/// - Parameters:
	///   - scriptHash: The account's script hash
	///   - from: The start timestamp
	///   - to: The end timestamp
	/// - Returns: The request object
	async fn get_nep17_transfers_range(
		&self,
		script_hash: H160,
		from: u64,
		to: u64,
	) -> Result<Nep17Transfers, ProviderError> {
		self.request_token_response(script_hash, &[from, to]).await
	}

	/// Gets all NEP-11 balances of the specified account.
	/// - Parameter scriptHash: The account's script hash
	/// - Returns: The request object
	async fn get_nep11_balances(&self, script_hash: H160) -> Result<Nep11Balances, ProviderError> {
		self.request_token_response(script_hash, &[]).await
	}

	/// Gets all NEP-11 transaction of the given account.
	/// - Parameter scriptHash: The account's script hash
	/// - Returns: The request object
	async fn get_nep11_transfers(
		&self,
		script_hash: H160,
	) -> Result<Nep11Transfers, ProviderError> {
		self.request_token_response(script_hash, &[]).await
	}

	/// Gets all NEP-11 transaction of the given account since the given time.
	/// - Parameters:
	///   - scriptHash: The account's script hash
	///   - from: The date from when to report transactions
	/// - Returns: The request object
	async fn get_nep11_transfers_from(
		&self,
		script_hash: H160,
		from: u64,
	) -> Result<Nep11Transfers, ProviderError> {
		self.request_token_response(script_hash, &[from]).await
	}

	/// Gets all NEP-11 transactions of the given account in the time span between `from` and `to`.
	/// - Parameters:
	///   - scriptHash: The account's script hash
	///   - from: The start timestamp
	///   - to: The end timestamp
	/// - Returns: The request object
	async fn get_nep11_transfers_range(
		&self,
		script_hash: H160,
		from: u64,
		to: u64,
	) -> Result<Nep11Transfers, ProviderError> {
		self.request_token_response(script_hash, &[from, to]).await
	}

	/// Gets the properties of the token with `tokenId` from the NEP-11 contract with `scriptHash`.
	///
	/// The properties are a mapping from the property name string to the value string.
	/// The value is plain text if the key is one of the properties defined in the NEP-11 standard.
	/// Otherwise, the value is a Base64-encoded byte array.
	///
	/// To receive custom property values that consist of nested types (e.g., Maps or Arrays) use ``invokeFunction(_:_:_:)``  to directly invoke the method `properties` of the NEP-11 smart contract.
	/// - Parameters:
	///   - scriptHash: The account's script hash
	///   - tokenId: The ID of the token as a hexadecimal string
	/// - Returns: The request object
	async fn get_nep11_properties(
		&self,
		script_hash: H160,
		token_id: &str,
	) -> Result<HashMap<String, String>, ProviderError> {
		let digits = token_id_digits(token_id).map_err(|e| ProviderError::ParseError(e.into()))?;
		let props = self.request_nep11_properties(script_hash, digits.to_ascii_lowercase()).await?;
		Ok(props
			.fields
			.into_iter()
			.filter_map(|(key, value)| value.map(|s| (key, s)))
			.collect())
	}

	/// Gets the state root by the block height.
	/// - Parameter blockIndex: The block index
	/// - Returns: The request object
	async fn get_state_root(&self, block_index: u32) -> Result<StateRoot, ProviderError> {
		self.fetch_state_root(block_index).await
	}

	/// Gets the proof based on the root hash, the contract hash and the storage key.
	/// - Parameters:
	///   - rootHash: The root hash
	///   - contractHash: The contract hash
	///   - storageKeyHex: The storage key
	/// - Returns: The request object
	async fn get_proof(
		&self,
		root_hash: H256,
		contract_hash: H160,
		key: &str,
	) -> Result<String, ProviderError> {
		let key = encode_hex_parameter_as_base64(key, "storage key")?;
		Ok(self
			.read_binary("getproof", (hex::encode(root_hash), contract_hash.to_hex(), key))
			.await?
			.encoded)
	}

	/// Verifies the proof data and gets the value of the storage corresponding to the key.
	/// - Parameters:
	///   - rootHash: The root hash
	///   - proof: The proof data of the state root
	/// - Returns: The request object
	async fn verify_proof(&self, root_hash: H256, proof: &str) -> Result<String, ProviderError> {
		let proof = encode_hex_parameter_as_base64(proof, "proof")?;
		Ok(self.read_binary("verifyproof", (hex::encode(root_hash), proof)).await?.encoded)
	}

	/// Gets the state root height.
	/// - Returns: The request object
	async fn get_state_height(&self) -> Result<StateHeight, ProviderError> {
		self.request("getstateheight", Vec::<StateHeight>::new()).await
	}

	/// Gets the state.
	/// - Parameters:
	///   - rootHash: The root hash
	///   - contractHash: The contract hash
	///   - keyHex: The storage key
	/// - Returns: The request object
	async fn get_state(
		&self,
		root_hash: H256,
		contract_hash: H160,
		key: &str,
	) -> Result<String, ProviderError> {
		let key = encode_hex_parameter_as_base64(key, "storage key")?;
		Ok(self
			.read_binary("getstate", (hex::encode(root_hash), contract_hash.to_hex(), key))
			.await?
			.encoded)
	}

	/// Gets a list of states that match the provided key prefix.
	///
	/// Includes proofs of the first and last entry.
	/// - Parameters:
	///   - rootHash: The root hash
	///   - contractHash: The contact hash
	///   - keyPrefixHex: The key prefix
	///   - startKeyHex: The start key
	///   - countFindResultItems: The number of results. An upper limit is defined in the Neo core
	/// - Returns: The request object
	async fn find_states(
		&self,
		root_hash: H256,
		contract_hash: H160,
		key_prefix: &str,
		start_key: Option<&str>,
		count: Option<u32>,
	) -> Result<States, ProviderError> {
		self.fetch_states(root_hash, contract_hash, key_prefix, start_key, count).await
	}

	async fn get_block_by_index(
		&self,
		index: u32,
		full_tx: bool,
	) -> Result<NeoBlock, ProviderError> {
		self.fetch_block(BlockId::Index(index), full_tx).await
	}

	async fn get_raw_block_by_index(&self, index: u32) -> Result<String, ProviderError> {
		self.raw_block_base64(index.into()).await
	}

	/// Invokes the function with `functionName` of the smart contract with the specified contract hash.
	///
	/// Includes diagnostics from the invocation.
	/// - Parameters:
	///   - contractHash: The contract hash to invoke
	///   - functionName: The function to invoke
	///   - contractParams: The parameters of the function
	///   - signers: The signers
	/// - Returns: The request object
	async fn invoke_function_diagnostics(
		&self,
		contract_hash: H160,
		function_name: String,
		params: Vec<ContractParameter>,
		signers: Vec<Signer>,
	) -> Result<InvocationResult, ProviderError> {
		validate_invocation_params(&params)?;
		let signers = try_transaction_signers(&signers)?;
		self.request_invocation(
			"invokefunction",
			(contract_hash.to_hex(), function_name, params, signers, true),
		)
		.await
	}

	/// Invokes a script.
	///
	/// Includes diagnostics from the invocation.
	/// - Parameters:
	///   - scriptHex: The script to invoke
	///   - signers: The signers
	/// - Returns: The request object
	async fn invoke_script_diagnostics(
		&self,
		hex: String,
		signers: Vec<Signer>,
	) -> Result<InvocationResult, ProviderError> {
		let script = hex::decode(hex)
			.map_err(|e| ProviderError::ParseError(format!("Failed to parse hex: {e}")))?;
		self.invoke_script_diagnostics_bytes(&script, &signers).await
	}

	/// Returns the results from an iterator.
	///
	/// The results are limited to `count` items. If `count` is greater than `MaxIteratorResultItems` in the Neo Node's configuration file, this request fails.
	/// - Parameters:
	///   - sessionId: The session id
	///   - iteratorId: The iterator id
	///   - count: The maximal number of stack items returned
	/// - Returns: The request object
	async fn traverse_iterator(
		&self,
		session_id: String,
		iterator_id: String,
		count: u32,
	) -> Result<Vec<StackItem>, ProviderError> {
		self.traverse_iterator_ref(&session_id, &iterator_id, count).await
	}

	async fn terminate_session(&self, session_id: &str) -> Result<bool, ProviderError> {
		self.request("terminatesession", [session_id]).await
	}

	async fn invoke_contract_verify(
		&self,
		hash: H160,
		params: Vec<ContractParameter>,
		signers: Vec<Signer>,
	) -> Result<InvocationResult, ProviderError> {
		validate_invocation_params(&params)?;
		let signers = try_transaction_signers(&signers)?;
		self.request_invocation("invokecontractverify", (hash.to_hex(), params, signers))
			.await
	}

	fn get_raw_mempool<'life0, 'async_trait>(
		&'life0 self,
	) -> Pin<Box<dyn Future<Output = Result<MemPoolDetails, Self::Error>> + Send + 'async_trait>>
	where
		'life0: 'async_trait,
		Self: 'async_trait,
	{
		Box::pin(async move { self.get_mem_pool().await })
	}

	fn import_private_key<'life0, 'async_trait>(
		&'life0 self,
		wif: String,
	) -> Pin<Box<dyn Future<Output = Result<NeoAddress, Self::Error>> + Send + 'async_trait>>
	where
		'life0: 'async_trait,
		Self: 'async_trait,
	{
		Box::pin(async move { self.import_priv_key(wif).await })
	}

	fn get_block_header_hash<'life0, 'async_trait>(
		&'life0 self,
		hash: H256,
	) -> Pin<Box<dyn Future<Output = Result<NeoBlock, Self::Error>> + Send + 'async_trait>>
	where
		'life0: 'async_trait,
		Self: 'async_trait,
	{
		Box::pin(async move { self.get_block_header(hash).await })
	}

	async fn send_to_address_send_token(
		&self,
		send_token: &TransactionSendToken,
	) -> Result<RTransaction, ProviderError> {
		let params = json!([send_token.token.to_hex(), send_token.address, send_token.value,]);
		self.request("sendtoaddress", params).await
	}

	async fn send_from_send_token(
		&self,
		send_token: &TransactionSendToken,
		from: H160,
	) -> Result<RTransaction, ProviderError> {
		let params = json!([
			send_token.token.to_hex(),
			from.to_address(),
			send_token.address,
			send_token.value,
		]);
		self.request("sendfrom", params).await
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
mod tests {
	use super::*;
	use crate::{
		neo_builder::{
			AccountSigner, OracleResponse, OracleResponseCode, TransactionAttribute, WitnessScope,
		},
		neo_clients::{APITrait, MockProvider},
		neo_protocol::Account,
	};
	#[tokio::test]
	async fn token_reply_checks_requested_account_in_all_lookup_forms() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let user = H160::repeat_byte(1);
		let other = H160::repeat_byte(2).to_address();
		for method in ["getnep17balances", "getnep11balances"] {
			provider.push_result(method, json!({"address":other,"balance":[]}));
		}
		for method in ["getnep17transfers", "getnep11transfers"] {
			provider.push_result(method, json!({"address":other,"sent":[],"received":[]}));
		}
		for error in [
			client.get_nep17_balances(user).await.unwrap_err(),
			client.get_nep11_balances(user).await.unwrap_err(),
			client.get_nep17_transfers(user).await.unwrap_err(),
			client.get_nep17_transfers_from(user, 1).await.unwrap_err(),
			client.get_nep17_transfers_range(user, 1, 2).await.unwrap_err(),
			client.get_nep11_transfers(user).await.unwrap_err(),
			client.get_nep11_transfers_from(user, 1).await.unwrap_err(),
			client.get_nep11_transfers_range(user, 1, 2).await.unwrap_err(),
		] {
			assert_parse_error(error, "address");
		}
		assert_eq!(provider.take_requests().len(), 8);
	}

	#[tokio::test]
	async fn token_reply_rejects_partial_and_invalid_balance_lists() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let user = H160::repeat_byte(1);
		let asset = H160::repeat_byte(3);
		let entry = json!({"assethash":asset,"amount":"2","lastupdatedblock":4});
		for rows in [
			json!(null),
			json!([entry, {}]),
			json!([entry, entry]),
			json!([{"assethash":asset,"amount":"-1","lastupdatedblock":4}]),
		] {
			provider.push_result(
				"getnep17balances",
				json!({"address":user.to_address(),"balance":rows}),
			);
			assert!(
				matches!(client.get_nep17_balances(user).await, Err(ProviderError::ParseError(_))),
				"{rows}"
			);
		}
		for row in [
			json!({"assethash":asset, "tokens":[{}]}),
			json!({"assethash":asset, "decimals":256, "tokens":[]}),
			json!({"assethash":asset, "tokens":[{"tokenid":"02","amount":"-1","lastupdatedblock":4}]}),
		] {
			provider.push_result(
				"getnep11balances",
				json!({"address":user.to_address(),"balance":[row]}),
			);
			assert!(
				matches!(client.get_nep11_balances(user).await, Err(ProviderError::ParseError(_))),
				"{row}"
			);
		}
	}

	#[tokio::test]
	async fn token_reply_checks_the_entire_nft_id_in_balances_and_transfers() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let user = H160::repeat_byte(1);
		let asset = H160::repeat_byte(3);
		for id in ["00fF", "0x00ff", "0x0x00ff", "0x0", " 00ff"] {
			let address = user.to_address();
			provider.push_result(
				"getnep11balances",
				json!({"address":address,"balance":[{
					"assethash":asset,"tokens":[{"tokenid":id,"amount":"1","lastupdatedblock":4}]
				}]}),
			);
			provider.push_result(
				"getnep11transfers",
				json!({"address":address,"sent":[],"received":[{
					"assethash":asset,"tokenid":id,"amount":"1","timestamp":1234,"transferaddress":null,
					"blockindex":4,"transfernotifyindex":1,"txhash":H256::repeat_byte(2)
				}]}),
			);
			let balances = client.get_nep11_balances(user).await;
			let transfers = client.get_nep11_transfers(user).await;
			if matches!(id, "00fF" | "0x00ff") {
				assert_eq!(balances.unwrap().balances[0].tokens[0].token_id, [0, 255]);
				assert_eq!(transfers.unwrap().received[0].token_id, [0, 255]);
			} else {
				assert!(balances.is_err() && transfers.is_err(), "malformed ID {id} was accepted");
			}
		}
	}

	#[tokio::test]
	async fn token_reply_reports_lost_transfers_and_invalid_time_ranges() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let user = H160::repeat_byte(1);
		assert!(client.get_nep17_transfers_range(user, 2, 1).await.is_err());
		assert!(client.get_nep11_transfers_range(user, 2, 1).await.is_err());
		assert!(provider.take_requests().is_empty());
		for (sent, received) in
			[(json!([]), json!(null)), (json!([{}]), json!([])), (json!([]), json!([42]))]
		{
			let reply = json!({"address":user.to_address(),"sent":sent,"received":received});
			provider.push_result("getnep11transfers", reply.clone());
			provider.push_result("getnep17transfers", reply);
			assert!(matches!(
				client.get_nep11_transfers(user).await,
				Err(ProviderError::ParseError(_))
			));
			assert!(matches!(
				client.get_nep17_transfers(user).await,
				Err(ProviderError::ParseError(_))
			));
		}
		provider.push_result(
			"getnep17transfers",
			json!({"address":user.to_address(),"sent":[],"received":[]}),
		);
		assert!(client.get_nep17_transfers_range(user, 42, 42).await.unwrap().sent.is_empty());
		assert_eq!(provider.take_requests().back().unwrap().1, json!([user.to_address(), 42, 42]));
	}

	fn assert_parse_error(err: ProviderError, expected_fragment: &str) {
		match err {
			ProviderError::ParseError(message) => {
				assert!(
					message.contains(expected_fragment),
					"expected parse error containing '{expected_fragment}', got '{message}'"
				);
			},
			other => panic!("expected parse error, got {other:?}"),
		}
	}

	fn assert_illegal_state(err: ProviderError, expected_fragment: &str) {
		match err {
			ProviderError::IllegalState(message) => {
				assert!(
					message.contains(expected_fragment),
					"expected illegal state containing '{expected_fragment}', got '{message}'"
				);
			},
			other => panic!("expected illegal state, got {other:?}"),
		}
	}

	#[tokio::test]
	async fn read_only_function_results_without_gas_are_not_free_quotes() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_result(
			"invokefunction",
			json!({"state":"HALT","stack":[{"type":"Integer","value":"8"}]}),
		);
		let result = client
			.invoke_function(&H160::zero(), "decimals".into(), vec![], None)
			.await
			.unwrap();
		assert_eq!(result.stack, vec![StackItem::Integer(8)]);
		assert!(result.gas_consumed.is_empty());
		assert!(crate::neo_builder::parse_gas_consumed(&result.gas_consumed).is_err());
	}

	#[tokio::test]
	async fn invalid_parameters_do_not_reach_invocation_endpoints() {
		use crate::neo_types::{ContractParameter as P, ContractParameterExt};
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H160::zero();
		let nested = (0..32).fold(P::any(), |value, _| P::array(vec![value]));
		provider.push_result("invokefunction", json!({"state":"HALT","stack":[]}));
		client
			.invoke_function(&hash, "run".into(), vec![nested.clone()], None)
			.await
			.unwrap();
		assert_eq!(provider.take_requests().len(), 1);
		for bad in [
			nested,
			P::map(vec![(P::string("a".into()), P::any()), (P::byte_array(vec![97]), P::any())]),
			P::map(vec![(P::array(vec![]), P::any())]),
			P::integer(num_bigint::BigInt::from(1) << 255usize),
			P::integer(-(num_bigint::BigInt::from(1) << 255usize) - 1),
		] {
			let args = vec![P::any(), P::array(vec![bad])];
			let err = client
				.invoke_function(&hash, "run".into(), args.clone(), None)
				.await
				.unwrap_err();
			assert_parse_error(err, "params[1]");
			assert!(
				client
					.invoke_function_diagnostics(hash, "run".into(), args.clone(), vec![])
					.await
					.is_err()
			);
			assert!(client.invoke_contract_verify(hash, args, vec![]).await.is_err());
			assert!(provider.take_requests().is_empty());
		}
	}

	#[tokio::test]
	async fn closing_a_raw_invocation_releases_all_iterators_together() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut result = InvocationResult::from_rpc_value(
			"invokefunction",
			json!({"state":"HALT","session":"s","stack":[
				{"type":"InteropInterface","id":"a","iterator":[StackItem::Integer(5)]},
				{"type":"InteropInterface","id":"b"},
				{"type":"InteropInterface","iterator":[]}
			]}),
		)
		.unwrap();
		let original = result.clone();
		provider.push_result("terminatesession", json!(false));
		assert!(client.close_invocation_session(&mut result).await.is_err());
		assert_eq!(result, original);
		provider.push_result("terminatesession", json!(true));
		client.close_invocation_session(&mut result).await.unwrap();
		client.close_invocation_session(&mut result).await.unwrap();
		assert!(result.session.is_none());
		assert_eq!(result.iterator_ids, [None, None, None]);
		let prefix = result.iterator_expansion(0).unwrap();
		assert!(prefix.truncated);
		assert_eq!(prefix.values, [StackItem::Integer(5)]);
		assert!(!result.iterator_expansion(2).unwrap().truncated);
		assert_eq!(provider.take_requests().len(), 2);
	}

	#[tokio::test]
	async fn malformed_function_responses_close_their_session() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		for malformed in [
			json!({"gasconsumed":1.0}),
			json!({"gasconsumed":-1}),
			json!({"gasconsumed":u64::MAX}),
			json!({"gasconsumed":""}),
			json!({"gasconsumed":"  "}),
			json!({"stack":[{"type":"Integer","value":0.75}]}),
		] {
			let mut response = malformed.clone();
			response["state"] = json!("HALT");
			response["session"] = json!("s1");
			provider.push_result("invokefunction", response);
			provider.push_result("terminatesession", json!(true));
			let err = client
				.invoke_function(&H160::zero(), "method".into(), vec![], None)
				.await
				.unwrap_err();
			assert_parse_error(
				err,
				if malformed.get("stack").is_some() { "stack[0]" } else { "gasconsumed" },
			);
			let requests = provider.take_requests();
			assert_eq!(requests.len(), 2);
			assert_eq!(requests[0].0, "invokefunction");
			assert_eq!(requests[1], ("terminatesession".into(), json!(["s1"])));
		}
	}

	#[tokio::test]
	async fn completed_invocations_cannot_invent_zero_gas() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		for state in ["HALT", "FAULT"] {
			for response in [
				json!({"state":state}),
				json!({"state":state, "gasconsumed":null}),
				json!({"state":state, "gasconsumed":false}),
				json!({"state":state, "gasconsumed":[]}),
			] {
				provider.push_result("invokescript", response.clone());
				let err = client.invoke_script_bytes(&[1], &[]).await.expect_err("missing gas");
				assert!(err.to_string().contains("gasconsumed"), "{response}: {err}");
			}
		}
		for amount in [json!(0), json!("0"), json!(9007199254740993_u64), json!("0.00000001")] {
			provider.push_result("invokescript", json!({"state":"HALT","gasconsumed":amount}));
			let result = client.invoke_script_bytes(&[1], &[]).await.unwrap();
			assert_eq!(
				result.gas_consumed,
				amount.as_str().map(str::to_owned).unwrap_or_else(|| amount.to_string())
			);
		}
	}

	#[tokio::test]
	async fn rpc_invocations_never_return_partial_diagnostics_or_notifications() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H160::from_low_u64_be(17);
		for mut response in [
			json!({"state":"HALT","exception":false}),
			json!({"state":"HALT","notifications":[{"eventname":"Missing contract"}]}),
			json!({"state":"HALT","notifications":{}}),
			json!({"state":"HALT","diagnostics":{"storagechanges":[{"state":"Changed","key":"AQ=="}]}}),
			json!({"state":"HALT","diagnostics":{"storagechanges":[{"state":"Added","key":"AQ==","value":null}]}}),
			json!({"state":"HALT","diagnostics":{"storagechanges":[{"state":"Deleted"}]}}),
			json!({"state":"HALT","diagnostics":{"invokedcontracts":[null]}}),
			json!({"state":"HALT","diagnostics":{"invokedcontracts":[{"hash":hash},{"hash":hash}]}}),
			json!({"state":"HALT","diagnostics":{"storagechanges":[{"state":"Changed"}]}}),
			json!({"state":"HALT","diagnostics":{"invokedcontracts":{"hash":hash,"call":[null]}}}),
			json!({"state":"HALT","diagnostics":{"invokedcontracts":{"hash":hash,"call":[{"hash":hash,"call":[{}]}]}}}),
		] {
			response["gasconsumed"] = json!("1");
			for method in ["invokescript", "invokefunction", "invokecontractverify"] {
				provider.push_result(method, response.clone());
			}
			assert!(client.invoke_script_bytes(&[1], &[]).await.is_err(), "{response}");
			assert!(client.invoke_script_diagnostics_bytes(&[1], &[]).await.is_err());
			assert!(client.invoke_function(&hash, "method".into(), vec![], None).await.is_err());
			assert!(
				client
					.invoke_function_diagnostics(hash, "method".into(), vec![], vec![])
					.await
					.is_err()
			);
			assert!(client.invoke_contract_verify(hash, vec![], vec![]).await.is_err());
		}
	}

	#[tokio::test]
	async fn application_log_rpc_checks_all_triggers_and_rejects_ambiguous_ids() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H256::from_low_u64_be(42);
		let execution =
			|trigger: &str| json!({"trigger":trigger,"vmstate":"HALT","gasconsumed":"0"});
		let tx = execution("Application");
		let pre = execution("OnPersist");
		let post = execution("PostPersist");
		for response in [
			json!({"txid":hash,"blockhash":hash,"executions":[]}),
			json!({"txid":hash,"executions":[tx,pre]}),
			json!({"txid":hash,"executions":[execution("Verification")]}),
		] {
			provider.push_result("getapplicationlog", response);
			assert_parse_error(
				client.get_application_log(hash).await.unwrap_err(),
				&format!("{hash:#x}"),
			);
		}
		for response in [
			json!({"blockhash":hash,"executions":[pre,tx]}),
			json!({"blockhash":hash,"executions":[execution("All")]}),
		] {
			provider.push_result("getapplicationlog", response);
			assert_parse_error(
				client.get_block_application_log(hash).await.unwrap_err(),
				&format!("{hash:#x}"),
			);
		}
		provider
			.push_result("getapplicationlog", json!({"blockhash":hash,"executions":[pre,post]}));
		assert_eq!(client.get_block_application_log(hash).await.unwrap().executions.len(), 2);
	}

	#[tokio::test]
	async fn application_log_rpc_checks_identity_even_for_empty_executions() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H256::from_low_u64_be(0x010203);
		for response in [
			json!({"executions":[]}),
			json!({"blockhash":hash,"executions":[]}),
			json!({"txid":H256::zero(),"executions":[]}),
		] {
			provider.push_result("getapplicationlog", response);
			assert_parse_error(
				client.get_application_log(hash).await.unwrap_err(),
				&format!("{hash:#x}"),
			);
		}
		provider.push_result("getapplicationlog", json!({"txid":hash,"executions":[]}));
		assert_eq!(client.get_application_log(hash).await.unwrap().transaction_hash(), Some(hash));
	}

	#[tokio::test]
	async fn application_log_rpc_distinguishes_block_logs_from_transactions() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H256::from_low_u64_be(0x010203);
		for response in [
			json!({"blockhash":H256::zero(),"executions":[]}),
			json!({"txid":hash,"executions":[]}),
		] {
			provider.push_result("getapplicationlog", response);
			assert_parse_error(
				client.get_block_application_log(hash).await.unwrap_err(),
				&format!("{hash:#x}"),
			);
		}
		provider.push_result("getapplicationlog", json!({"blockhash":hash,"executions":[]}));
		assert!(
			client
				.get_block_application_log(hash)
				.await
				.unwrap()
				.transaction_hash()
				.is_none()
		);
	}

	#[tokio::test]
	async fn storage_rpc_rejects_incomplete_or_nonadvancing_pages() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		for response in [
			json!({}),
			json!({"truncated":false}),
			json!({"results":[]}),
			json!({"truncated":true,"results":[]}),
			json!({"truncated":true,"results":[],"next":8}),
			json!({"truncated":true,"results":[],"next":7}),
			json!({"truncated":false,"results":[{"key":"!","value":"AA=="}]}),
			json!({"truncated":false,"results":[{"key":"AA==","value":"?"}]}),
		] {
			provider.push_result("findstorage", response.clone());
			assert!(client.find_storage(H160::zero(), "", 8).await.is_err(), "{response}");
			assert!(client.find_storage_with_id(-5, "", 8).await.is_err(), "{response}");
		}
	}

	#[tokio::test]
	async fn block_hash_lookups_require_a_full_hex_string() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let digits = "AB".repeat(32);
		for value in [
			json!(format!("{}  ", "12".repeat(31))),
			json!(vec![1u8; 32]),
			json!(format!("0x0x{digits}")),
			json!("0x12"),
		] {
			provider.push_result("getblockhash", value.clone());
			provider.push_result("getbestblockhash", value.clone());
			assert!(client.get_block_hash(42).await.is_err(), "{value}");
			assert!(client.get_best_block_hash().await.is_err(), "{value}");
		}
		for prefix in ["", "0x", "0X"] {
			let value = json!(format!("{prefix}{digits}"));
			provider.push_result("getblockhash", value.clone());
			provider.push_result("getbestblockhash", value);
			assert_eq!(client.get_block_hash(42).await.unwrap(), H256::repeat_byte(0xab));
			assert_eq!(client.get_best_block_hash().await.unwrap(), H256::repeat_byte(0xab));
		}
	}

	#[tokio::test]
	async fn mempool_hashes_match_block_hash_format_without_losing_entries() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let id = H256::from_low_u64_be(0xabcdef);
		let upper = format!("{id:#x}").to_uppercase();
		provider.push_result("getrawmempool", json!([upper]));
		assert_eq!(client.get_raw_mem_pool().await.unwrap(), [id]);
		provider
			.push_result("getrawmempool", json!({"height":1,"verified":[upper],"unverified":[]}));
		assert_eq!(
			client.get_mem_pool().await.unwrap().verified,
			[crate::neo_types::uint256_from_h256(&id)]
		);
		let bad = format!("{}  ", "ab".repeat(31));
		provider.push_result("getrawmempool", json!([id, bad]));
		assert!(client.get_raw_mem_pool().await.is_err());
		provider
			.push_result("getrawmempool", json!({"height":1,"verified":[id],"unverified":[bad]}));
		assert!(client.get_mem_pool().await.is_err());
	}

	fn verbose_block() -> serde_json::Value {
		json!({
			"index":42, "hash":H256::from_low_u64_be(17), "size":120, "version":0,
			"previousblockhash":H256::zero(), "merkleroot":H256::zero(), "time":1,
			"nonce":"01", "nextconsensus":"test", "confirmations":1, "tx":[]
		})
	}

	#[tokio::test]
	async fn verbose_block_and_header_must_match_the_requested_identifier() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let hash = H256::from_low_u64_be(17);
		provider.push_result("getblock", verbose_block());
		let mut header = verbose_block();
		header.as_object_mut().unwrap().remove("tx");
		provider.push_result("getblockheader", header);
		for full in [true, false] {
			assert_eq!(client.get_block(hash, full).await.unwrap().index, 42);
			assert_eq!(client.get_block_by_index(42, full).await.unwrap().hash, hash);
			assert_parse_error(client.get_block(H256::zero(), full).await.unwrap_err(), "hash");
			assert_parse_error(client.get_block_by_index(41, full).await.unwrap_err(), "41");
		}
		assert!(client.get_block_header(hash).await.unwrap().transactions.is_none());
	}

	#[tokio::test]
	async fn verbose_block_hashes_check_merkle_order_and_duplicate_leaves() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let [a, b, c] = [1, 2, 3].map(H256::from_low_u64_be);
		// Independent vector: reverse display hashes, SHA256d each pair,
		// duplicate the odd leaf, SHA256d the parents and reverse for display.
		let root = "0xe9ffb584c62449f157c8be88257bd1eebb2d8ef824f5c86b43c4f8fd9e800d6a";
		let block = |ids: &[H256]| json!({"index":42,"merkleroot":root,"tx":ids.iter().map(|hash|json!({"hash":hash})).collect::<Vec<_>>()});
		provider.push_result("getblock", block(&[a, b, c]));
		assert_eq!(client.get_block_transaction_hashes(42).await.unwrap(), [a, b, c]);
		for bad in
			[block(&[a, c, b]), block(&[a, b, c, c]), block(&[]), json!({"index":42,"tx":[]})]
		{
			provider.push_result("getblock", bad);
			assert!(client.get_block_transaction_hashes(42).await.is_err());
		}
	}

	#[tokio::test]
	async fn verbose_block_rejects_an_inconsistent_merkle_root() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut block = verbose_block();
		block["merkleroot"] = json!(H256::repeat_byte(1));
		provider.push_result("getblock", block);
		assert!(client.get_block_by_index(42, true).await.is_err());
	}

	#[tokio::test]
	async fn a_verbose_block_requires_an_explicit_transaction_list() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut block = verbose_block();
		for tx in [Some(serde_json::Value::Null), None] {
			match tx {
				Some(value) => block["tx"] = value,
				None => {
					block.as_object_mut().unwrap().remove("tx");
				},
			}
			provider.push_result("getblock", block.clone());
			assert_parse_error(
				client.get_block_by_index(42, true).await.unwrap_err(),
				"transaction",
			);
		}
	}

	fn raw_transaction_fixture() -> Transaction<'static, MockProvider> {
		let mut tx = Transaction::<MockProvider>::new();
		tx.script = vec![0x40];
		tx.valid_until_block = 50;
		tx.signers
			.push(AccountSigner::none_hash160(H160::from_low_u64_be(1)).unwrap().into());
		tx.witnesses.push(crate::builder::Witness::default());
		tx
	}

	#[tokio::test]
	async fn verified_transaction_reads_preserve_wire_encoding_and_request_parameters() {
		let provider = MockProvider::new();
		let tx = raw_transaction_fixture();
		let hash = tx.tx_id().unwrap();
		let bytes = tx.try_to_array().unwrap();
		let client = RpcClient::new(provider.clone());
		provider.push_result("getrawtransaction", json!(bytes.to_base64()));
		assert_eq!(client.get_raw_transaction(hash).await.unwrap(), bytes.to_base64());
		assert_eq!(client.get_transaction_bytes(hash).await.unwrap(), bytes);
		let parsed = client.get_decoded_transaction(hash).await.unwrap();
		assert_eq!(parsed.tx_id().unwrap(), hash);
		assert_eq!(parsed.try_to_array().unwrap(), bytes);
		assert!(parsed.network.is_none());
		for _ in 0..3 {
			provider
				.assert_request("getrawtransaction", json!([hex::encode(hash), 0]))
				.unwrap();
		}
	}

	#[tokio::test]
	async fn raw_transaction_rejects_incorrect_identity_and_malformed_wire_payloads() {
		let provider = MockProvider::new();
		let tx = raw_transaction_fixture();
		let hash = tx.tx_id().unwrap();
		let client = RpcClient::new(provider.clone());
		let mut bytes = tx.try_to_array().unwrap();
		provider.push_result("getrawtransaction", json!(bytes.to_base64()));
		assert_parse_error(client.get_raw_transaction(H256::zero()).await.unwrap_err(), "hash");
		let truncated = (&bytes[..bytes.len() - 1]).to_base64();
		bytes.push(0);
		for bad in ["!invalid!".to_owned(), String::new(), truncated, bytes.to_base64()] {
			provider.push_result("getrawtransaction", json!(bad));
			assert!(matches!(
				client.get_raw_transaction(hash).await,
				Err(ProviderError::ParseError(_))
			));
		}
	}

	#[tokio::test]
	async fn verbose_transaction_must_match_the_requested_hash() {
		let provider = MockProvider::new();
		let hash = H256::from_low_u64_be(0x010203);
		provider.push_result(
			"getrawtransaction",
			json!({
				"hash":hash,"size":1,"version":0,"nonce":0,"sender":"test",
				"sysfee":"0","netfee":"0","validuntilblock":100,"script":"AQ=="
			}),
		);
		let client = RpcClient::new(provider);
		assert_eq!(client.get_transaction(hash).await.unwrap().hash, hash);
		assert_parse_error(client.get_transaction(H256::zero()).await.unwrap_err(), "hash");
	}

	fn invalid_signer() -> Signer {
		let account =
			Account::from_wif("Kzt94tAAiZSgH7Yt4i25DW6jJFprZFPSqTgLr5dWmWgKDKCjXMfZ").unwrap();
		let mut signer = AccountSigner::called_by_entry(&account).unwrap();
		signer.scope = WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY;
		Signer::from(signer)
	}

	#[tokio::test]
	async fn get_storage_rejects_invalid_hex_key_before_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());

		let err = client.get_storage(H160::zero(), "not-hex").await.unwrap_err();
		assert_parse_error(err, "storage key");
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn network_fee_quotes_preserve_integer_precision_and_range() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		for expected in [0, 9007199254740993, i64::MAX] {
			for raw in [json!(expected), json!(expected.to_string())] {
				provider.push_result("calculatenetworkfee", json!({"networkfee":raw}));
				assert_eq!(
					client.calculate_network_fee_bytes(&[1]).await.unwrap().network_fee,
					expected
				);
				assert_eq!(
					client.calculate_network_fee("01".into()).await.unwrap().network_fee,
					expected
				);
			}
		}
		for raw in [
			json!(1.25),
			json!(-1),
			json!("-1"),
			json!(u64::MAX),
			json!("9223372036854775808"),
			json!(true),
		] {
			provider.push_result("calculatenetworkfee", json!({"networkfee":raw}));
			assert!(client.calculate_network_fee_bytes(&[1]).await.is_err(), "{raw}");
			assert!(client.calculate_network_fee("01".into()).await.is_err(), "{raw}");
		}
	}

	#[tokio::test]
	async fn mempool_preserves_both_lists_or_rejects_the_whole_response() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let first = H256::from_low_u64_be(1);
		let second = H256::from_low_u64_be(2);
		provider.push_result(
			"getrawmempool",
			json!({"height":"42","verified":[first,second],"unverified":[second]}),
		);
		let pool = client.get_mem_pool().await.unwrap();
		assert_eq!(pool.height, 42);
		assert_eq!(
			pool.verified
				.iter()
				.map(crate::neo_types::h256_from_uint256)
				.collect::<Vec<_>>(),
			[first, second]
		);
		assert_eq!(crate::neo_types::h256_from_uint256(&pool.unverified[0]), second);
		for raw in [
			json!({"height":1,"verified":[first,"broken",second],"unverified":[]}),
			json!({"height":1,"verified":[],"unverified":[null]}),
			json!({"height":1,"verified":[]}),
			json!({"height":-1,"verified":[],"unverified":[]}),
			json!({"height":0.1,"verified":[],"unverified":[]}),
			json!({"height":4294967296_u64,"verified":[],"unverified":[]}),
		] {
			provider.push_result("getrawmempool", raw.clone());
			assert!(client.get_mem_pool().await.is_err(), "{raw}");
		}
	}

	#[tokio::test]
	async fn address_validation_requires_the_requested_address_and_a_boolean() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let address = "not-an-address";
		provider.push_result("validateaddress", json!({"address":address,"isvalid":false}));
		assert!(!client.validate_address(address).await.unwrap().is_valid);
		for raw in [
			json!({"address":"another","isvalid":true}),
			json!({"address":address,"isvalid":"false"}),
			json!({"address":address,"isvalid":1}),
			json!({"address":address,"isvalid":null}),
		] {
			provider.push_result("validateaddress", raw.clone());
			assert!(client.validate_address(address).await.is_err(), "{raw}");
		}
	}

	#[tokio::test]
	async fn bytes_and_hex_requests_have_the_same_wire_representation() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let script = &[0, 255, 1];
		let hex = hex::encode(script);
		provider.push_result(
			"invokescript",
			json!({"state":"HALT", "gasconsumed":"12", "script":"AP8B", "stack":[]}),
		);
		provider.push_result("calculatenetworkfee", json!({"networkfee":12}));
		provider.push_result("sendrawtransaction", json!(RawTransaction::new(H256::zero())));
		client.invoke_script(hex.clone(), vec![]).await.unwrap();
		client.invoke_script_bytes(script, &[]).await.unwrap();
		client.invoke_script_diagnostics(hex.clone(), vec![]).await.unwrap();
		client.invoke_script_diagnostics_bytes(script, &[]).await.unwrap();
		client.calculate_network_fee(hex.clone()).await.unwrap();
		client.calculate_network_fee_bytes(script).await.unwrap();
		client.send_raw_transaction(hex).await.unwrap();
		client.send_raw_transaction_bytes(script).await.unwrap();
		for (method, params) in [
			("invokescript", json!(["AP8B", []])),
			("invokescript", json!(["AP8B", [], true])),
			("calculatenetworkfee", json!(["AP8B"])),
			("sendrawtransaction", json!(["AP8B"])),
		] {
			provider.assert_request(method, &params).unwrap();
			provider.assert_request(method, &params).unwrap();
		}
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn raw_transaction_submission_respects_the_network_pin() {
		let provider = MockProvider::new();
		let mut version = crate::neo_clients::node_version_json();
		version["protocol"]["network"] = json!(5);
		provider.push_result("getversion", version);
		let client = RpcClient::new(provider.clone()).with_expected_network_magic(6);
		assert_parse_error(
			client.send_raw_transaction("invalid".into()).await.unwrap_err(),
			"raw transaction",
		);
		assert!(provider.take_requests().is_empty());
		let hex = client.send_raw_transaction("00".into()).await;
		let bytes = client.send_raw_transaction_bytes(&[0]).await;
		let methods: Vec<_> = provider.take_requests().into_iter().map(|r| r.0).collect();
		assert_eq!(methods, ["getversion", "getversion"]);
		assert_parse_error(hex.unwrap_err(), "node reported 5");
		assert_parse_error(bytes.unwrap_err(), "node reported 5");
	}

	#[tokio::test]
	async fn send_raw_transaction_rejects_invalid_hex_before_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());

		let err = client.send_raw_transaction("not-hex".to_string()).await.unwrap_err();
		assert_parse_error(err, "raw transaction");
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn verify_proof_rejects_invalid_hex_proof_before_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());

		let err = client.verify_proof(H256::zero(), "xyz").await.unwrap_err();
		assert_parse_error(err, "proof");
		assert!(provider.take_requests().is_empty());
	}

	fn encodable_test_nef() -> NefFile {
		NefFile::new("test-compiler".to_string(), vec![0x11, 0x40])
	}

	fn named_test_manifest() -> ContractManifest {
		ContractManifest::new("test-contract".to_string())
	}

	#[tokio::test]
	async fn create_contract_deployment_transaction_rejects_invalid_nef_before_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut nef = encodable_test_nef();
		nef.compiler = "x".repeat(65);

		let err = client
			.create_contract_deployment_transaction(nef, named_test_manifest(), vec![])
			.await
			.unwrap_err();
		assert_parse_error(err, "NEF");
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn create_contract_update_transaction_rejects_invalid_nef_before_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut nef = encodable_test_nef();
		nef.compiler = "x".repeat(65);

		let err = client
			.create_contract_update_transaction(H160::zero(), nef, named_test_manifest(), vec![])
			.await
			.unwrap_err();
		assert_parse_error(err, "NEF");
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn send_transaction_rejects_invalid_transaction_before_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut tx = Transaction::<MockProvider>::new();
		// Canonical oracle results are raw bytes, so the old invalid-base64
		// failure mode is gone; an oversized result still fails validation.
		tx.attributes = vec![TransactionAttribute::OracleResponse(OracleResponse::new(
			1,
			OracleResponseCode::Success,
			vec![0_u8; u16::MAX as usize + 1],
		))];

		let err = client.send_transaction(tx).await.unwrap_err();
		assert_parse_error(err, "transaction");
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn find_states_rejects_invalid_start_key_before_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());

		let err = client
			.find_states(H256::zero(), H160::zero(), "01", Some("xyz"), None)
			.await
			.unwrap_err();
		assert_parse_error(err, "start key");
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn invocation_rejects_invalid_raw_signer_sets_without_network_calls() {
		use crate::builder::SignerTrait;
		use crate::config::NeoConstants;
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let valid = TransactionSigner::new(H160::zero(), WitnessScope::NONE).unwrap();
		let mut invalid = valid.clone();
		invalid.scope = WitnessScope::GLOBAL | WitnessScope::CALLED_BY_ENTRY;
		let mut oversized = valid.clone();
		oversized.scope = WitnessScope::CUSTOM_CONTRACTS;
		oversized
			.get_allowed_contracts_mut()
			.resize(NeoConstants::MAX_SIGNER_SUBITEMS as usize + 1, H160::zero());
		let valid = Signer::TransactionSigner(valid);
		for signers in [
			vec![Signer::TransactionSigner(invalid)],
			vec![Signer::TransactionSigner(oversized)],
			vec![valid.clone(), valid],
		] {
			assert!(client.invoke_script_bytes(&[1], &signers).await.is_err());
			assert!(
				client
					.invoke_function(&H160::zero(), "name".into(), vec![], Some(signers))
					.await
					.is_err()
			);
			assert!(provider.take_requests().is_empty());
		}
	}

	#[tokio::test]
	async fn invoke_script_rejects_invalid_signer_before_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());

		let err = client
			.invoke_script("0102".to_string(), vec![invalid_signer()])
			.await
			.unwrap_err();
		assert_illegal_state(err, "Global scope cannot be combined with other scopes");
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn invoke_function_rejects_invalid_signer_before_request() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());

		let err = client
			.invoke_function(
				&H160::zero(),
				"symbol".to_string(),
				vec![],
				Some(vec![invalid_signer()]),
			)
			.await
			.unwrap_err();
		assert_illegal_state(err, "Global scope cannot be combined with other scopes");
		assert!(provider.take_requests().is_empty());
	}

	#[tokio::test]
	async fn create_deployment_and_update_transactions_include_syscall_and_client() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider);
		let nef = encodable_test_nef();
		let manifest = named_test_manifest();

		let deploy_builder = client
			.create_contract_deployment_transaction(nef.clone(), manifest.clone(), vec![])
			.await
			.unwrap();
		assert!(deploy_builder.client.is_some());
		let deploy_script = deploy_builder.script().as_ref().unwrap();
		assert!(deploy_script.windows(6).any(|w| w == b"deploy"));

		let contract_hash = H160::repeat_byte(0x12);
		let update_builder = client
			.create_contract_update_transaction(contract_hash, nef, manifest, vec![])
			.await
			.unwrap();
		assert!(update_builder.client.is_some());
		let update_script = update_builder.script().as_ref().unwrap();
		assert!(update_script.windows(6).any(|w| w == b"update"));
	}

	#[tokio::test]
	async fn submit_block_and_get_nep11_properties_format_wire_params() {
		let provider = MockProvider::new();
		provider.push_result("submitblock", json!(true));
		provider.push_result("getnep11properties", json!({ "name": "Token" }));
		let client = RpcClient::new(provider.clone());

		let submitted = client.submit_block("deadbeef".to_string()).await.unwrap();
		assert!(submitted);

		let contract_hash = H160::repeat_byte(0xab);
		let props = client.get_nep11_properties(contract_hash, "01").await.unwrap();
		assert_eq!(props.get("name").map(String::as_str), Some("Token"));

		let requests = provider.take_requests();
		assert_eq!(requests[0].0, "submitblock");
		assert_eq!(requests[0].1, json!(["3q2+7w=="]));
		assert_eq!(requests[1].0, "getnep11properties");
		assert_eq!(requests[1].1, json!([contract_hash.to_hex(), "01"]));
	}

	#[tokio::test]
	async fn send_transaction_returns_exact_hash_from_node() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let tx = raw_transaction_fixture();
		let expected_hash = tx.tx_id().unwrap();
		let params = json!([tx.try_to_array().unwrap().to_base64()]);
		provider.push_result("getblockcount", json!(50));
		provider.push_result_with_params(
			"sendrawtransaction",
			params.clone(),
			json!({"hash":expected_hash}),
		);
		assert_eq!(client.send_transaction(tx.clone()).await.unwrap(), expected_hash);
		let other = H256::repeat_byte(0xab);
		provider.push_result_with_params("sendrawtransaction", params, json!({"hash":other}));
		let err = client.send_transaction(tx).await.unwrap_err().to_string();
		assert!(
			err.contains(&format!("{expected_hash:#x}")) && err.contains(&format!("{other:#x}")),
			"{err}"
		);
		let methods: Vec<_> = provider.take_requests().into_iter().map(|r| r.0).collect();
		assert_eq!(
			methods,
			["getblockcount", "sendrawtransaction", "getblockcount", "sendrawtransaction"]
		);
	}

	#[tokio::test]
	async fn wire_exact_rpc_methods_decode_real_neo_n3_payloads() {
		assert_eq!(neo3_protocol::ProtocolSettings::default().address_version, 0x35);

		let provider = MockProvider::new();
		provider.push_result(
			"getversion",
			json!({
				"tcpport": 10333,
				"wsport": 10334,
				"nonce": 123456789,
				"useragent": "/Neo:3.7.4/",
				"protocol": {
					"network": 860833102,
					"validatorscount": 7,
					"msperblock": 15000,
					"maxvaliduntilblockincrement": 5760,
					"maxtraceableblocks": 2102400,
					"addressversion": 53,
					"maxtransactionsperblock": 512,
					"memorypoolmaxtransactions": 50000,
					"initialgasdistribution": 5200000000000000_i64,
					"hardforks": [
						{ "name": "HF_Aspidochelone", "blockheight": 1730000 }
					],
					"seedlist": ["seed1.neo.org:10333"],
					"standbycommittee": []
				},
				"rpc": {
					"maxiteratorresultitems": 100,
					"sessionenabled": true
				}
			}),
		);
		provider.push_result("calculatenetworkfee", json!({ "networkfee": "1230610" }));

		let nep17_fixture: serde_json::Value = serde_json::from_str(include_str!(
			"../../../test_resources/responses/getnep17balances_ofDefaultAccount.json"
		))
		.unwrap();
		provider.push_result("getnep17balances", nep17_fixture["result"].clone());

		provider.push_result(
			"getnep17transfers",
			json!({
				"address": "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
				"sent": [{
					"timestamp": 1700000000000_u64,
					"assethash": "0xd2a4cff31913016155e38e474a2c06d08be276cf",
					"transferaddress": "NWcx4EfYdfqn5jNjDz8AHE6hWtWdUGDdmy",
					"amount": "100000000",
					"blockindex": 1200,
					"transfernotifyindex": 0,
					"txhash": "0x0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20"
				}],
				"received": []
			}),
		);
		provider.push_result(
			"getnep11balances",
			json!({
				"address": "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
				"balance": [{
					"assethash": "0x0102030405060708090a0b0c0d0e0f1011121314",
					"name": "NeoNFT",
					"symbol": "NNFT",
					"decimals": "0",
					"tokens": [{
						"tokenid": "010203",
						"amount": "1",
						"lastupdatedblock": 99
					}]
				}]
			}),
		);
		provider.push_result(
			"getnep11transfers",
			json!({
				"address": "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
				"sent": [],
				"received": [{
					"timestamp": 1700000001000_u64,
					"assethash": "0x0102030405060708090a0b0c0d0e0f1011121314",
					"transferaddress": "NWcx4EfYdfqn5jNjDz8AHE6hWtWdUGDdmy",
					"amount": "1",
					"blockindex": 1201,
					"transfernotifyindex": 1,
					"txhash": "0x0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20",
					"tokenid": "010203"
				}]
			}),
		);
		provider.push_result(
			"getnextblockvalidators",
			json!([{
				"publickey": "03b209fd4f53a7170ea4444e0cb0a6bb6a53c2bd016926989cf85f9b0fba17a70c",
				"votes": "1234567890",
				"active": true
			}]),
		);
		provider.push_result(
			"getrawmempool",
			json!({
				"height": 500,
				"verified": ["0x0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20"],
				"unverified": []
			}),
		);
		provider.push_result(
			"validateaddress",
			json!({
				"address": "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
				"isvalid": true
			}),
		);
		provider.push_result(
			"getstateroot",
			json!({
				"version": 0,
				"index": 100,
				"roothash": "0x0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20",
				"witnesses": [{
					"invocation": "AQ==",
					"verification": "Ag=="
				}]
			}),
		);
		provider.push_result(
			"findstates",
			json!({
				"truncated": false,
				"results": [{ "key": "AQ==", "value": "Ag==" }],
				"firstProof": "Aw==",
				"lastProof": "BA=="
			}),
		);
		provider.push_result(
			"findstorage",
			json!({
				"truncated": true,
				"next": 10,
				"results": [{ "key": "AQID", "value": "BAUG" }]
			}),
		);

		let client = RpcClient::new(provider);

		let version = client.get_version().await.unwrap();
		assert_eq!(version.protocol.network, 860833102);
		assert_eq!(version.protocol.hardforks.get("HF_Aspidochelone"), Some(&1730000));

		let fee = client.calculate_network_fee("0102".to_string()).await.unwrap();
		assert_eq!(fee.network_fee, 1230610);

		let user = H160::from_address("NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K").unwrap();
		let nep17 = client.get_nep17_balances(user).await.unwrap();
		assert_eq!(nep17.balances.len(), 2);

		let nep17_tx = client.get_nep17_transfers(user).await.unwrap();
		assert_eq!(nep17_tx.sent.len(), 1);

		let nep11 = client.get_nep11_balances(user).await.unwrap();
		assert_eq!(nep11.balances[0].symbol, "NNFT");
		assert_eq!(nep11.balances[0].tokens[0].token_id, vec![1, 2, 3]);

		let nep11_tx = client.get_nep11_transfers(user).await.unwrap();
		assert_eq!(nep11_tx.received.len(), 1);

		let validators = client.get_next_block_validators().await.unwrap();
		assert_eq!(validators.len(), 1);
		assert!(validators[0].active);

		let mempool = client.get_mem_pool().await.unwrap();
		assert_eq!(mempool.height, 500);
		assert_eq!(mempool.verified.len(), 1);

		let validated =
			client.validate_address("NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K").await.unwrap();
		assert!(validated.is_valid);

		let state_root = client.get_state_root(100).await.unwrap();
		assert_eq!(state_root.index, 100);
		assert!(state_root.witness.is_some());

		let states =
			client.find_states(H256::zero(), H160::zero(), "01", None, None).await.unwrap();
		assert_eq!(states.results, vec![(vec![1], vec![2])]);

		let storage = client.find_storage(H160::zero(), "01", 0).await.unwrap();
		assert!(storage.truncated);
		assert_eq!(storage.next, 10);
		assert_eq!(storage.results[0].key_bytes().unwrap(), vec![1, 2, 3]);
	}

	#[tokio::test]
	async fn pinned_network_cannot_reuse_a_conflicting_cached_version() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut version = crate::neo_clients::node_version_json();
		version["protocol"]["network"] = json!(5);
		provider.push_result("getversion", version);
		assert_eq!(client.network().await.unwrap(), 5);
		let pinned = client.clone().with_expected_network_magic(6);
		assert_parse_error(pinned.network().await.unwrap_err(), "node reported 5");
		assert_eq!(client.network().await.unwrap(), 5);
		assert_eq!(provider.take_requests().len(), 2);
	}

	#[test]
	fn node_version_preserves_gas_and_rejects_ambiguous_hardforks() {
		let mut version = crate::neo_clients::node_version_json();
		version["wsport"] = json!("1234");
		version["protocol"]["initialgasdistribution"] = json!(9_007_199_254_740_993_i64);
		let parsed = decode_node_version(version.clone()).unwrap();
		assert_eq!(parsed.ws_port, Some(1234));
		assert_eq!(parsed.protocol.initial_gas_distribution, 9_007_199_254_740_993);
		let fork = json!({"name":"Huyao","blockheight":123});
		for invalid in [
			json!([fork, fork]),
			json!([null]),
			json!([{"name":"a","blockheight":1.5}]),
			json!({"b":-1}),
		] {
			version["protocol"]["hardforks"] = invalid;
			assert!(decode_node_version(version.clone()).is_err());
		}
	}

	#[test]
	fn node_ports_must_fit_the_wire_range() {
		let mut version = crate::neo_clients::node_version_json();
		for field in ["tcpport", "wsport"] {
			for bad in [json!(-1), json!(65536), json!("65536")] {
				version[field] = bad;
				assert_parse_error(decode_node_version(version.clone()).unwrap_err(), field);
			}
			version[field] = json!(65535);
			decode_node_version(version.clone()).unwrap();
		}
		version["wsport"] = json!(null);
		assert_eq!(decode_node_version(version).unwrap().ws_port, None);
	}

	#[tokio::test]
	async fn peer_validation_checks_each_group() {
		for group in ["unconnected", "connected", "bad"] {
			let provider = MockProvider::new();
			let client = RpcClient::new(provider.clone());
			let mut peers = json!({"unconnected":[],"bad":[],"connected":[]});
			for (address, port) in [(" ", 53), ("::1", -1), ("localhost", 65536)] {
				peers[group] = json!([{"address":address,"port":port}]);
				provider.push_result("getpeers", peers.clone());
				assert!(client.get_peers().await.is_err());
			}
			peers[group] = json!([{"address":"localhost","port":65535}]);
			provider.push_result("getpeers", peers);
			client.get_peers().await.unwrap();
		}
	}

	#[tokio::test]
	async fn node_version_rejects_invalid_protocol_numbers_before_caching() {
		for (field, value) in [
			("network", json!(-1)),
			("network", json!(1.5)),
			("network", json!(4_294_967_296_u64)),
			("msperblock", json!(0)),
			("maxvaliduntilblockincrement", json!(0)),
			("maxvaliduntilblockincrement", json!(2.9)),
			("addressversion", json!(256)),
		] {
			let provider = MockProvider::new();
			let client = RpcClient::new(provider.clone());
			let mut version = crate::neo_clients::node_version_json();
			version["protocol"]["msperblock"] = json!(3000);
			version["protocol"]["maxvaliduntilblockincrement"] = json!(120);
			let mut invalid = version.clone();
			invalid["protocol"][field] = value;
			provider.push_result("getversion", invalid);
			assert_parse_error(client.get_node_version().await.unwrap_err(), field);
			provider.push_result("getversion", version);
			assert_eq!(
				client.get_node_version().await.unwrap().protocol.milliseconds_per_block,
				3000
			);
		}
	}

	#[tokio::test]
	async fn block_height_uses_one_count_request_and_rejects_an_empty_chain() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		for count in [1, 42, u32::MAX] {
			provider.push_result("getblockcount", json!(count));
			assert_eq!(client.get_block_height().await.unwrap(), count - 1);
			provider.assert_request("getblockcount", json!([])).unwrap();
			assert!(provider.take_requests().is_empty());
		}
		provider.push_result("getblockcount", json!(0));
		assert_parse_error(client.get_block_height().await.unwrap_err(), "zero block count");
	}

	#[tokio::test]
	async fn node_version_cache_shares_timing_and_respects_the_polling_override() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let mut version = crate::neo_clients::node_version_json();
		version["protocol"]["msperblock"] = json!(3000);
		version["protocol"]["maxvaliduntilblockincrement"] = json!(123);
		provider.push_result("getversion", version);
		let clone = client.clone().interval(Duration::from_millis(25));
		let (first, second) = tokio::join!(client.get_node_version(), clone.get_node_version());
		first.unwrap();
		second.unwrap();
		assert_eq!(provider.take_requests().len(), 1);
		assert_eq!(client.block_interval(), 3000);
		assert_eq!(client.max_valid_until_block_increment(), 123);
		assert_eq!(clone.block_interval(), 3000);
		assert_eq!(clone.polling_interval(), 25);
		assert_eq!(client.polling_interval(), 3000);
	}

	#[tokio::test]
	async fn node_info_checks_extensions_network_and_cache_independently() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone()).with_expected_network_magic(4567);
		let mut version = crate::neo_clients::node_version_json();
		version["protocol"]["network"] = json!(4567);
		version["application"] =
			json!({"saveinvocations":true,"removeuntraceableblocks":false,"future":7});
		provider.push_result("getversion", version.clone());
		let info = client.get_node_info().await.unwrap();
		assert_eq!(info.version.protocol.network, 4567);
		let flags = info.application.unwrap();
		assert_eq!(flags.save_invocations, Some(true));
		assert_eq!(flags.keep_only_latest_state, None);
		assert_eq!(flags.remove_untraceable_blocks, Some(false));
		provider.assert_request("getversion", json!([])).unwrap();
		assert!(client.node_version.get().is_none());
		for invalid in [json!([]), json!(false), json!({"saveinvocations":"false"})] {
			version["application"] = invalid;
			provider.push_result("getversion", version.clone());
			assert!(matches!(client.get_node_info().await, Err(ProviderError::ParseError(_))));
			assert!(client.get_version().await.is_ok());
		}
		version["application"] = json!(null);
		provider.push_result("getversion", version.clone());
		assert!(client.get_node_info().await.unwrap().application.is_none());
		version["protocol"]["network"] = json!(123);
		provider.push_result("getversion", version);
		assert!(matches!(client.get_node_info().await, Err(ProviderError::ParseError(_))));
	}

	#[tokio::test]
	async fn get_version_accepts_legacy_hardforks_map_and_numeric_fee() {
		let provider = MockProvider::new();
		provider.push_result(
			"getversion",
			json!({
				"tcpport": 10333,
				"nonce": 1,
				"useragent": "/Neo:3.5.0/",
				"protocol": {
					"network": 5195086,
					"validatorscount": 1,
					"msperblock": 1000,
					"maxvaliduntilblockincrement": 5760,
					"maxtraceableblocks": 2102400,
					"addressversion": 53,
					"maxtransactionsperblock": 512,
					"memorypoolmaxtransactions": 50000,
					"initialgasdistribution": 5200000000000000_i64,
					"hardforks": { "HF_Aspidochelone": 0 },
					"seedlist": [],
					"standbycommittee": []
				}
			}),
		);
		provider.push_result("calculatenetworkfee", json!({ "networkfee": 1230610 }));
		let client = RpcClient::new(provider);

		let version = client.get_version().await.unwrap();
		assert_eq!(version.protocol.hardforks.get("HF_Aspidochelone"), Some(&0));

		let fee = client.calculate_network_fee("0102".to_string()).await.unwrap();
		assert_eq!(fee.network_fee, 1230610);
	}
}
