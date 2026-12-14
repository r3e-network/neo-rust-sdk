use super::super::BlockId;
use super::RpcClient;
use crate::neo_clients::token_response::TokenResponse;
use primitive_types::{H160, H256};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_with::{DisplayFromStr, PickFirst, serde_as};
use std::{fmt::Debug, sync::Arc, time::Duration};
use tracing::trace;
use tracing_futures::Instrument;

use crate::{
	neo_builder::{
		BuilderError, ScriptBuilder, ScriptBuilderExt, TransactionBuilder, TransactionSigner,
	},
	neo_clients::{APITrait, JsonRpcProvider, ProviderError},
};

use crate::{
	Address, ContractManifest, ContractParameter, InvocationResult, NefFile, NefFileExt, StackItem,
	builder::{Signer, Transaction},
	neo_protocol::*,
	neo_types::ScriptHashExtension,
	prelude::{Base64Encode, TryBase64Encode},
};

pub(super) const NO_PARAMS: [serde_json::Value; 0] = [];

pub(crate) fn check_peers(peers: &Peers) -> Result<(), ProviderError> {
	for peer in peers.connected.iter().chain(&peers.unconnected).chain(&peers.bad) {
		if peer.address.trim().is_empty() || u16::try_from(peer.port).is_err() {
			return Err(ProviderError::ParseError("Invalid getpeers address or port".into()));
		}
	}
	Ok(())
}

pub(super) struct VerifiedTransaction {
	pub(super) encoded: String,
	pub(super) bytes: Vec<u8>,
	pub(super) canonical: neo3_protocol::payloads::Transaction,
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

pub(in crate::neo_clients::rpc) fn encode_hex_parameter_as_base64(
	value: &str,
	field_name: &str,
) -> Result<String, ProviderError> {
	value
		.try_to_base64()
		.map_err(|err| ProviderError::ParseError(format!("Invalid {field_name}: {err}")))
}

pub(super) fn provider_error_from_builder(err: BuilderError) -> ProviderError {
	match err {
		BuilderError::ProviderError(err) => err,
		other => ProviderError::IllegalState(other.to_string()),
	}
}

pub(super) fn validate_invocation_params(
	params: &[ContractParameter],
) -> Result<(), ProviderError> {
	for (index, param) in params.iter().enumerate() {
		crate::neo_types::validate_rpc_parameter(param, 0)
			.map_err(|err| ProviderError::ParseError(format!("params[{index}] {err}")))?;
	}
	Ok(())
}

pub(super) fn try_transaction_signers(
	signers: &[Signer],
) -> Result<Vec<TransactionSigner>, ProviderError> {
	Signer::validate_identities(signers)
		.map_err(|err| ProviderError::IllegalState(err.to_string()))?;
	signers
		.iter()
		.map(Signer::try_to_transaction_signer)
		.collect::<Result<Vec<_>, _>>()
		.map_err(provider_error_from_builder)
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
		let mut raw: serde_json::Value = self.request("getversion", NO_PARAMS).await?;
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

	pub(super) fn checked_version(
		&self,
		raw: serde_json::Value,
	) -> Result<NeoVersion, ProviderError> {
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

	pub(super) async fn request_invocation<T: Debug + Serialize + Send + Sync>(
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

	pub(super) async fn fetch_block(
		&self,
		lookup: BlockId,
		full: bool,
	) -> Result<NeoBlock, ProviderError> {
		let method = if full { "getblock" } else { "getblockheader" };
		let block: NeoBlock = self.request_block(method, lookup, 1).await?;
		Self::checked_block(lookup, full, block)
	}

	pub(in crate::neo_clients::rpc) fn checked_block(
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

	pub(in crate::neo_clients::rpc) async fn request_trace(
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

	pub(super) async fn read_transaction(
		&self,
		hash: H256,
	) -> Result<VerifiedTransaction, ProviderError> {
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

	pub(super) async fn submit_encoded_transaction(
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

	pub(super) async fn request_network_fee(
		&self,
		encoded: String,
	) -> Result<NeoNetworkFee, ProviderError> {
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

	pub(super) async fn request_nep11_properties(
		&self,
		script_hash: H160,
		token_id_hex: String,
	) -> Result<Nep11Properties, ProviderError> {
		self.request("getnep11properties", (script_hash.to_hex(), token_id_hex)).await
	}

	pub(super) async fn request_token_response<R: TokenResponse>(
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

	pub(super) fn build_contract_script_tx(
		&self,
		contract_hash: &H160,
		method: &str,
		params: &[ContractParameter],
		signers: Vec<Signer>,
		action_label: &str,
	) -> Result<TransactionBuilder<'_, P>, ProviderError> {
		let mut script_builder = ScriptBuilder::new();
		script_builder.contract_call(contract_hash, method, params, None).map_err(|e| {
			ProviderError::ParseError(format!("Failed to create {action_label}: {e}"))
		})?;
		TransactionBuilder::with_client(self)
			.extend_script(script_builder.to_bytes())
			.set_signers(signers)
			.map_err(|e| ProviderError::IllegalState(e.to_string()))
	}

	pub(super) fn build_contract_deploy_or_update(
		&self,
		contract_hash: &H160,
		method: &str,
		nef: NefFile,
		manifest: ContractManifest,
		signers: Vec<Signer>,
		action_label: &str,
	) -> Result<TransactionBuilder<'_, P>, ProviderError> {
		let nef_bytes = nef
			.try_to_array()
			.map_err(|e| ProviderError::ParseError(format!("Failed to serialize NEF: {}", e)))?;
		let manifest_json = serde_json::to_string(&manifest).map_err(|e| {
			ProviderError::ParseError(format!("Failed to serialize manifest: {}", e))
		})?;
		self.build_contract_script_tx(
			contract_hash,
			method,
			&[
				ContractParameter::byte_array(nef_bytes),
				ContractParameter::byte_array(manifest_json.into_bytes()),
			],
			signers,
			action_label,
		)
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
