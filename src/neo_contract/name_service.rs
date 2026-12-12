use std::sync::Arc;

use crate::{
	ContractParameter, ContractParameterExt, NNSName, ScriptHash, StackItem, StackValueExt,
	builder::{CallFlags, ScriptBuilder, ScriptBuilderExt, TransactionBuilder},
	deserialize_script_hash,
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_contract::{
		ContractError, NeoIterator, NonFungibleTokenTrait, SmartContractTrait, TokenTrait,
		decode_nft_properties, decode_token_integer, decode_vm_integer, decode_vm_text,
	},
	serialize_script_hash,
};
use async_trait::async_trait;
use primitive_types::H160;
use serde::{Deserialize, Serialize};

use crate::ScriptHashExtension;
use crate::neo_types::nns::{NNSRoot, RecordState, RecordType};

fn decode_record(domain: &str, item: StackItem) -> Result<RecordState, ContractError> {
	let row = RecordState::from_stack_item(&item)
		.map_err(|e| ContractError::InvalidResponse(e.into()))?;
	if NNSName::validate(&row.name, true).is_err()
		|| !row
			.name
			.strip_suffix(domain)
			.is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('.'))
	{
		return Err(ContractError::InvalidResponse(format!(
			"Invalid NeoNS record name for {domain}"
		)));
	}
	Ok(row)
}

fn decode_root(item: StackItem) -> Result<String, ContractError> {
	let root = decode_vm_text(item, "NNS root")?;
	NNSRoot::validate(&root)
		.map_err(|e| ContractError::InvalidResponse(format!("Invalid NeoNS root: {e}")))?;
	Ok(root)
}

/// NeoNS price and public availability observed in a single VM execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NameRegistrationQuote {
	/// Second-level name queried.
	pub name: String,
	/// Annual price in GAS base units. A negative value requires committee approval.
	pub price: i64,
	/// Whether anyone can register the name. A restricted name always reports false.
	pub available: bool,
}

impl NameRegistrationQuote {
	/// A restricted name may or may not already have an owner.
	pub fn requires_committee(&self) -> bool {
		self.price < 0
	}
}

/// Active NeoNS registration and owner read in a single VM execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NameRegistration {
	/// Account holding the name token.
	pub owner: H160,
	/// Name, expiration timestamp and optional administrator.
	pub state: NameState,
}

mod change;
pub use change::{NameServiceChange, NameServicePreview};

pub use crate::neo_types::nns::NameState;

/// Client for the deployed Neo Name Service (NeoNS) contract.
///
#[doc = include_str!("../../docs/src/tutorials/nns.md")]
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct NeoNameService<'a, P: JsonRpcProvider> {
	#[serde(deserialize_with = "deserialize_script_hash")]
	#[serde(serialize_with = "serialize_script_hash")]
	script_hash: ScriptHash,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
}

impl<'a, P: JsonRpcProvider> NeoNameService<'a, P> {
	pub const NAME: &'static str = "NameService";

	const ADD_ROOT: &'static str = "addRoot";
	const ROOTS: &'static str = "roots";
	/// Largest NeoNS registration price, in GAS base units.
	pub const MAX_ANNUAL_PRICE: i64 = 10_000 * 100_000_000;
	const SET_PRICE: &'static str = "setPrice";
	const GET_PRICE: &'static str = "getPrice";
	const IS_AVAILABLE: &'static str = "isAvailable";
	const REGISTER: &'static str = "register";
	const RENEW: &'static str = "renew";
	const SET_ADMIN: &'static str = "setAdmin";
	const SET_RECORD: &'static str = "setRecord";
	const GET_RECORD: &'static str = "getRecord";
	const GET_ALL_RECORDS: &'static str = "getAllRecords";
	const DELETE_RECORD: &'static str = "deleteRecord";
	const RESOLVE: &'static str = "resolve";
	const PROPERTIES: &'static str = "properties";

	const NAME_PROPERTY: &'static str = "name";
	const EXPIRATION_PROPERTY: &'static str = "expiration";
	const ADMIN_PROPERTY: &'static str = "admin";

	/// Use the resolver configured for this client, falling back to the SDK default.
	pub fn new(provider: Option<&'a RpcClient<P>>) -> Result<Self, ContractError> {
		let provider = provider.ok_or(ContractError::ProviderNotSet(
			"Provider is required for NeoNameService".to_string(),
		))?;
		Ok(Self { script_hash: provider.nns_resolver(), provider: Some(provider) })
	}

	/// Use an explicit contract hash, optionally without a provider for offline builds.
	pub fn with_script_hash(script_hash: H160, provider: Option<&'a RpcClient<P>>) -> Self {
		Self { script_hash, provider }
	}

	fn check_name(name: &str, subdomains: bool) -> Result<(), ContractError> {
		NNSName::validate(name, subdomains)
			.map_err(|e| ContractError::InvalidNeoName(e.to_string()))
	}

	// Both calls run against the same chain state. Reject partial results.
	async fn read_pair(
		&self,
		calls: [(&str, ContractParameter); 2],
	) -> Result<[StackItem; 2], ContractError> {
		let mut script = ScriptBuilder::new();
		for (method, param) in calls {
			script
				.contract_call(&self.script_hash, method, &[param], Some(CallFlags::READ_ONLY))
				.map_err(|e| {
					ContractError::RuntimeError(format!("Cannot build NeoNS {method} query: {e}"))
				})?;
		}
		let result = self.call_script_value(&script.to_bytes(), &[]).await?;
		result.result.stack.try_into().map_err(|items: Vec<StackItem>| {
			ContractError::InvalidResponse(format!(
				"Expected two NeoNS results, received {}",
				items.len()
			))
		})
	}

	/// Read the registration price and availability for a second-level domain.
	/// A negative price makes public registration unavailable even for unowned
	/// names. Use [Self::get_registration] to inspect an active registration.
	pub async fn get_registration_quote(
		&self,
		name: &str,
	) -> Result<NameRegistrationQuote, ContractError> {
		Self::check_name(name, false)?;
		let (label, _) =
			name.split_once('.').ok_or_else(|| ContractError::InvalidNeoName(name.into()))?;
		let [price, available] = self
			.read_pair([
				(Self::GET_PRICE, ContractParameter::integer(label.len().into())),
				(Self::IS_AVAILABLE, ContractParameter::string(name.into())),
			])
			.await?;
		let price = decode_vm_integer(&price, Self::GET_PRICE)?;
		let StackItem::Boolean(available) = available else {
			return Err(ContractError::UnexpectedReturnType(
				"Expected a boolean from isAvailable".into(),
			));
		};
		if price < 0 && available {
			return Err(ContractError::InvalidResponse(
				"Restricted NeoNS name reported as publicly available".into(),
			));
		}
		Ok(NameRegistrationQuote { name: name.into(), price, available })
	}

	/// Read the active owner's hash and properties together. A missing or expired
	/// name can fault. Such errors are propagated without guessing ownership.
	pub async fn get_registration(&self, name: &str) -> Result<NameRegistration, ContractError> {
		Self::check_name(name, false)?;
		let id = ContractParameter::byte_array(name.as_bytes().to_vec());
		let [owner, properties] =
			self.read_pair([("ownerOf", id.clone()), (Self::PROPERTIES, id)]).await?;
		let owner = owner
			.as_hash160()
			.ok_or_else(|| ContractError::InvalidResponse("Invalid NeoNS owner hash".into()))?;
		let state = Self::decode_state(name, vec![properties])?;
		Ok(NameRegistration { owner, state })
	}

	/// Registration price in GAS base units for a label of the given length.
	/// A negative price means the contract requires committee approval.
	pub async fn get_price(&self, length: u8) -> Result<i64, ContractError> {
		if length == 0 {
			return Err(ContractError::InvalidArgError("Label length must be positive".into()));
		}
		self.call_function_returning_int(
			Self::GET_PRICE,
			vec![ContractParameter::integer(length.into())],
		)
		.await
	}

	fn record_args(name: &str, record_type: RecordType) -> Vec<ContractParameter> {
		vec![
			ContractParameter::string(name.into()),
			ContractParameter::integer(record_type.byte_repr().into()),
		]
	}

	async fn read_record(
		&self,
		method: &str,
		name: &str,
		record_type: RecordType,
	) -> Result<Option<String>, ContractError> {
		Self::check_name(name, true)?;
		match self
			.call_function_returning_item(method, Self::record_args(name, record_type))
			.await?
		{
			StackItem::Null => Ok(None),
			item => decode_vm_text(item, "NNS record").map(Some),
		}
	}

	/// Read the record stored at this name without following aliases.
	/// Returns `None` for a missing record and propagates contract faults.
	pub async fn get_record(
		&self,
		name: &str,
		record_type: RecordType,
	) -> Result<Option<String>, ContractError> {
		self.read_record(Self::GET_RECORD, name, record_type).await
	}

	/// Resolve a record through NeoNS, letting the contract follow CNAMEs.
	/// A final dot is optional. A missing record returns `None`.
	pub async fn resolve(
		&self,
		name: &str,
		record_type: RecordType,
	) -> Result<Option<String>, ContractError> {
		self.read_record(Self::RESOLVE, name.strip_suffix('.').unwrap_or(name), record_type)
			.await
	}

	/// Resolve a TXT record containing an N3 address and check its version and checksum.
	/// Arbitrary TXT data, including a 20-character string, is never a recipient.
	pub async fn resolve_address(&self, name: &str) -> Result<H160, ContractError> {
		let address = self
			.resolve(name, RecordType::TXT)
			.await?
			.ok_or_else(|| ContractError::UnresolvableDomainName(name.into()))?;
		H160::from_address(&address).map_err(|_| {
			ContractError::InvalidResponse(format!(
				"TXT record for {name} does not contain a valid N3 address"
			))
		})
	}

	/// Open an iterator of records under the registered second-level domain.
	pub async fn get_all_records(
		&self,
		name: &str,
	) -> Result<NeoIterator<'_, RecordState, P>, ContractError> {
		Self::check_name(name, false)?;
		let domain = name.to_owned();
		self.call_function_returning_iterator(
			Self::GET_ALL_RECORDS,
			vec![ContractParameter::string(name.into())],
			Arc::new(move |item| decode_record(&domain, item)),
		)
		.await
	}

	/// Read a bounded record list, closing the session even if decoding fails.
	/// A bare iterator without rows or a handle is checked once in the VM.
	/// A truncated prefix or traversal failure is never automatically replayed.
	pub async fn get_all_records_up_to(
		&self,
		name: &str,
		limit: usize,
		batch_size: usize,
	) -> Result<Vec<RecordState>, ContractError> {
		Self::check_name(name, false)?;
		super::iterator::collect_read_only_prefix(
			limit,
			batch_size,
			self.get_all_records(name),
			async |n| self.get_all_records_unwrapped(name, n).await,
		)
		.await
	}

	/// Read up to `max_items` records within the VM, without an RPC session.
	pub async fn get_all_records_unwrapped(
		&self,
		name: &str,
		max_items: usize,
	) -> Result<Vec<RecordState>, ContractError> {
		Self::check_name(name, false)?;
		self.call_function_and_unwrap_iterator(
			Self::GET_ALL_RECORDS,
			vec![ContractParameter::string(name.into())],
			max_items,
			|item| decode_record(name, item),
		)
		.await
	}

	/// Read a bounded list of root labels with the same session handling as
	/// [Self::get_all_records_up_to].
	pub async fn get_roots_up_to(
		&self,
		limit: usize,
		batch_size: usize,
	) -> Result<Vec<String>, ContractError> {
		super::iterator::collect_read_only_prefix(limit, batch_size, self.get_roots(), async |n| {
			self.get_roots_unwrapped(n).await
		})
		.await
	}

	/// Read up to `max_items` roots within the VM, without an RPC session.
	pub async fn get_roots_unwrapped(
		&self,
		max_items: usize,
	) -> Result<Vec<String>, ContractError> {
		self.call_function_and_unwrap_iterator(Self::ROOTS, vec![], max_items, decode_root)
			.await
	}

	/// Read the supported root labels using the node’s iterator.
	pub async fn get_roots(&self) -> Result<NeoIterator<'_, String, P>, ContractError> {
		self.call_function_returning_iterator(Self::ROOTS, vec![], Arc::new(decode_root))
			.await
	}

	pub async fn get_symbol(&self) -> Result<String, ContractError> {
		Ok("NNS".to_string())
	}

	pub async fn get_decimals(&self) -> Result<u8, ContractError> {
		Ok(0)
	}

	/// Check public availability. A false result can also mean the name
	/// requires committee approval. See [Self::get_registration_quote].
	pub async fn is_available(&self, name: &str) -> Result<bool, ContractError> {
		Self::check_name(name, false)?;
		let args = vec![ContractParameter::string(name.into())];
		self.call_function_returning_bool(Self::IS_AVAILABLE, args).await
	}

	/// Read the registered name, expiration and optional administrator from the
	/// NNS token properties. Accepts a domain such as `"alice.neo"` or its bytes.
	pub async fn get_name_state(&self, name: impl AsRef<[u8]>) -> Result<NameState, ContractError> {
		let requested = std::str::from_utf8(name.as_ref())
			.map_err(|_| ContractError::InvalidNeoName("Invalid UTF-8".into()))?;
		Self::check_name(requested, false)?;
		let args = vec![ContractParameter::byte_array(requested.as_bytes().to_vec())];
		let result = self.call_function_value(Self::PROPERTIES, args).await?;
		Self::decode_state(requested, result.result.stack)
	}

	fn decode_state(requested: &str, stack: Vec<StackItem>) -> Result<NameState, ContractError> {
		let mut properties = decode_nft_properties(stack)?;
		let name = properties
			.remove(Self::NAME_PROPERTY)
			.ok_or_else(|| ContractError::InvalidResponse("Missing name property".into()))?;
		let name = decode_vm_text(name, "NNS name")?;
		if name != requested {
			return Err(ContractError::InvalidResponse(
				"NNS name does not match the requested domain".into(),
			));
		}
		let expiration = properties
			.get(Self::EXPIRATION_PROPERTY)
			.ok_or_else(|| ContractError::InvalidResponse("Missing expiration property".into()))?;
		let expiration = decode_token_integer(expiration, "NNS expiration")?;
		let admin = match properties.get(Self::ADMIN_PROPERTY) {
			None | Some(StackItem::Null) => None,
			Some(item) => Some(item.as_hash160().ok_or_else(|| {
				ContractError::InvalidResponse("Invalid admin property type".into())
			})?),
		};
		Ok(NameState { name, expiration, admin })
	}
}

impl<'a, P: JsonRpcProvider + 'static> NeoNameService<'a, P> {
	/// Build a committee operation to add a root label.
	pub async fn add_root(&self, root: &str) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.build_change(NameServiceChange::AddRoot(root)).await
	}

	/// Build a committee proposal to replace the price schedule. The first
	/// entry is the default price in GAS base units. Subsequent indices
	/// correspond to label byte lengths and may use -1 for restricted names.
	pub async fn set_price(
		&self,
		prices: &[i64],
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.build_change(NameServiceChange::SetPrice(prices)).await
	}

	/// Build a registration for an available second-level domain.
	pub async fn register(
		&self,
		name: &str,
		owner: H160,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		if !self.is_available(name).await? {
			return Err(ContractError::DomainNameNotAvailable(name.to_owned()));
		}
		self.build_registration(name, owner).await
	}

	/// Build an unsigned registration without querying availability. This also
	/// works offline and for committee proposals. Check the owner's witness,
	/// any required committee approval, and the boolean result during simulation.
	pub async fn build_registration(
		&self,
		name: &str,
		owner: H160,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.build_change(NameServiceChange::Register { name, owner }).await
	}

	/// Build a change of administrator for a registered domain. The owner
	/// and new administrator must authorize this change. To remove an
	/// administrator use [Self::clear_admin] instead of a zero hash.
	pub async fn set_admin(
		&self,
		name: &str,
		admin: H160,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.change_admin(name, Some(admin)).await
	}

	/// Remove the administrator using VM null. The name owner must authorize this call.
	pub async fn clear_admin(
		&self,
		name: &str,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.change_admin(name, None).await
	}

	async fn change_admin(
		&self,
		name: &str,
		admin: Option<H160>,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.require_registered(name).await?;
		self.build_change(NameServiceChange::SetAdmin { name, admin }).await
	}

	/// Build a record update after checking syntax and the TXT byte limit.
	/// The deployed contract decides whether a particular IP range is allowed.
	pub async fn set_record(
		&self,
		name: &str,
		record_type: RecordType,
		data: &str,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.build_change(NameServiceChange::SetRecord { name, record_type, data })
			.await
	}

	/// Build a record deletion for a domain or subdomain.
	pub async fn delete_record(
		&self,
		name: &str,
		record_type: RecordType,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		self.build_change(NameServiceChange::DeleteRecord { name, record_type }).await
	}

	/// Build a renewal for one to ten years, subject to the on-chain expiration limit.
	pub async fn renew(
		&self,
		name: &str,
		years: u32,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		let builder = self.build_change(NameServiceChange::Renew { name, years }).await?;
		self.require_registered(name).await?;
		Ok(builder)
	}

	async fn require_registered(&self, name: &str) -> Result<(), ContractError> {
		let quote = self.get_registration_quote(name).await?;
		if quote.available {
			return Err(ContractError::DomainNameNotRegistered(name.into()));
		}
		// Restricted labels always report unavailable. Confirm that an active
		// token actually exists before preparing an owner operation.
		if quote.requires_committee() {
			self.get_name_state(name).await?;
		}
		Ok(())
	}
}

#[async_trait]
impl<'a, P: JsonRpcProvider> TokenTrait<'a, P> for NeoNameService<'a, P> {
	fn total_supply(&self) -> Option<u64> {
		// Query the current number of registered names instead of caching it.
		None
	}

	fn set_total_supply(&mut self, _total_supply: u64) {
		// The number of registered names can change between reads.
	}

	fn decimals(&self) -> Option<u8> {
		Some(0)
	}

	fn set_decimals(&mut self, _decimals: u8) {
		// NNS doesn't have a decimals concept
		// This setter is intentionally ignored because NNS is not a fungible token
	}

	fn symbol(&self) -> Option<String> {
		Some("NNS".to_string())
	}

	fn set_symbol(&mut self, _symbol: String) {
		// NNS doesn't have a symbol concept
		// This setter is intentionally ignored because NNS is not a fungible token
	}

	async fn resolve_nns_text_record(&self, name: &NNSName) -> Result<H160, ContractError> {
		self.resolve_address(name.name()).await
	}
}

impl<'a, P: JsonRpcProvider> SmartContractTrait<'a> for NeoNameService<'a, P> {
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

impl<'a, P: JsonRpcProvider> NonFungibleTokenTrait<'a, P> for NeoNameService<'a, P> {}

#[cfg(test)]
mod tests;
