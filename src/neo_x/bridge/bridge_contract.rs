use crate::neo_contract::decode_token_integer;
use crate::sdk::Token;
use async_trait::async_trait;
use primitive_types::H160;
use serde::{Deserialize, Serialize};
use std::str::FromStr;

use crate::{
	ContractParameter, ContractParameterExt,
	neo_builder::{AccountSigner, TransactionBuilder},
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::{ContractError, SmartContractTrait, checked_vm_integer},
	neo_protocol::Account,
	neo_types::{
		ScriptHash,
		serde_with_utils::{deserialize_script_hash, serialize_script_hash},
	},
};

/// Neo X Bridge contract interface for token transfers between Neo N3 and Neo X
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeoXBridgeContract<'a, P: JsonRpcProvider> {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	script_hash: ScriptHash,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
}

impl<'a, P: JsonRpcProvider + 'static> NeoXBridgeContract<'a, P> {
	/// MainNet and TestNet deployments published by bane-labs/bridge-neo-contracts.
	pub const CONTRACT_HASH: &'static str = "bb19cfc864b73159277e1fd39694b3fd5fc613d2";
	pub const TESTNET_CONTRACT_HASH: &'static str = "2ba94444d43c9a084a5660982a9f95f43f07422e";

	/// Select the public deployment for a node's network magic.
	pub fn for_network(
		magic: u32,
		provider: Option<&'a RpcClient<P>>,
	) -> Result<Self, ContractError> {
		let hash = match magic {
			neo3_primitives::constants::MAINNET_MAGIC => Self::CONTRACT_HASH,
			neo3_primitives::constants::TESTNET_MAGIC => Self::TESTNET_CONTRACT_HASH,
			_ => {
				return Err(ContractError::InvalidArgError(
					"Unknown N3 network. Use with_script_hash for a custom bridge".into(),
				));
			},
		};
		let hash =
			H160::from_str(hash).map_err(|e| ContractError::InvalidScriptHash(e.to_string()))?;
		Ok(Self::with_script_hash(hash, provider))
	}

	fn public_bridge(&self) -> bool {
		[Self::CONTRACT_HASH, Self::TESTNET_CONTRACT_HASH]
			.into_iter()
			.any(|hash| H160::from_str(hash).ok() == Some(self.script_hash))
	}

	async fn native_value(&self, method: &str) -> Result<u64, ContractError> {
		let result = self.call_function_value(method, vec![]).await?;
		let item = result
			.get_first_stack_item()
			.map_err(|e| ContractError::InvalidResponse(e.to_string()))?;
		decode_token_integer(item, method)
	}

	/// Fee charged separately by the v3 bridge, in N3 GAS base units.
	pub async fn native_deposit_fee(&self) -> Result<u64, ContractError> {
		self.native_value("nativeDepositFee").await
	}

	/// Build a v3 depositNative call offline. Amount is the net payment in N3
	/// GAS base units. The bridge charges up to max_fee units in addition.
	pub async fn deposit_native(
		&self,
		destination: H160,
		amount: u64,
		max_fee: u64,
		account: &Account,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		if destination.is_zero() || amount == 0 {
			return Err(ContractError::InvalidArgError(
				"Native deposit needs a nonzero destination and a positive amount".into(),
			));
		}
		self.signed_invocation(
			"depositNative",
			vec![
				ContractParameter::h160(&account.get_script_hash()),
				ContractParameter::h160(&destination),
				ContractParameter::integer(amount.into()),
				ContractParameter::integer(max_fee.into()),
			],
			account,
		)
		.await
	}

	async fn signed_invocation(
		&self,
		method: &str,
		params: Vec<ContractParameter>,
		account: &Account,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		let signer = AccountSigner::called_by_entry(account)
			.map_err(|err| ContractError::InvalidAccount(err.to_string()))?;
		self.invoke_function(method, params)
			.await?
			.set_signers(vec![signer.into()])
			.map_err(|err| ContractError::RuntimeError(err.to_string()))
	}

	// Method constants
	/// Method name for depositing tokens from Neo N3 to Neo X
	pub const DEPOSIT: &'static str = "deposit";
	/// Method name for withdrawing tokens from Neo X to Neo N3
	pub const WITHDRAW: &'static str = "withdraw";
	/// Method name for getting the bridge fee
	pub const GET_FEE: &'static str = "getFee";
	/// Method name for getting the bridge cap
	pub const GET_CAP: &'static str = "getCap";

	/// Creates a new NeoXBridgeContract instance with the default contract hash
	///
	/// # Arguments
	///
	/// * `provider` - An optional reference to an RPC client
	///
	/// # Returns
	///
	/// A Result containing a new NeoXBridgeContract instance or an error
	pub fn new(provider: Option<&'a RpcClient<P>>) -> Result<Self, ContractError> {
		Self::for_network(neo3_primitives::constants::MAINNET_MAGIC, provider)
	}

	/// Creates a new NeoXBridgeContract instance with a custom script hash
	///
	/// # Arguments
	///
	/// * `script_hash` - The script hash of the Neo X Bridge contract
	/// * `provider` - An optional reference to an RPC client
	///
	/// # Returns
	///
	/// A new NeoXBridgeContract instance
	pub fn with_script_hash(script_hash: ScriptHash, provider: Option<&'a RpcClient<P>>) -> Self {
		Self { script_hash, provider }
	}

	/// Deposits tokens from Neo N3 to Neo X. For public v3 deployments the
	/// amount is the total budget including the bridge fee. Custom contracts
	/// retain the original deposit(token, amount, destination) interface.
	///
	/// # Arguments
	///
	/// * `token` - The script hash of the token to deposit (currently only GAS is supported)
	/// * `amount` - The amount of tokens to deposit
	/// * `destination` - The destination address on Neo X
	/// * `account` - The account that will sign the transaction
	///
	/// # Returns
	///
	/// A transaction builder that can be used to build and sign the transaction
	pub async fn deposit(
		&self,
		token: &ScriptHash,
		amount: i64,
		destination: &str,
		account: &Account,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		if amount <= 0 {
			return Err(ContractError::RuntimeError(format!(
				"Deposit amount must be positive, got {}",
				amount
			)));
		}
		if destination.is_empty() {
			return Err(ContractError::RuntimeError(
				"Destination address cannot be empty".to_string(),
			));
		}

		if self.public_bridge() {
			if *token != Token::GAS.contract_hash() {
				return Err(ContractError::InvalidArgError("Native deposits require GAS".into()));
			}
			let to =
				destination.parse::<H160>().ok().filter(|to| !to.is_zero()).ok_or_else(|| {
					ContractError::InvalidArgError("Invalid Neo X destination".into())
				})?;
			let fee = self.native_deposit_fee().await?;
			let net =
				(amount as u64).checked_sub(fee).filter(|&value| value > 0).ok_or_else(|| {
					ContractError::InvalidArgError("Deposit must exceed the bridge fee".into())
				})?;
			return self.deposit_native(to, net, fee, account).await;
		}

		let params = vec![
			ContractParameter::h160(token),
			ContractParameter::integer(amount.into()),
			ContractParameter::string(destination.to_string()),
		];

		self.signed_invocation(Self::DEPOSIT, params, account).await
	}

	/// Invoke a custom N3 contract's legacy withdrawal method.
	/// On public bridges users initiate withdrawals on Neo X.
	///
	/// # Arguments
	///
	/// * `token` - The script hash of the token to withdraw (currently only GAS is supported)
	/// * `amount` - The amount of tokens to withdraw
	/// * `destination` - The destination address on Neo N3
	/// * `account` - The account that will sign the transaction
	///
	/// # Returns
	///
	/// A transaction builder that can be used to build and sign the transaction
	pub async fn withdraw(
		&self,
		token: &ScriptHash,
		amount: i64,
		destination: &str,
		account: &Account,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		if amount <= 0 {
			return Err(ContractError::RuntimeError(format!(
				"Withdrawal amount must be positive, got {}",
				amount
			)));
		}
		if destination.is_empty() {
			return Err(ContractError::RuntimeError(
				"Destination address cannot be empty".to_string(),
			));
		}

		if self.public_bridge() {
			return Err(ContractError::InvalidArgError(
				"Initiate a native withdrawal on Neo X with withdrawNative".into(),
			));
		}

		let params = vec![
			ContractParameter::h160(token),
			ContractParameter::integer(amount.into()),
			ContractParameter::string(destination.to_string()),
		];

		self.signed_invocation(Self::WITHDRAW, params, account).await
	}

	/// Gets the bridge fee for a specific token
	///
	/// # Arguments
	///
	/// * `token` - The script hash of the token to get the fee for
	///
	/// # Returns
	///
	/// The bridge fee as a u64
	pub async fn get_fee(&self, token: &ScriptHash) -> Result<u64, ContractError> {
		if self.public_bridge() {
			if *token != Token::GAS.contract_hash() {
				return Err(ContractError::InvalidArgError(
					"Native bridge queries require GAS".into(),
				));
			}
			return self.native_deposit_fee().await;
		}
		let result = self
			.call_function_returning_int(Self::GET_FEE, vec![ContractParameter::h160(token)])
			.await?;
		checked_vm_integer(result, "bridge fee")
	}

	/// Gets the bridge cap for a specific token
	///
	/// # Arguments
	///
	/// * `token` - The script hash of the token to get the cap for
	///
	/// # Returns
	///
	/// The bridge cap as a u64
	pub async fn get_cap(&self, token: &ScriptHash) -> Result<u64, ContractError> {
		if self.public_bridge() {
			if *token != Token::GAS.contract_hash() {
				return Err(ContractError::InvalidArgError(
					"Native bridge queries require GAS".into(),
				));
			}
			return self.native_value("maxNativeDeposit").await;
		}
		let result = self
			.call_function_returning_int(Self::GET_CAP, vec![ContractParameter::h160(token)])
			.await?;
		checked_vm_integer(result, "bridge cap")
	}
}

#[async_trait]
impl<'a, P: JsonRpcProvider> SmartContractTrait<'a> for NeoXBridgeContract<'a, P> {
	type P = P;

	fn script_hash(&self) -> H160 {
		self.script_hash
	}

	fn set_script_hash(&mut self, script_hash: H160) {
		self.script_hash = script_hash;
	}

	fn provider(&self) -> Option<&RpcClient<P>> {
		self.provider
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		neo_builder::{ScriptBuilder, ScriptBuilderExt},
		neo_clients::MockProvider,
	};

	#[tokio::test]
	async fn neox_n3_deposit_uses_native_v3_abi_and_network() {
		type Bridge<'a> = NeoXBridgeContract<'a, MockProvider>;
		let main = Bridge::new(None).unwrap();
		assert_eq!(format!("{:x}", main.script_hash()), "bb19cfc864b73159277e1fd39694b3fd5fc613d2");
		assert!(Bridge::for_network(0, None).is_err());
		let to = H160::from_str("0123456789abcdef0123456789abcdef01234567").unwrap();
		let account = Account::from(H160::repeat_byte(0x42));
		let test = Bridge::for_network(neo3_primitives::constants::TESTNET_MAGIC, None).unwrap();
		let expected_hash = H160::from_str("2ba94444d43c9a084a5660982a9f95f43f07422e").unwrap();
		assert_eq!(test.script_hash(), expected_hash);
		let expected = ScriptBuilder::new()
			.contract_call(
				&expected_hash,
				"depositNative",
				&[
					ContractParameter::h160(&account.get_script_hash()),
					ContractParameter::h160(&to),
					ContractParameter::integer(95.into()),
					ContractParameter::integer(5.into()),
				],
				None,
			)
			.unwrap()
			.to_bytes();
		let tx = test.deposit_native(to, 95, 5, &account).await.unwrap();
		assert_eq!(tx.script(), &Some(expected.clone()));
		assert_eq!(tx.signers().len(), 1);
		let mut wire = to.0;
		wire.reverse();
		assert!(expected.windows(20).any(|w| w == wire));
		assert!(test.deposit_native(H160::zero(), 95, 5, &account).await.is_err());
		assert!(test.deposit_native(to, 0, 5, &account).await.is_err());
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		let test = Bridge::with_script_hash(expected_hash, Some(&client));
		provider.push_result(
			"invokefunction",
			serde_json::json!({
				"script":"","state":"HALT","gasconsumed":"0",
				"stack":[{"type":"Integer","value":"5"}]
			}),
		);
		let gas = Token::GAS.contract_hash();
		let tx = test.deposit(&gas, 100, &format!("{to:#x}"), &account).await.unwrap();
		assert_eq!(tx.script(), &Some(expected));
		assert!(test.withdraw(&gas, 100, "x", &account).await.is_err());
		assert!(test.deposit(&gas, 100, "x", &account).await.is_err());
		assert_eq!(provider.take_requests().len(), 1);
	}
}
