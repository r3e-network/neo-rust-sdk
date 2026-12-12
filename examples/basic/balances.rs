use neo3::{
	neo_clients::APITrait,
	neo_types::{ScriptHash, script_hash_from_uint160},
	sdk::{DecimalAmount, Token},
};
use std::{error::Error, time::Duration};

/// Fetch both native tokens in one request. Only an absent token in a successful
/// response has a zero balance. RPC and parsing errors propagate to the caller.
pub async fn native_balances(
	client: &impl APITrait,
	address: ScriptHash,
) -> Result<(DecimalAmount, DecimalAmount), Box<dyn Error>> {
	let result =
		tokio::time::timeout(Duration::from_secs(10), client.get_nep17_balances(address)).await??;
	let amount = |token: Token, decimals| {
		let hash = token.contract_hash();
		let raw = result
			.balances
			.iter()
			.find(|entry| script_hash_from_uint160(&entry.asset_hash) == hash)
			.map_or_else(|| "0".to_string(), |entry| entry.amount.to_string());
		DecimalAmount::try_from_raw(raw, decimals)
	};
	Ok((amount(Token::NEO, 0)?, amount(Token::GAS, 8)?))
}
