//! Token balance types and balance/metadata query methods for [`Neo`].

use std::time::Duration;

use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};

use super::{
	DecimalAmount, Neo, Token, invalid_address_error,
	retry::{DEFAULT_RETRY_DELAY, retry_network},
};
use crate::{
	neo_builder::script_hash_from_uint160,
	neo_clients::{APITrait, RpcCache},
	neo_contract::{decode_token_integer, decode_token_symbol},
	neo_error::unified::{ErrorRecovery, NeoError},
	neo_types::{
		ContractParameter, ContractParameterExt, InvocationResult, ScriptHash, ScriptHashExtension,
		StackItem,
	},
};

/// Balance information for an address
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Balance {
	/// NEO token balance
	pub neo: u64,
	/// GAS token balance (exact; 8 decimals)
	pub gas: DecimalAmount,
	/// Other NEP-17 token balances
	pub tokens: Vec<TokenBalance>,
}

/// Balance snapshot with details about unavailable NEP-17 metadata.
#[derive(Debug, Clone)]
pub struct BalanceReport {
	/// Native balances and tokens with known precision.
	pub balance: Balance,
	/// Missing metadata in the order the node reported the affected assets.
	pub issues: Vec<TokenBalanceIssue>,
}

/// The effect of unavailable or malformed token metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TokenBalanceIssue {
	/// The asset was omitted because its base units could not be scaled.
	DecimalsUnavailable {
		/// Token contract.
		contract: ScriptHash,
		/// Unscaled amount returned by the node.
		raw_amount: String,
		/// Metadata lookup or validation error.
		reason: String,
	},
	/// The contract hash is displayed in place of the token's symbol.
	SymbolUnavailable {
		/// Token contract.
		contract: ScriptHash,
		/// Metadata lookup or validation error.
		reason: String,
	},
}

/// Individual token balance
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenBalance {
	/// Token contract hash
	pub contract: ScriptHash,
	/// Token symbol
	pub symbol: String,
	/// Token amount (exact; uses the token's on-chain decimals)
	pub amount: DecimalAmount,
}

impl Neo {
	/// Get the balance of an address
	///
	/// Returns NEO, GAS and NEP-17 balances with known precision.
	/// Use [Self::get_balance_report] to inspect skipped assets and symbol fallbacks.
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::sdk::Neo;
	///
	/// # #[tokio::main]
	/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
	/// let neo = Neo::testnet().await?;
	/// let balance = neo.get_balance("NbTiM6h8r99kpRtb428XcsUk1TzKed2gTc").await?;
	/// println!("NEO: {}, GAS: {}", balance.neo, balance.gas);
	/// # Ok(())
	/// # }
	/// ```
	pub async fn get_balance(&self, address: &str) -> Result<Balance, NeoError> {
		Ok(self.get_balance_report(address).await?.balance)
	}

	/// Read balances and any token metadata errors. A partial result is never
	/// cached. Missing decimals leave the raw amount in [BalanceReport::issues].
	pub async fn get_balance_report(&self, address: &str) -> Result<BalanceReport, NeoError> {
		let started = std::time::Instant::now();
		let result = self.get_balance_inner(address).await;
		self.record_operation("get_balance", started.elapsed(), result.is_ok());
		result
	}

	async fn get_balance_inner(&self, address: &str) -> Result<BalanceReport, NeoError> {
		let script_hash = ScriptHash::from_address(address)
			.map_err(|e| invalid_address_error("address", address, e))?;

		let epoch = self.cache.as_ref().map(RpcCache::invalidation_epoch);
		if let Some(cache) = &self.cache {
			let cache_key = format!("balance:{}", address);
			if let Some(cached) = cache.get(&cache_key).await
				&& let Ok(balance) = serde_json::from_value::<Balance>(cached)
			{
				return Ok(BalanceReport { balance, issues: Vec::new() });
			}
		}

		let max_attempts = self.config.retries.saturating_add(1);

		let neo_hash = ScriptHash::from(Token::NEO_HASH);
		let gas_hash = ScriptHash::from(Token::GAS_HASH);

		let neo_fut =
			self.fetch_native_balance(&neo_hash, &script_hash, "fetch NEO balance", max_attempts);
		let gas_fut =
			self.fetch_native_balance(&gas_hash, &script_hash, "fetch GAS balance", max_attempts);
		let nep17_fut =
			retry_network("fetch NEP-17 balances", max_attempts, DEFAULT_RETRY_DELAY, || async {
				self.client.get_nep17_balances(script_hash).await
			});

		let (neo_balance, gas_balance, nep17) = tokio::try_join!(neo_fut, gas_fut, nep17_fut)?;

		let neo = parse_balance_stack_item_u64(balance_item(&neo_balance, "NEO")?, "NEO")?;
		let gas_raw: num_bigint::BigInt =
			decode_token_integer(balance_item(&gas_balance, "GAS")?, "balance")
				.map_err(|e| invalid_balance_response("GAS", e.to_string()))?;
		let gas = DecimalAmount::try_from_raw(gas_raw.to_string(), 8)
			.map_err(|err| invalid_balance_response("GAS", err.to_string()))?;

		// Limit fan-out to eight metadata calls. Buffered preserves asset order.
		const MAX_TOKENS_IN_FLIGHT: usize = 4;
		let assets = nep17.balances.into_iter().filter_map(|entry| {
			let hash = script_hash_from_uint160(&entry.asset_hash);
			(hash != neo_hash && hash != gas_hash).then_some((hash, entry.amount))
		});
		let mut lookups = stream::iter(assets)
			.map(|(hash, amount)| async move {
				let (decimals, symbol) =
					tokio::join!(self.fetch_nep17_decimals(&hash), self.fetch_nep17_symbol(&hash));
				(hash, amount, decimals, symbol)
			})
			.buffered(MAX_TOKENS_IN_FLIGHT);

		let mut tokens = Vec::new();
		let mut issues = Vec::new();
		while let Some((contract, raw, decimals, symbol)) = lookups.next().await {
			let decimals = match decimals {
				Ok(d) => d,
				Err(err) => {
					tracing::warn!(contract = %contract.to_hex(), error = %err, "Skipping token without valid decimals");
					issues.push(TokenBalanceIssue::DecimalsUnavailable {
						contract,
						raw_amount: raw.to_string(),
						reason: err.to_string(),
					});
					continue;
				},
			};
			let amount = DecimalAmount::try_from_raw(raw.to_string(), decimals)
				.map_err(|err| invalid_balance_response(&contract.to_hex(), err.to_string()))?;
			let symbol = symbol.unwrap_or_else(|err| {
				issues.push(TokenBalanceIssue::SymbolUnavailable {
					contract,
					reason: err.to_string(),
				});
				contract.to_hex()
			});
			tokens.push(TokenBalance { contract, symbol, amount });
		}

		let balance = Balance { neo, gas, tokens };

		// Cache for subsequent reads (short TTL; balances change frequently).
		if issues.is_empty()
			&& let Some(cache) = &self.cache
			&& let Ok(value) = serde_json::to_value(&balance)
		{
			cache
				.insert_if_current(
					format!("balance:{address}"),
					value,
					Duration::from_secs(10),
					epoch,
				)
				.await;
		}

		Ok(BalanceReport { balance, issues })
	}

	async fn fetch_native_balance(
		&self,
		contract: &ScriptHash,
		account: &ScriptHash,
		operation: &str,
		max_attempts: u32,
	) -> Result<InvocationResult, NeoError> {
		retry_network(operation, max_attempts, DEFAULT_RETRY_DELAY, || async {
			self.client
				.invoke_function(
					contract,
					"balanceOf".to_string(),
					vec![ContractParameter::h160(account)],
					None,
				)
				.await
		})
		.await
	}

	async fn cached_token_metadata<T, P, D>(
		&self,
		contract: &ScriptHash,
		method: &str,
		parse_cached: P,
		decode_stack: D,
	) -> Result<T, NeoError>
	where
		T: Serialize,
		P: FnOnce(&serde_json::Value) -> Option<T>,
		D: FnOnce(&StackItem) -> Result<T, NeoError>,
	{
		let cache_key = format!("token:{method}:{}", contract.to_hex());
		if let Some(cache) = &self.cache
			&& let Some(val) = cache.get(&cache_key).await
			&& let Some(cached) = parse_cached(&val)
		{
			return Ok(cached);
		}

		let result = self
			.client
			.invoke_function(contract, method.to_string(), vec![], None)
			.await
			.map_err(|e| invalid_balance_response(&contract.to_hex(), e.to_string()))?;
		let value = decode_stack(balance_item(&result, method)?)?;

		if let Some(cache) = &self.cache {
			cache
				.insert_with_ttl(cache_key, serde_json::json!(value), Duration::from_secs(3600))
				.await;
		}
		Ok(value)
	}

	/// Query a NEP-17 token's `decimals()` from the token contract itself.
	///
	/// Used when the node's `getnep17balances` response omits token metadata.
	async fn fetch_nep17_decimals(&self, contract: &ScriptHash) -> Result<u8, NeoError> {
		self.cached_token_metadata(
			contract,
			"decimals",
			|val| val.as_u64().and_then(|v| u8::try_from(v).ok()),
			|item| {
				decode_token_integer(item, "decimals")
					.map_err(|e| invalid_balance_response(&contract.to_hex(), e.to_string()))
			},
		)
		.await
	}

	/// Query a NEP-17 token's `symbol()` from the token contract itself.
	async fn fetch_nep17_symbol(&self, contract: &ScriptHash) -> Result<String, NeoError> {
		self.cached_token_metadata(
			contract,
			"symbol",
			|val| val.as_str().map(str::to_string),
			|item| {
				let symbol = decode_token_symbol(item)
					.map_err(|err| invalid_balance_response("symbol", err.to_string()))?;
				if !symbol.is_ascii() {
					return Err(invalid_balance_response("symbol", "expected printable ASCII"));
				}
				Ok(symbol.to_owned())
			},
		)
		.await
	}
}

pub(super) fn balance_item<'a>(
	result: &'a InvocationResult,
	token: &str,
) -> Result<&'a StackItem, NeoError> {
	if result.has_state_fault() {
		return Err(invalid_balance_response(token, format!("VM state {:?}", result.vm_state())));
	}
	match result.stack.as_slice() {
		[item] => Ok(item),
		[] => Err(invalid_balance_response(token, "missing stack item")),
		items => Err(invalid_balance_response(
			token,
			format!("expected one stack item, received {}", items.len()),
		)),
	}
}

fn invalid_balance_response(token: &str, detail: impl Into<String>) -> NeoError {
	let detail = detail.into();
	NeoError::Other {
		message: format!("Invalid {token} balance response: {detail}"),
		source: None,
		recovery: ErrorRecovery::new()
			.suggest("Retry against another RPC endpoint")
			.suggest("Inspect the raw balance response from the node"),
	}
}

pub(super) fn parse_balance_stack_item_u64(item: &StackItem, token: &str) -> Result<u64, NeoError> {
	decode_token_integer(item, "balance")
		.map_err(|err| invalid_balance_response(token, err.to_string()))
}
