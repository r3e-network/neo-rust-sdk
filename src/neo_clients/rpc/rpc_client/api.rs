use super::super::BlockId;
use super::super::contract_reply::Lookup;
use super::RpcClient;
use super::helpers::{
	NO_PARAMS, check_peers, encode_hex_parameter_as_base64, try_transaction_signers,
	validate_invocation_params,
};
use crate::neo_clients::token_response::token_id_digits;
use crate::{
	ContractManifest, ContractParameter, ContractState, InvocationResult, NativeContractState,
	NefFile, ScriptHashExtension, StackItem, ValueExtension,
	builder::{Signer, Transaction, TransactionBuilder, TransactionSendToken},
	config::neo_config_lock,
	neo_clients::{APITrait, JsonRpcProvider, ProviderError},
	neo_protocol::*,
	prelude::Base64Encode,
};
use async_trait::async_trait;
use primitive_types::{H160, H256};
use serde::{Deserialize, Serialize};
use serde_json::json;
use serde_with::{DisplayFromStr, PickFirst, serde_as};
use std::{collections::HashMap, str::FromStr};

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
		let hash: RpcHash = self.request("getbestblockhash", NO_PARAMS).await?;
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
		self.request("getblockheadercount", NO_PARAMS).await
	}

	/// Gets the block count of the blockchain.
	/// - Returns: The request object
	async fn get_block_count(&self) -> Result<u32, ProviderError> {
		self.request("getblockcount", NO_PARAMS).await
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
		let hashes: Vec<RpcHash> = self.request("getrawmempool", NO_PARAMS).await?;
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
		self.request("getnextblockvalidators", NO_PARAMS).await
	}

	/// Gets the public key list of current Neo committee members.
	/// - Returns: The request object
	async fn get_committee(&self) -> Result<Vec<String>, ProviderError> {
		self.request("getcommittee", NO_PARAMS).await
	}

	/// Gets the current number of connections for the node.
	/// - Returns: The request object
	async fn get_connection_count(&self) -> Result<u32, ProviderError> {
		self.request("getconnectioncount", NO_PARAMS).await
	}

	/// Gets a list of nodes that the node is currently connected or disconnected from.
	/// - Returns: The request object
	async fn get_peers(&self) -> Result<Peers, ProviderError> {
		let peers = self.request("getpeers", NO_PARAMS).await?;
		check_peers(&peers)?;
		Ok(peers)
	}

	/// Gets the version information of the node.
	/// - Returns: The request object
	async fn get_version(&self) -> Result<NeoVersion, ProviderError> {
		let raw = self.request("getversion", NO_PARAMS).await?;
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
		self.request("broadcastaddr", NO_PARAMS).await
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
		let contract_management = H160::from_str(
			crate::constants::native_contracts::CONTRACT_MANAGEMENT,
		)
		.map_err(|e| ProviderError::ParseError(format!("Invalid ContractManagement hash: {e}")))?;
		self.build_contract_deploy_or_update(
			&contract_management,
			"deploy",
			nef,
			manifest,
			signers,
			"contract deploy script",
		)
	}

	/// Creates a contract update transaction
	async fn create_contract_update_transaction(
		&self,
		contract_hash: H160,
		nef: NefFile,
		manifest: ContractManifest,
		signers: Vec<Signer>,
	) -> Result<TransactionBuilder<P>, ProviderError> {
		self.build_contract_deploy_or_update(
			&contract_hash,
			"update",
			nef,
			manifest,
			signers,
			"contract update script",
		)
	}

	/// Creates an invocation transaction
	async fn create_invocation_transaction(
		&self,
		contract_hash: H160,
		method: &str,
		parameters: Vec<ContractParameter>,
		signers: Vec<Signer>,
	) -> Result<TransactionBuilder<P>, ProviderError> {
		self.build_contract_script_tx(&contract_hash, method, &parameters, signers, "contract call")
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
		self.request("listplugins", NO_PARAMS).await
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
		self.request("closewallet", NO_PARAMS).await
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
		self.request("getnewaddress", NO_PARAMS).await
	}

	/// Gets the amount of unclaimed GAS in the wallet.
	/// - Returns: The request object
	async fn get_wallet_unclaimed_gas(&self) -> Result<String, ProviderError> {
		self.request("getwalletunclaimedgas", NO_PARAMS).await
	}

	/// Gets the current wallet height.
	/// - Returns: The request object
	async fn get_wallet_height(&self) -> Result<u32, ProviderError> {
		self.request("getwalletheight", NO_PARAMS).await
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
		self.request("listaddress", NO_PARAMS).await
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
		self.request("getstateheight", NO_PARAMS).await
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

	async fn get_raw_mempool(&self) -> Result<MemPoolDetails, Self::Error> {
		self.get_mem_pool().await
	}

	async fn import_private_key(&self, wif: String) -> Result<NeoAddress, Self::Error> {
		self.import_priv_key(wif).await
	}

	async fn get_block_header_hash(&self, hash: H256) -> Result<NeoBlock, Self::Error> {
		self.get_block_header(hash).await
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
