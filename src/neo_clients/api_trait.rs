use std::{collections::HashMap, error::Error, fmt::Debug};

use crate::{
	ContractManifest, ContractParameter, ContractState, InvocationResult, NativeContractState,
	NefFile, StackItem,
	builder::{Signer, Transaction, TransactionBuilder, TransactionSendToken},
	config::neo_config_lock,
	neo_clients::{JsonRpcProvider, ProviderError, RpcClient},
	neo_protocol::{
		ApplicationLog, FindStorageResult, MemPoolDetails, NeoAddress, NeoBlock, NeoNetworkFee,
		NeoVersion, Nep11Balances, Nep11Transfers, Nep17Balances, Nep17Transfers, Peers, Plugin,
		RTransaction, RawTransaction, StateHeight, StateRoot, States, SubmitBlock, UnclaimedGas,
		ValidateAddress, Validator, WalletBalance,
	},
};
use async_trait::async_trait;
use auto_impl::auto_impl;
use primitive_types::{H160, H256};

#[async_trait]
#[auto_impl(&, Box, Arc)]
pub trait APITrait: Sync + Send + Debug {
	/// Error type returned by most operations
	type Error: Error + Send + Sync + 'static;

	/// The JSON-RPC client type at the bottom of the stack
	type Provider: JsonRpcProvider;

	/// Returns the JSON-RPC client used to communicate with the Neo node.
	///
	/// Returns the underlying [`RpcClient`] for this provider.
	fn rpc_client(&self) -> &RpcClient<Self::Provider>;

	/// Returns the network magic number of the connected Neo network.
	///
	/// A pinned RPC client checks the node against its expected magic.
	/// An unpinned client uses the global offline override when configured
	/// and otherwise reads the node version.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the network cannot be determined.
	async fn network(&self) -> Result<u32, ProviderError>;

	/// Returns the NNS resolver address.
	fn nns_resolver(&self) -> H160 {
		neo_config_lock().nns_resolver
	}

	/// Returns the cached node block interval in milliseconds. Before the first
	/// successful node lookup the local configuration supplies the fallback.
	fn block_interval(&self) -> u32 {
		neo_config_lock().milliseconds_per_block
	}

	/// Returns the configured polling interval in milliseconds, or the block
	/// interval when no polling override has been set.
	fn polling_interval(&self) -> u32 {
		neo_config_lock().milliseconds_per_block
	}

	/// Returns the cached node limit for transaction validity. Without a node
	/// snapshot the local block interval supplies an offline fallback.
	fn max_valid_until_block_increment(&self) -> u32 {
		neo_config_lock().get_max_valid_until_block_increment()
	}

	// Blockchain methods
	/// Gets the hash of the best (most recent) block in the chain.
	///
	/// Returns the block hash from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_best_block_hash(&self) -> Result<H256, Self::Error>;

	/// Gets the hash of the block at the specified index.
	///
	/// Returns the block hash from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the index is invalid.
	async fn get_block_hash(&self, block_index: u32) -> Result<H256, Self::Error>;

	/// Gets the block identified by the given block hash.
	///
	/// Returns the block from the node, optionally including full transaction objects.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the block is not found.
	async fn get_block(&self, block_hash: H256, full_tx: bool) -> Result<NeoBlock, Self::Error>;

	/// Gets the serialized raw block identified by the given block hash.
	///
	/// Returns the Base64 wire payload. The RPC client checks canonical encoding,
	/// block identity, duplicate transaction IDs and the Merkle root.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the block is not found.
	async fn get_raw_block(&self, block_hash: H256) -> Result<String, Self::Error>;

	// Node methods
	/// Gets the number of block headers in the chain.
	///
	/// Returns the block header count from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_block_header_count(&self) -> Result<u32, Self::Error>;

	/// Gets the total number of blocks, including genesis.
	///
	/// The latest block has index `count - 1` for a nonempty chain.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_block_count(&self) -> Result<u32, Self::Error>;

	/// Gets the block header identified by the given block hash.
	///
	/// Returns the block header from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the block is not found.
	async fn get_block_header(&self, block_hash: H256) -> Result<NeoBlock, Self::Error>;

	/// Gets the block header at the specified block index.
	///
	/// Returns the block header from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the index is invalid.
	async fn get_block_header_by_index(&self, index: u32) -> Result<NeoBlock, Self::Error>;

	/// Gets the serialized raw block header identified by the given block hash.
	///
	/// Returns the Base64 wire header, including its witness. The RPC client
	/// checks canonical encoding and identity without requesting the block body.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the block is not found.
	async fn get_raw_block_header(&self, block_hash: H256) -> Result<String, Self::Error>;

	/// Gets the serialized raw block header at the specified block index.
	///
	/// Returns the Base64 wire header, including its witness. The RPC client
	/// checks canonical encoding and identity without requesting the block body.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the index is invalid.
	async fn get_raw_block_header_by_index(&self, index: u32) -> Result<String, Self::Error>;

	// Utility methods

	/// Gets the list of native contracts deployed on the network.
	///
	/// Returns the native contract states from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_native_contracts(&self) -> Result<Vec<NativeContractState>, Self::Error>;

	// Wallet methods

	/// Gets the state of the contract with the given script hash.
	///
	/// Returns the contract state from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the contract is not found.
	async fn get_contract_state(&self, hash: H160) -> Result<ContractState, Self::Error>;

	/// Gets the state of the contract with the given numeric id.
	///
	/// Returns the contract state from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the contract is not found.
	async fn get_contract_state_by_id(&self, id: i64) -> Result<ContractState, Self::Error>;

	/// Gets the state of the native contract with the given name.
	///
	/// Returns the native contract state from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the native contract is not found.
	async fn get_native_contract_state(&self, name: &str) -> Result<ContractState, Self::Error>;

	/// Gets the details of the current memory pool.
	///
	/// Returns the mempool details from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_mem_pool(&self) -> Result<MemPoolDetails, Self::Error>;

	/// Gets the hashes of the confirmed transactions in the memory pool.
	///
	/// Returns the raw mempool transaction hashes from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_raw_mem_pool(&self) -> Result<Vec<H256>, Self::Error>;

	// Application logs

	/// Gets the transaction identified by the given transaction hash.
	///
	/// Returns the transaction from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the transaction is not found.
	async fn get_transaction(&self, hash: H256) -> Result<RTransaction, Self::Error>;

	// State service

	/// Gets the serialized raw transaction identified by the given transaction hash.
	///
	/// Returns Base64 wire data. `RpcClient` verifies the encoding and requested
	/// transaction ID before returning it. The ID does not cover witnesses.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the transaction is not found.
	async fn get_raw_transaction(&self, tx_hash: H256) -> Result<String, Self::Error>;

	/// Gets the value stored at the given key in the contract's storage.
	///
	/// Supply a hexadecimal key. The returned string is Base64. For binary input
	/// and output use `RpcClient::get_storage_bytes`.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the key is invalid.
	async fn get_storage(&self, contract_hash: H160, key: &str) -> Result<String, Self::Error>;

	/// Finds storage entries of a contract matching the given prefix, starting at the given index.
	///
	/// Returns one page. Continue with `next` only when `truncated` is true,
	/// or use the corresponding `RpcClient` storage cursor to advance automatically.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the prefix is invalid.
	async fn find_storage(
		&self,
		contract_hash: H160,
		prefix_hex_string: &str,
		start_index: u64,
	) -> Result<FindStorageResult, ProviderError>;

	/// Finds storage entries of a contract (by id) matching the given prefix, starting at the given index.
	///
	/// Returns one page. Continue with `next` only when `truncated` is true,
	/// or use the corresponding `RpcClient` storage cursor to advance automatically.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the prefix is invalid.
	async fn find_storage_with_id(
		&self,
		contract_id: i64,
		prefix_hex_string: &str,
		start_index: u64,
	) -> Result<FindStorageResult, ProviderError>;

	// Blockchain methods

	/// Gets the block height at which the given transaction was included.
	///
	/// Returns the transaction height from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the transaction is not found.
	async fn get_transaction_height(&self, tx_hash: H256) -> Result<u32, Self::Error>;

	/// Gets the public keys of the validators for the next block.
	///
	/// Returns the next block validators from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_next_block_validators(&self) -> Result<Vec<Validator>, Self::Error>;

	/// Gets the public keys of the current committee members.
	///
	/// Returns the committee public keys from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_committee(&self) -> Result<Vec<String>, Self::Error>;

	/// Gets the number of peers currently connected to the node.
	///
	/// Returns the connection count from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_connection_count(&self) -> Result<u32, Self::Error>;

	/// Gets the list of peers the node is connected or disconnected from.
	///
	/// Returns the peer list from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_peers(&self) -> Result<Peers, Self::Error>;

	// Smart contract method
	/// Gets the version information of the connected node.
	///
	/// Returns the node version from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_version(&self) -> Result<NeoVersion, Self::Error>;

	/// Broadcasts a raw transaction (hex-encoded) to the network.
	///
	/// RpcClient checks an explicit network pin. The node is responsible for
	/// validating the raw payload. For local standard signature checks and
	/// transaction ID comparison, use [Self::send_transaction].
	///
	/// # Errors
	///
	/// Returns a [ProviderError] if the request fails or the transaction is invalid.
	async fn send_raw_transaction(&self, hex: String) -> Result<RawTransaction, Self::Error>;

	/// Sends a transaction to the network.
	///
	/// RpcClient checks the current height with `getblockcount` before
	/// sending. It checks the upper validity limit when the node version
	/// is known. High-priority transactions require a current committee
	/// lookup. Nonstandard scripts still require execution by the node.
	///
	/// # Arguments
	///
	/// * `tx` - The transaction to send
	///
	/// # Returns
	///
	/// The transaction ID computed from the unsigned bytes. A different
	/// ID in the node response produces [`ProviderError::BroadcastHashMismatch`].
	/// Check the expected ID before resubmitting.
	async fn send_transaction<'a>(
		&self,
		tx: Transaction<'a, Self::Provider>,
	) -> Result<H256, Self::Error>;

	/// Submits a new block to the network.
	///
	/// Returns the submission result from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the block is invalid.
	async fn submit_block(&self, hex: String) -> Result<SubmitBlock, Self::Error>;

	// Blockchain methods
	/// Invokes a smart contract function with the given parameters.
	///
	/// Returns the invocation result from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the function call is invalid.
	async fn invoke_function(
		&self,
		contract_hash: &H160,
		method: String,
		params: Vec<ContractParameter>,
		signers: Option<Vec<Signer>>,
	) -> Result<InvocationResult, Self::Error>;

	/// Invokes a script with the given signers.
	///
	/// Returns the invocation result from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the script is invalid.
	async fn invoke_script(
		&self,
		hex: String,
		signers: Vec<Signer>,
	) -> Result<InvocationResult, Self::Error>;

	/// Invoke a binary script with borrowed signers.
	///
	/// Custom providers can reuse their hexadecimal implementation. The built-in
	/// RPC client encodes bytes directly for the node.
	async fn invoke_script_bytes(
		&self,
		script: &[u8],
		signers: &[Signer],
	) -> Result<InvocationResult, Self::Error> {
		self.invoke_script(hex::encode(script), signers.to_vec()).await
	}

	// More smart contract methods

	/// Gets the amount of unclaimed GAS for the account with the given script hash.
	///
	/// Returns the unclaimed GAS from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_unclaimed_gas(&self, hash: H160) -> Result<UnclaimedGas, Self::Error>;

	/// Gets the list of plugins loaded by the node.
	///
	/// Returns the plugins from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn list_plugins(&self) -> Result<Vec<Plugin>, Self::Error>;

	/// Validates whether the given address is a valid Neo address.
	///
	/// Returns the validation result from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn validate_address(&self, address: &str) -> Result<ValidateAddress, Self::Error>;

	// Wallet methods
	/// Closes the currently open wallet on the node.
	///
	/// Returns whether the wallet was closed from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn close_wallet(&self) -> Result<bool, Self::Error>;

	/// Exports the private key of the account with the given script hash.
	///
	/// Returns the private key string from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the account is not found.
	async fn dump_priv_key(&self, script_hash: H160) -> Result<String, Self::Error>;

	/// Gets the wallet balance of the given token.
	///
	/// Returns the wallet balance from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_wallet_balance(&self, token_hash: H160) -> Result<WalletBalance, Self::Error>;

	/// Creates and returns a new address in the open wallet.
	///
	/// Returns the new address from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn get_new_address(&self) -> Result<String, Self::Error>;

	/// Gets the amount of unclaimed GAS in the open wallet.
	///
	/// Returns the unclaimed GAS string from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn get_wallet_unclaimed_gas(&self) -> Result<String, Self::Error>;

	/// Gets the current block height of the open wallet.
	///
	/// Returns the wallet height from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn get_wallet_height(&self) -> Result<u32, Self::Error>;

	/// Imports a private key into the open wallet.
	///
	/// Returns the imported account address from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn import_priv_key(&self, priv_key: String) -> Result<NeoAddress, Self::Error>;

	/// Calculates the network fee for the given serialized transaction.
	///
	/// Returns the network fee from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the transaction is invalid.
	async fn calculate_network_fee(&self, hex: String) -> Result<NeoNetworkFee, Self::Error>;

	/// Lists all addresses in the open wallet.
	///
	/// Returns the addresses from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn list_address(&self) -> Result<Vec<NeoAddress>, Self::Error>;

	/// Opens the wallet at the given path with the given password.
	///
	/// Returns whether the wallet was opened from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the password is incorrect.
	async fn open_wallet(&self, path: String, password: String) -> Result<bool, Self::Error>;

	/// Transfers an amount of a token from one account to another.
	///
	/// Returns the resulting transaction from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn send_from(
		&self,
		token_hash: H160,
		from: H160,
		to: H160,
		amount: u32,
	) -> Result<RTransaction, Self::Error>;

	// Transaction methods

	/// Sends multiple transfers to multiple accounts in a single transaction.
	///
	/// Returns the resulting transaction from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn send_many(
		&self,
		from: Option<H160>,
		send_tokens: Vec<TransactionSendToken>,
	) -> Result<RTransaction, Self::Error>;

	/// Transfers an amount of a token to the given address.
	///
	/// Returns the resulting transaction from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn send_to_address(
		&self,
		token_hash: H160,
		to: H160,
		amount: u32,
	) -> Result<RTransaction, Self::Error>;

	/// Cancels a previously submitted transaction by creating a replacement with a higher fee.
	///
	/// Returns the replacement transaction from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the signers are empty.
	async fn cancel_transaction(
		&self,
		tx_hash: H256,
		signers: Vec<H160>,
		extra_fee: Option<u64>,
	) -> Result<RTransaction, ProviderError>;

	/// Gets the application log of the given transaction.
	///
	/// The log must identify this transaction. For a block log use
	/// `RpcClient::get_block_application_log`.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the transaction is not found.
	async fn get_application_log(&self, tx_hash: H256) -> Result<ApplicationLog, Self::Error>;

	/// Gets the NEP-17 token balances of the account with the given script hash.
	///
	/// Returns the NEP-17 balances from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_nep17_balances(&self, script_hash: H160) -> Result<Nep17Balances, Self::Error>;

	/// Gets the NEP-17 token transfers of the account with the given script hash.
	///
	/// Returns the NEP-17 transfers from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_nep17_transfers(&self, script_hash: H160) -> Result<Nep17Transfers, Self::Error>;

	// NEP-17 methods

	/// Gets the NEP-17 transfers of the account since the given timestamp.
	///
	/// Returns the NEP-17 transfers from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_nep17_transfers_from(
		&self,
		script_hash: H160,
		from: u64,
	) -> Result<Nep17Transfers, Self::Error>;

	/// Gets the NEP-17 transfers of the account within the given time range.
	///
	/// Returns the NEP-17 transfers from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_nep17_transfers_range(
		&self,
		script_hash: H160,
		from: u64,
		to: u64,
	) -> Result<Nep17Transfers, Self::Error>;

	/// Gets the NEP-11 token balances of the account with the given script hash.
	///
	/// Returns the NEP-11 balances from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_nep11_balances(&self, script_hash: H160) -> Result<Nep11Balances, Self::Error>;

	// NEP-11 methods

	/// Gets the NEP-11 token transfers of the account with the given script hash.
	///
	/// Returns the NEP-11 transfers from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_nep11_transfers(&self, script_hash: H160) -> Result<Nep11Transfers, Self::Error>;

	/// Gets the NEP-11 transfers of the account since the given timestamp.
	///
	/// Returns the NEP-11 transfers from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_nep11_transfers_from(
		&self,
		script_hash: H160,
		from: u64,
	) -> Result<Nep11Transfers, Self::Error>;

	/// Gets the NEP-11 transfers of the account within the given time range.
	///
	/// Returns the NEP-11 transfers from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_nep11_transfers_range(
		&self,
		script_hash: H160,
		from: u64,
		to: u64,
	) -> Result<Nep11Transfers, Self::Error>;

	/// Gets the properties of the given NEP-11 token.
	///
	/// Accepts a hexadecimal token ID with an optional `0x` or `0X` prefix.
	/// Returns non-null property strings in node wire format. To preserve null
	/// values and use raw ID bytes, see
	/// [RpcClient::get_nep11_properties_bytes](crate::neo_clients::RpcClient::get_nep11_properties_bytes).
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_nep11_properties(
		&self,
		script_hash: H160,
		token_id: &str,
	) -> Result<HashMap<String, String>, Self::Error>;

	/// Gets the state root at the given block index.
	///
	/// Returns the state root from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_state_root(&self, block_index: u32) -> Result<StateRoot, Self::Error>;

	// State service methods
	/// Gets the proof of the given storage key against the given state root.
	///
	/// The key is hexadecimal and the proof string is Base64. Use
	/// `RpcClient::get_proof_bytes` to pass the result directly to
	/// `RpcClient::verify_proof_bytes`.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_proof(
		&self,
		root_hash: H256,
		contract_hash: H160,
		key: &str,
	) -> Result<String, Self::Error>;

	/// Verifies the given proof against the given state root and returns the value.
	///
	/// Pass the proof as hexadecimal. The node returns a Base64 value.
	/// The binary API accepts the result of `RpcClient::get_proof_bytes`.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the proof is invalid.
	async fn verify_proof(&self, root_hash: H256, proof: &str) -> Result<String, Self::Error>;

	/// Gets the current state root height.
	///
	/// Returns the state height from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_state_height(&self) -> Result<StateHeight, Self::Error>;

	/// Gets the value stored at the given key in the contract's storage for the given state root.
	///
	/// Supply a hexadecimal key. The result is Base64. Use
	/// `RpcClient::get_state_bytes` for a binary key and decoded value.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_state(
		&self,
		root_hash: H256,
		contract_hash: H160,
		key: &str,
	) -> Result<String, Self::Error>;

	/// Finds states matching the given key prefix under the given state root.
	///
	/// Supply the key prefix and optional start key as hexadecimal.
	/// Returned keys, values and optional proofs are decoded bytes.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn find_states(
		&self,
		root_hash: H256,
		contract_hash: H160,
		key_prefix: &str,
		start_key: Option<&str>,
		count: Option<u32>,
	) -> Result<States, Self::Error>;

	/// Gets the block identified by the given hash string.
	///
	/// Returns the block from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the hash is invalid.
	async fn get_block_by_hash(&self, hash: &str, full_tx: bool) -> Result<NeoBlock, Self::Error>;

	/// Broadcasts the node's address to the network.
	///
	/// Returns whether the broadcast succeeded from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn broadcast_address(&self) -> Result<bool, Self::Error>;

	/// Broadcasts a block to the network.
	///
	/// Returns whether the broadcast succeeded from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the block is invalid.
	async fn broadcast_block(&self, block: NeoBlock) -> Result<bool, Self::Error>;

	/// Broadcasts a request for blocks starting from the given hash to the network.
	///
	/// Returns whether the request was sent from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the hash is invalid.
	async fn broadcast_get_blocks(&self, hash: &str, count: u32) -> Result<bool, Self::Error>;

	/// Broadcasts a transaction to the network.
	///
	/// Returns whether the broadcast succeeded from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the transaction is invalid.
	async fn broadcast_transaction(&self, tx: RTransaction) -> Result<bool, Self::Error>;

	/// Creates a transaction for deploying a contract.
	///
	/// Returns the transaction builder from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the NEF/manifest is invalid.
	async fn create_contract_deployment_transaction(
		&self,
		nef: NefFile,
		manifest: ContractManifest,
		signers: Vec<Signer>,
	) -> Result<TransactionBuilder<'life0, Self::Provider>, Self::Error>;

	/// Creates a transaction for updating a contract.
	///
	/// Returns the transaction builder from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the NEF/manifest is invalid.
	async fn create_contract_update_transaction(
		&self,
		contract_hash: H160,
		nef: NefFile,
		manifest: ContractManifest,
		signers: Vec<Signer>,
	) -> Result<TransactionBuilder<'life0, Self::Provider>, Self::Error>;

	/// Creates a transaction that invokes a contract method.
	///
	/// Returns the transaction builder from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the contract call is invalid.
	async fn create_invocation_transaction(
		&self,
		contract_hash: H160,
		method: &str,
		params: Vec<ContractParameter>,
		signers: Vec<Signer>,
	) -> Result<TransactionBuilder<'life0, Self::Provider>, Self::Error>;

	/// Gets the block at the given index.
	///
	/// Returns the block from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the index is invalid.
	async fn get_block_by_index(&self, index: u32, full_tx: bool) -> Result<NeoBlock, Self::Error>;

	/// Gets the serialized raw block at the given index.
	///
	/// Returns the Base64 wire payload. The RPC client checks canonical encoding,
	/// block identity, duplicate transaction IDs and the Merkle root.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the index is invalid.
	async fn get_raw_block_by_index(&self, index: u32) -> Result<String, Self::Error>;

	/// Invokes a contract function with diagnostics.
	///
	/// Returns the invocation result with diagnostics from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the function call is invalid.
	async fn invoke_function_diagnostics(
		&self,
		contract_hash: H160,
		name: String,
		params: Vec<ContractParameter>,
		signers: Vec<Signer>,
	) -> Result<InvocationResult, Self::Error>;

	/// Invokes a script with diagnostics.
	///
	/// Returns the invocation result with diagnostics from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the script is invalid.
	async fn invoke_script_diagnostics(
		&self,
		hex: String,
		signers: Vec<Signer>,
	) -> Result<InvocationResult, Self::Error>;

	/// Traverses an iterator session and returns up to `count` stack items.
	///
	/// Returns the stack items from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the count exceeds the limit.
	async fn traverse_iterator(
		&self,
		session_id: String,
		iterator_id: String,
		count: u32,
	) -> Result<Vec<StackItem>, Self::Error>;

	/// Terminates the iterator session with the given session id.
	///
	/// Returns whether the session was terminated from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn terminate_session(&self, session_id: &str) -> Result<bool, Self::Error>;

	/// Invokes the `verify` method of a contract.
	///
	/// Returns the invocation result from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the verify call is invalid.
	async fn invoke_contract_verify(
		&self,
		hash: H160,
		params: Vec<ContractParameter>,
		signers: Vec<Signer>,
	) -> Result<InvocationResult, Self::Error>;

	/// Gets the details of the current memory pool.
	///
	/// Returns the mempool details from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails.
	async fn get_raw_mempool(&self) -> Result<MemPoolDetails, Self::Error>;

	/// Imports a private key in WIF format into the open wallet.
	///
	/// Returns the imported account address from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn import_private_key(&self, wif: String) -> Result<NeoAddress, Self::Error>;

	/// Gets the block header identified by the given block hash.
	///
	/// Returns the block header from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or the block is not found.
	async fn get_block_header_hash(&self, hash: H256) -> Result<NeoBlock, Self::Error>;

	/// Sends an amount of a token to an address using a single send token.
	///
	/// Returns the resulting transaction from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn send_to_address_send_token(
		&self,
		send_token: &TransactionSendToken,
	) -> Result<RTransaction, Self::Error>;

	/// Sends an amount of a token from an account using a single send token.
	///
	/// Returns the resulting transaction from the node.
	///
	/// # Errors
	///
	/// Returns a [`ProviderError`] if the request fails or no wallet is open.
	async fn send_from_send_token(
		&self,
		send_token: &TransactionSendToken,
		from: H160,
	) -> Result<RTransaction, Self::Error>;
}
