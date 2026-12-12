use super::RpcClient;
use crate::{
	neo_clients::{JsonRpcProvider, ProviderError},
	neo_config::NeoConstants,
	neo_protocol::{WireBlock, WireHeader},
	neo_types::h256_from_uint256,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use neo3_codec::{BinaryWriter, MemoryReader, Serializable};
use primitive_types::H256;

/// Identify an N3 block by its zero-based index or its RPC display hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockId {
	/// Genesis is index zero.
	Index(u32),
	/// The hash in RPC display order.
	Hash(H256),
}

impl serde::Serialize for BlockId {
	fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		match self {
			Self::Index(index) => serializer.serialize_u32(*index),
			Self::Hash(hash) => serializer.serialize_str(&hex::encode(hash)),
		}
	}
}

impl From<u32> for BlockId {
	fn from(value: u32) -> Self {
		Self::Index(value)
	}
}

impl From<H256> for BlockId {
	fn from(value: H256) -> Self {
		Self::Hash(value)
	}
}

impl std::fmt::Display for BlockId {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Index(index) => write!(f, "{index}"),
			Self::Hash(hash) => write!(f, "{hash:#x}"),
		}
	}
}

impl std::str::FromStr for BlockId {
	type Err = ProviderError;

	/// Parse a decimal index or a 64-digit block hash.
	/// Hashes accept either case and an optional `0x` or `0X` prefix.
	fn from_str(text: &str) -> Result<Self, Self::Err> {
		if let Some(hash) = crate::neo_protocol::parse_rpc_hash(text) {
			return Ok(Self::Hash(hash));
		}
		if text.len() <= 10
			&& text.bytes().all(|b| b.is_ascii_digit())
			&& let Ok(index) = text.parse()
		{
			return Ok(Self::Index(index));
		}
		Err(ProviderError::ParseError(
			"Expected a decimal block index or a 32-byte block hash".into(),
		))
	}
}

impl BlockId {
	pub(crate) fn validate_raw(
		self,
		encoded: &str,
		header_only: bool,
	) -> Result<(), ProviderError> {
		if header_only {
			decode::<WireHeader>(encoded, self)?;
		} else {
			decode::<WireBlock>(encoded, self)?;
		}
		Ok(())
	}

	pub(crate) fn check(self, index: u32, hash: H256) -> Result<(), ProviderError> {
		match self {
			Self::Index(expected) if index != expected => Err(ProviderError::ParseError(format!(
				"Requested block {expected}, received block {index}"
			))),
			Self::Hash(expected) if hash != expected => Err(ProviderError::ParseError(format!(
				"Requested block hash {expected:#x}, received {hash:#x}"
			))),
			_ => Ok(()),
		}
	}
}

trait Payload: Serializable {
	const METHOD: &'static str;
	fn header(&mut self) -> &mut WireHeader;
}

impl Payload for WireBlock {
	const METHOD: &'static str = "getblock";
	fn header(&mut self) -> &mut WireHeader {
		&mut self.header
	}
}

impl Payload for WireHeader {
	const METHOD: &'static str = "getblockheader";
	fn header(&mut self) -> &mut WireHeader {
		self
	}
}

struct Verified<T> {
	encoded: String,
	bytes: Vec<u8>,
	payload: T,
}

fn decode<T: Payload>(encoded: &str, id: BlockId) -> Result<(Vec<u8>, T), ProviderError> {
	let method = T::METHOD;
	if encoded.len() > NeoConstants::max_rpc_message_size() {
		return Err(ProviderError::ParseError(format!(
			"{method} exceeds the RPC message size limit"
		)));
	}
	let bytes = STANDARD
		.decode(encoded)
		.map_err(|err| ProviderError::ParseError(format!("Invalid Base64 from {method}: {err}")))?;
	let invalid = |err| ProviderError::ParseError(format!("Invalid {method} payload: {err}"));
	let mut reader = MemoryReader::new(&bytes);
	// The canonical block decoder also checks duplicate transaction IDs
	// and the transaction Merkle root. Header-only reads never fetch a body.
	let mut payload = T::deserialize(&mut reader).map_err(invalid)?;
	if reader.remaining() != 0 {
		return Err(ProviderError::ParseError(format!("Unexpected bytes after {method} payload")));
	}

	let header = payload.header();
	let hash = header.try_hash().map_err(invalid)?;
	id.check(header.index(), h256_from_uint256(&hash))?;

	// The wire reader accepts non-minimal lengths. A round trip also
	// detects differences in witness bytes, which the ID does not cover.
	let mut writer = BinaryWriter::with_capacity(bytes.len());
	payload.serialize(&mut writer).map_err(invalid)?;
	if writer.as_bytes() != bytes {
		return Err(ProviderError::ParseError(format!("Non-canonical {method} encoding")));
	}
	Ok((bytes, payload))
}

impl<P: JsonRpcProvider> RpcClient<P> {
	pub(super) async fn request_block<
		T: serde::de::DeserializeOwned + std::fmt::Debug + serde::Serialize + Send,
	>(
		&self,
		method: &str,
		id: BlockId,
		verbosity: u32,
	) -> Result<T, ProviderError> {
		self.request(method, (id, verbosity)).await
	}

	async fn read_raw<T: Payload>(&self, id: BlockId) -> Result<Verified<T>, ProviderError> {
		let encoded: String = self.request_block(T::METHOD, id, 0).await?;
		let (bytes, payload) = decode(&encoded, id)?;
		Ok(Verified { encoded, bytes, payload })
	}

	pub(super) async fn raw_block_base64(&self, id: BlockId) -> Result<String, ProviderError> {
		Ok(self.read_raw::<WireBlock>(id).await?.encoded)
	}

	pub(super) async fn raw_header_base64(&self, id: BlockId) -> Result<String, ProviderError> {
		Ok(self.read_raw::<WireHeader>(id).await?.encoded)
	}

	/// Retrieve one complete N3 block as canonical wire bytes.
	/// Accepts an index (`u32`) or display hash (`H256`). See [`Self::get_decoded_block`]
	/// for the checks performed and their limits.
	pub async fn get_block_bytes(&self, id: impl Into<BlockId>) -> Result<Vec<u8>, ProviderError> {
		Ok(self.read_raw::<WireBlock>(id.into()).await?.bytes)
	}

	/// Retrieve the exact serialized header including its witness, without the block body.
	/// Checks the encoding and the requested index or display hash.
	pub async fn get_block_header_bytes(
		&self,
		id: impl Into<BlockId>,
	) -> Result<Vec<u8>, ProviderError> {
		Ok(self.read_raw::<WireHeader>(id.into()).await?.bytes)
	}

	/// Decode a complete N3 block by index or display hash with one `getblock` call.
	///
	/// Checks canonical encoding, the requested identifier, unique transaction IDs
	/// and the Merkle root. This does not verify signatures, consensus or chain
	/// membership. A lookup by index alone does not pin a particular block hash.
	///
	/// ```no_run
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	///
	/// async fn inspect(client: &RpcClient<HttpProvider>) -> Result<(), Box<dyn std::error::Error>> {
	///     let height = client.get_block_height().await?;
	///     let block = client.get_decoded_block(height).await?;
	///     println!("Block {} contains {} transactions", block.index(), block.transactions.len());
	///     Ok(())
	/// }
	/// ```
	pub async fn get_decoded_block(
		&self,
		id: impl Into<BlockId>,
	) -> Result<WireBlock, ProviderError> {
		Ok(self.read_raw::<WireBlock>(id.into()).await?.payload)
	}

	/// Decode a single N3 block header by index or display hash.
	///
	/// Checks canonical encoding and the requested ID. A header alone cannot
	/// establish that a particular transaction was included.
	pub async fn get_decoded_block_header(
		&self,
		id: impl Into<BlockId>,
	) -> Result<WireHeader, ProviderError> {
		Ok(self.read_raw::<WireHeader>(id.into()).await?.payload)
	}
}

#[cfg(test)]
mod tests {
	use crate::neo_clients::{APITrait, BlockId, MockProvider, ProviderError, RpcClient};
	use base64::{Engine as _, engine::general_purpose::STANDARD};
	use primitive_types::H256;
	use serde_json::json;

	// MainNet getblock/getblockheader (verbosity 0), with the display-order
	// hash from getblockhash. The block starts with the exact header bytes.
	#[derive(serde::Deserialize)]
	struct Sample {
		index: u32,
		hash: H256,
		header_size: usize,
		block: String,
	}

	impl Sample {
		fn bytes(&self) -> Vec<u8> {
			STANDARD.decode(&self.block).unwrap()
		}
		fn header(&self) -> String {
			STANDARD.encode(&self.bytes()[..self.header_size])
		}
	}

	fn samples() -> [Sample; 2] {
		serde_json::from_str(include_str!("../../../tests/fixtures/n3_raw_blocks.json")).unwrap()
	}

	#[test]
	fn block_id_disambiguates_indexes_and_numeric_hashes() {
		assert_eq!("0".parse::<BlockId>().unwrap(), BlockId::Index(0));
		for id in [BlockId::Hash(H256::repeat_byte(0xab)), BlockId::Index(42)] {
			assert_eq!(id.to_string().to_uppercase().parse::<BlockId>().unwrap(), id);
		}
		assert_eq!("4294967295".parse::<BlockId>().unwrap(), BlockId::Index(u32::MAX));
		for prefix in ["", "0x", "0X"] {
			assert_eq!(
				format!("{prefix}{}", "0".repeat(64)).parse::<BlockId>().unwrap(),
				BlockId::Hash(H256::zero())
			);
		}
		for invalid in [
			"",
			"4294967296",
			"0x12",
			" 0",
			"-1",
			"+1",
			&"f".repeat(63),
			&"x".repeat(64),
			&format!("0X0x{}", "00".repeat(32)),
		] {
			assert!(invalid.parse::<BlockId>().is_err());
		}
	}

	#[tokio::test]
	async fn raw_block_byte_and_decoded_apis_issue_one_request_each() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		for sample in samples() {
			let bytes = sample.bytes();
			provider.push_result("getblock", json!(sample.block));
			provider.push_result("getblockheader", json!(sample.header()));
			assert_eq!(client.get_block_bytes(sample.hash).await.unwrap(), bytes);
			provider
				.assert_request("getblock", json!([hex::encode(sample.hash), 0]))
				.unwrap();
			assert_eq!(
				client.get_block_header_bytes(sample.index).await.unwrap(),
				&bytes[..sample.header_size]
			);
			provider.assert_request("getblockheader", [sample.index, 0]).unwrap();
			let block = client.get_decoded_block(sample.index).await.unwrap();
			provider.assert_request("getblock", [sample.index, 0]).unwrap();
			let mut header = client.get_decoded_block_header(sample.hash).await.unwrap();
			provider
				.assert_request("getblockheader", json!([hex::encode(sample.hash), 0]))
				.unwrap();
			assert!(provider.take_requests().is_empty());
			assert_eq!(header.index(), sample.index);
			assert_eq!(
				crate::neo_types::h256_from_uint256(&header.try_hash().unwrap()),
				sample.hash
			);
			assert_eq!(block.index(), sample.index);
			assert!(block.verify_merkle_root());
			assert_eq!(block.transactions.len(), usize::from(sample.index != 0));
			if let Some(tx) = block.transactions.first() {
				assert_eq!(&tx.try_hash().unwrap(), header.merkle_root());
			}
		}
	}

	#[tokio::test]
	async fn raw_block_rejects_non_minimal_lengths_and_duplicate_transactions() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let [genesis, sample] = samples();
		let mut header = genesis.bytes()[..genesis.header_size].to_vec();
		// Encode the one-witness count with a three-byte VarInt.
		header.splice(109..110, [0xfd, 1, 0]);
		provider.push_result("getblockheader", json!(STANDARD.encode(header)));
		assert!(client.get_raw_block_header(genesis.hash).await.is_err());
		let mut bytes = genesis.bytes();
		bytes.splice(genesis.header_size.., [0xfd, 0, 0]);
		provider.push_result("getblock", json!(STANDARD.encode(bytes)));
		assert!(client.get_raw_block_by_index(0).await.is_err());
		let mut bytes = sample.bytes();
		bytes[sample.header_size] = 2;
		bytes.extend_from_within(sample.header_size + 1..);
		provider.push_result("getblock", json!(STANDARD.encode(bytes)));
		let err = client.get_block_bytes(sample.hash).await.unwrap_err();
		assert!(err.to_string().contains("Duplicate"), "{err}");
	}

	#[tokio::test]
	async fn raw_block_and_header_require_the_requested_identity() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		for sample in samples() {
			let header = sample.header();
			provider.push_result("getblock", json!(sample.block));
			provider.push_result("getblockheader", json!(header));
			assert_eq!(client.get_raw_block(sample.hash).await.unwrap(), sample.block);
			assert_eq!(client.get_raw_block_by_index(sample.index).await.unwrap(), sample.block);
			assert_eq!(client.get_raw_block_header(sample.hash).await.unwrap(), header);
			assert_eq!(client.get_raw_block_header_by_index(sample.index).await.unwrap(), header);
			for result in [
				client.get_raw_block(H256::zero()).await,
				client.get_raw_block_by_index(sample.index + 1).await,
				client.get_raw_block_header(H256::zero()).await,
				client.get_raw_block_header_by_index(sample.index + 1).await,
			] {
				assert!(
					matches!(result, Err(ProviderError::ParseError(_))),
					"accepted a different block"
				);
			}
		}
	}

	#[tokio::test]
	async fn raw_block_rejects_invalid_base64_wrong_payload_types_and_trailing_data() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let [sample, _] = samples();
		let mut extra = sample.bytes();
		extra.push(0);
		for invalid in ["!".to_string(), String::new(), sample.header(), STANDARD.encode(extra)] {
			provider.push_result("getblock", json!(invalid));
			assert!(client.get_raw_block_by_index(0).await.is_err());
		}
		provider.push_result("getblockheader", json!(sample.block));
		assert!(client.get_raw_block_header_by_index(0).await.is_err());
	}

	#[tokio::test]
	async fn raw_block_rejects_an_inconsistent_transaction_list() {
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let [_, sample] = samples();
		let mut bytes = sample.bytes();
		bytes.truncate(sample.header_size);
		bytes.push(0);
		provider.push_result("getblock", json!(STANDARD.encode(bytes)));
		assert!(client.get_raw_block(sample.hash).await.is_err());
	}
}
