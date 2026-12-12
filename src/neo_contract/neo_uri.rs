//! N3 payment requests using the [NEP-9](https://github.com/neo-project/proposals/blob/master/nep-9.mediawiki)
//! address, asset and amount fields. Additional attributes are not applied to transactions.

use crate::{
	neo_builder::{AccountSigner, TransactionBuilder},
	neo_clients::{JsonRpcProvider, RpcClient},
	neo_contract::{
		ContractError, FungibleTokenContract, FungibleTokenTrait, GasToken, NeoToken, TokenTrait,
	},
	neo_protocol::Account,
	neo_types::{
		ScriptHash, ScriptHashExtension,
		serde_with_utils::{serialize_script_hash_option, serialize_url_option},
	},
	sdk::{DecimalAmount, Token},
};
use getset::Getters;
use num_bigint::BigInt;
use primitive_types::H160;
use reqwest::Url;
use serde::{Deserialize, Serialize, Serializer};
use std::str::FromStr;

/// Keep the integral view for the existing getter and JSON representation.
/// Never expose a truncated value for fractional payments.
#[derive(Debug, Clone, PartialEq)]
struct PaymentAmount {
	text: String,
	whole: Option<u64>,
}

impl From<u64> for PaymentAmount {
	fn from(amount: u64) -> Self {
		Self { text: amount.to_string(), whole: Some(amount) }
	}
}

impl PaymentAmount {
	fn parse(value: &str) -> Result<Self, ContractError> {
		let invalid = || ContractError::InvalidArgError("Invalid payment amount".into());
		let (whole, fraction) = match value.split_once('.') {
			Some((_, "")) => return Err(invalid()),
			Some((whole, fraction)) => (whole, fraction.trim_end_matches('0')),
			None => (value, ""),
		};
		if whole.is_empty() || !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit()) {
			return Err(invalid());
		}
		let whole = whole.trim_start_matches('0');
		let whole = if whole.is_empty() { "0" } else { whole };
		// VM integers are signed and at most 32 bytes. Token scales fit in u8.
		if whole.len() > 77 || fraction.len() > usize::from(u8::MAX) {
			return Err(invalid());
		}
		if fraction.is_empty() {
			Ok(Self { text: whole.into(), whole: whole.parse().ok() })
		} else {
			Ok(Self { text: format!("{whole}.{fraction}"), whole: None })
		}
	}

	fn base_units(&self, decimals: u8) -> Result<BigInt, ContractError> {
		let amount = DecimalAmount::parse(&self.text, decimals)
			.map_err(|e| ContractError::InvalidArgError(format!("Invalid payment amount: {e}")))?;
		amount.raw_vm_integer().ok_or_else(|| {
			ContractError::InvalidArgError("Payment exceeds the Neo VM integer range".into())
		})
	}
}

impl Serialize for PaymentAmount {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		match self.whole {
			Some(amount) => serializer.serialize_u64(amount),
			None => serializer.serialize_str(&self.text),
		}
	}
}

impl<'de> Deserialize<'de> for PaymentAmount {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		#[serde(untagged)]
		enum Input {
			Whole(u64),
			Exact(String),
		}
		match Input::deserialize(deserializer)? {
			Input::Whole(amount) => Ok(amount.into()),
			Input::Exact(text) => Self::parse(&text).map_err(serde::de::Error::custom),
		}
	}
}

/// An N3 transfer request. Parsing and building a script do not sign or broadcast it.
/// Use [Self::amount_str] to display the exact amount, including fractional units.
/// Native token precision is known locally. For custom tokens, attach an RPC client
/// with [Self::with_provider] before calling [Self::build_transfer_from].
#[derive(Debug, Clone, Serialize, Getters)]
pub struct NeoURI<'a, P: JsonRpcProvider> {
	#[serde(skip_serializing_if = "Option::is_none", serialize_with = "serialize_url_option")]
	#[getset(get = "pub")]
	uri: Option<Url>,
	#[serde(
		skip_serializing_if = "Option::is_none",
		serialize_with = "serialize_script_hash_option"
	)]
	#[getset(get = "pub")]
	recipient: Option<ScriptHash>,
	#[serde(
		skip_serializing_if = "Option::is_none",
		serialize_with = "serialize_script_hash_option"
	)]
	#[getset(get = "pub")]
	token: Option<ScriptHash>,
	#[serde(skip_serializing_if = "Option::is_none")]
	amount: Option<PaymentAmount>,
	#[serde(skip)]
	provider: Option<&'a RpcClient<P>>,
}

impl<'de, P: JsonRpcProvider> Deserialize<'de> for NeoURI<'_, P> {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		struct Fields {
			uri: Option<String>,
			recipient: Option<String>,
			token: Option<String>,
			amount: Option<PaymentAmount>,
		}
		let Fields { uri, recipient, token, amount } = Fields::deserialize(deserializer)?;
		let parse_hash = |text: String| {
			Self::parse_payment_hash(&text)
				.ok_or_else(|| serde::de::Error::custom("Expected a 20-byte payment script hash"))
		};
		let recipient = recipient.map(parse_hash).transpose()?;
		let token = token.map(parse_hash).transpose()?;
		if let Some(url) = uri {
			let parsed = Self::from_uri(&url).map_err(serde::de::Error::custom)?;
			if (recipient.is_some() && recipient != parsed.recipient)
				|| (token.is_some() && token != parsed.token)
				|| (amount.is_some() && amount != parsed.amount)
			{
				return Err(serde::de::Error::custom("Payment fields conflict with the URI"));
			}
			return Ok(parsed);
		}
		Ok(Self { uri: None, recipient, token, amount, provider: None })
	}
}

impl<'a, P: JsonRpcProvider> NeoURI<'a, P> {
	pub fn new(provider: Option<&'a RpcClient<P>>) -> Self {
		Self { uri: None, recipient: None, token: None, amount: None, provider }
	}

	/// Attach a client to a parsed or deserialized request.
	pub fn with_provider<'b>(self, provider: &'b RpcClient<P>) -> NeoURI<'b, P> {
		NeoURI {
			uri: self.uri,
			recipient: self.recipient,
			token: self.token,
			amount: self.amount,
			provider: Some(provider),
		}
	}

	// Short hashes must never be implicitly padded on a payment request.
	fn parse_payment_hash(value: &str) -> Option<ScriptHash> {
		let hex = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")).unwrap_or(value);
		if hex.len() != 40 {
			return None;
		}
		H160::from_str(hex).ok()
	}

	fn parse_token(value: &str) -> Result<ScriptHash, ContractError> {
		if value.eq_ignore_ascii_case("neo") {
			return Ok(Token::NEO.contract_hash());
		}
		if value.eq_ignore_ascii_case("gas") {
			return Ok(Token::GAS.contract_hash());
		}
		if let Some(hash) = Self::parse_payment_hash(value) {
			return Ok(hash);
		}
		// Older SDK versions wrote the 20 raw hash bytes as Base58.
		let mut bytes = [0; 20];
		if (20..=28).contains(&value.len()) && bs58::decode(value).onto(&mut bytes) == Ok(20) {
			return Ok(H160(bytes));
		}
		Err(ContractError::InvalidArgError("Invalid asset".into()))
	}

	/// Parse a payment URI. Duplicate asset or amount fields are ambiguous.
	pub fn from_uri(uri_string: &str) -> Result<Self, ContractError> {
		if uri_string.chars().any(|c| c.is_control() || c.is_whitespace()) {
			return Err(ContractError::InvalidArgError(
				"Unexpected whitespace in payment URI".into(),
			));
		}
		let url = Url::parse(uri_string)
			.map_err(|e| ContractError::InvalidNeoName(format!("Invalid NEP-9 URI: {e}")))?;
		Self::parse_url(url)
	}

	fn parse_url(url: Url) -> Result<Self, ContractError> {
		if url.scheme() != "neo" || !url.cannot_be_a_base() || url.fragment().is_some() {
			return Err(ContractError::InvalidNeoName("Invalid NEP-9 URI".into()));
		}
		let mut request = Self::new(None);
		request.recipient = Some(
			ScriptHash::from_address(url.path())
				.map_err(|_| ContractError::InvalidArgError("Invalid recipient address".into()))?,
		);
		for (key, value) in url.query_pairs() {
			if key.is_empty() || value.is_empty() {
				return Err(ContractError::InvalidArgError("Empty payment field".into()));
			}
			match key.as_ref() {
				"asset" if request.token.is_none() => {
					request.token = Some(Self::parse_token(&value)?)
				},
				"amount" if request.amount.is_none() => {
					request.amount = Some(PaymentAmount::parse(&value)?)
				},
				"asset" | "amount" => {
					return Err(ContractError::InvalidArgError(format!("Duplicate {key} field")));
				},
				_ => {},
			}
		}
		request.uri = Some(url);
		Ok(request)
	}

	/// The original or last built URI. Editing a field clears this cached value.
	pub fn uri_string(&self) -> Option<String> {
		self.uri.as_ref().map(ToString::to_string)
	}

	pub fn recipient_address(&self) -> Option<String> {
		self.recipient.as_ref().map(H160::to_address)
	}

	pub fn token_string(&self) -> Option<String> {
		self.token.map(|token| match token.0 {
			Token::NEO_HASH => "neo".into(),
			Token::GAS_HASH => "gas".into(),
			_ => format!("{token:x}"),
		})
	}

	/// Returns the exact whole amount when representable as u64.
	/// Use [Self::amount_str] for fractional or larger amounts.
	pub fn amount(&self) -> &Option<u64> {
		self.amount.as_ref().map_or(&None, |amount| &amount.whole)
	}

	/// The normalized decimal amount in token units, without floating-point rounding.
	pub fn amount_str(&self) -> Option<&str> {
		self.amount.as_ref().map(|amount| amount.text.as_str())
	}

	/// Replace the payment details atomically, retaining the attached client.
	pub fn try_set_uri(&mut self, url: Url) -> Result<&mut Self, ContractError> {
		let mut replacement = Self::parse_url(url)?;
		replacement.provider = self.provider;
		*self = replacement;
		Ok(self)
	}

	/// Use [Self::try_set_uri] to handle invalid input. None clears only the cached text.
	pub fn set_uri(&mut self, url: Option<Url>) -> &mut Self {
		if let Some(url) = url {
			if let Err(error) = self.try_set_uri(url) {
				tracing::warn!(%error, "Invalid payment URI ignored");
			}
		} else {
			self.uri = None;
		}
		self
	}

	pub fn set_recipient(&mut self, recipient: Option<ScriptHash>) -> &mut Self {
		self.uri = None;
		self.recipient = recipient;
		self
	}

	pub fn set_token(&mut self, token: Option<ScriptHash>) -> &mut Self {
		self.uri = None;
		self.token = token;
		self
	}

	pub fn set_amount(&mut self, amount: Option<u64>) -> &mut Self {
		self.uri = None;
		self.amount = amount.map(PaymentAmount::from);
		self
	}

	/// Set an exact decimal payment amount. Token precision is checked at script construction.
	pub fn set_amount_str(&mut self, text: &str) -> Result<&mut Self, ContractError> {
		self.amount = Some(PaymentAmount::parse(text)?);
		self.uri = None;
		Ok(self)
	}

	pub fn try_set_token_str(&mut self, token: &str) -> Result<&mut Self, ContractError> {
		Ok(self.set_token(Some(Self::parse_token(token)?)))
	}

	/// Legacy setter. An invalid string clears the asset. Prefer [Self::try_set_token_str].
	pub fn token_str(&mut self, token_str: &str) {
		if let Err(error) = self.try_set_token_str(token_str) {
			self.set_token(None);
			tracing::warn!(%error, "Invalid asset string");
		}
	}

	/// Build a URI from the current recipient, asset and amount.
	pub fn build_uri(&mut self) -> Result<Url, ContractError> {
		let recipient = self
			.recipient_address()
			.ok_or_else(|| ContractError::InvalidStateError("No recipient set".into()))?;
		let mut url = Url::parse(&format!("neo:{recipient}"))
			.map_err(|e| ContractError::InvalidArgError(format!("Invalid NEP-9 URI: {e}")))?;
		if let Some(asset) = self.token_string() {
			url.query_pairs_mut().append_pair("asset", &asset);
		}
		if let Some(amount) = self.amount_str() {
			url.query_pairs_mut().append_pair("amount", amount);
		}
		self.uri = Some(url.clone());
		Ok(url)
	}
}

impl<P: JsonRpcProvider + 'static> NeoURI<'_, P> {
	/// Prepare a transfer using the token's exact decimal scale.
	/// A client is required for custom token metadata and for signing online.
	pub async fn build_transfer_from(
		&self,
		sender: &Account,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		let recipient = self
			.recipient
			.ok_or_else(|| ContractError::InvalidStateError("Recipient not set".into()))?;
		let amount = self
			.amount
			.as_ref()
			.ok_or_else(|| ContractError::InvalidStateError("Amount not set".into()))?;
		let token = self
			.token
			.ok_or_else(|| ContractError::InvalidStateError("Token not set".into()))?;
		let mut contract = FungibleTokenContract::new(&token, self.provider);
		let decimals = match token.0 {
			Token::NEO_HASH => NeoToken::<P>::DECIMALS,
			Token::GAS_HASH => GasToken::<P>::DECIMALS,
			_ => contract.get_decimals().await?,
		};
		let units = amount.base_units(decimals)?;
		let script = contract
			.build_transfer_script_exact(&sender.get_script_hash(), &recipient, units, None)
			.await?;
		let builder = match self.provider {
			Some(provider) => TransactionBuilder::with_client(provider),
			None => TransactionBuilder::new(),
		};
		let signer = AccountSigner::called_by_entry(sender)
			.map_err(|err| ContractError::RuntimeError(err.to_string()))?;
		builder
			.set_script(Some(script))
			.set_signers(vec![signer.into()])
			.map_err(|err| ContractError::RuntimeError(err.to_string()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		neo_builder::{ScriptBuilder, ScriptBuilderExt},
		neo_types::{ContractParameter, ContractParameterExt},
	};
	use crate::{neo_clients::MockProvider, sdk::Token};
	use serde_json::json;

	const ADDRESS: &str = "NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP";
	type Request = NeoURI<'static, MockProvider>;

	#[test]
	fn payment_uri_rejects_ambiguous_fields() {
		for query in [
			"amount=2&amount=1",
			"asset=gas&asset=neo",
			"amount=1&%61mount=2",
			"asset=gas&amount=1&note=x#amount=3",
		] {
			assert!(Request::from_uri(&format!("neo:{ADDRESS}?{query}")).is_err(), "{query}");
		}
	}

	#[test]
	fn payment_uri_serializes_optional_fields_and_detects_conflicts() {
		for query in ["", "?asset=gas", "?amount=3", "?asset=neo&amount=1"] {
			let url = format!("neo:{ADDRESS}{query}");
			let request = Request::from_uri(&url).unwrap();
			let value = serde_json::to_value(&request).unwrap();
			let copy: Request = serde_json::from_value(value).unwrap();
			assert_eq!(copy.uri_string(), Some(url));
			assert_eq!(copy.recipient(), request.recipient());
		}
		let mut value = serde_json::to_value(
			Request::from_uri(&format!("neo:{ADDRESS}?asset=neo&amount=4")).unwrap(),
		)
		.unwrap();
		value["amount"] = json!(5);
		assert!(serde_json::from_value::<Request>(value).is_err());
	}

	#[test]
	fn payment_uri_json_rejects_truncated_hashes() {
		for input in ["", "0x", "01", "0x1234", "0x0x0000000000000000000000000000000000000001"] {
			for field in ["recipient", "token"] {
				let value = json!({ (field): input });
				assert!(serde_json::from_value::<Request>(value).is_err(), "{field}: {input:?}");
			}
		}
		let hash = H160::from_low_u64_be(1);
		for input in [format!("{hash:x}"), format!("{hash:#x}")] {
			let value = json!({ "recipient": input, "token": input });
			let request: Request = serde_json::from_value(value).unwrap();
			assert_eq!(request.recipient(), &Some(hash));
			assert_eq!(request.token(), &Some(hash));
		}
	}

	#[test]
	fn payment_uri_json_rejects_whitespace_before_url_normalization() {
		for url in [format!(" neo:{ADDRESS}"), format!("neo:{ADDRESS}?amount=1\n2")] {
			assert!(Request::from_uri(&url).is_err());
			assert!(serde_json::from_value::<Request>(json!({"uri": url})).is_err());
		}
	}

	#[test]
	fn payment_uri_invalidates_cached_text_when_edited() {
		let mut request = Request::from_uri(&format!("neo:{ADDRESS}?asset=gas&amount=2")).unwrap();
		request.set_amount(Some(3));
		assert!(request.uri().is_none());
		assert_eq!(
			request.build_uri().unwrap().as_str(),
			format!("neo:{ADDRESS}?asset=gas&amount=3")
		);
		request.set_token(Some(Token::NEO.contract_hash()));
		assert!(request.uri_string().is_none());
	}

	#[test]
	fn payment_uri_writes_hex_and_reads_legacy_base58_assets() {
		let hash = H160::repeat_byte(0x23);
		let mut request =
			Request::from_uri(&format!("neo:{ADDRESS}?asset={}", hash.to_bs58_string())).unwrap();
		assert_eq!(request.token(), &Some(hash));
		assert_eq!(request.build_uri().unwrap().as_str(), format!("neo:{ADDRESS}?asset={hash:x}"));
	}

	#[test]
	fn payment_uri_preserves_decimal_text_and_legacy_integer_json() {
		let mut request =
			Request::from_uri(&format!("neo:{ADDRESS}?asset=GAS&amount=0001%2E2300")).unwrap();
		assert_eq!(request.amount_str(), Some("1.23"));
		assert_eq!(request.amount(), &None);
		let json = serde_json::to_value(&request).unwrap();
		assert_eq!(json["amount"], "1.23");
		let copy: Request = serde_json::from_value(json).unwrap();
		assert_eq!(copy.amount_str(), request.amount_str());
		request.set_amount_str("1.0").unwrap();
		assert_eq!(request.amount(), &Some(1));
		assert_eq!(serde_json::to_value(&request).unwrap()["amount"], 1);
		assert_eq!(
			request.build_uri().unwrap().as_str(),
			format!("neo:{ADDRESS}?asset=gas&amount=1")
		);
		for text in ["", " ", "0.1.3", "1.", ".25", "-1", "1e8", "+2", "NaN", "1,2", "0. 0"] {
			assert!(request.set_amount_str(text).is_err(), "{text}");
			assert_eq!(request.amount(), &Some(1));
		}
		assert!(request.try_set_token_str("invalid").is_err());
		assert_eq!(request.token(), &Some(Token::GAS.contract_hash()));
		assert!(request.try_set_uri(Url::parse("https://example.org/").unwrap()).is_err());
		assert_eq!(request.token(), &Some(Token::GAS.contract_hash()));
		request
			.try_set_uri(Url::parse(&format!("neo:{ADDRESS}?asset=neo")).unwrap())
			.unwrap();
		assert_eq!(request.amount_str(), None);
		assert_eq!(request.token(), &Some(Token::NEO.contract_hash()));
	}

	#[tokio::test]
	async fn payment_uri_enforces_precision_and_vm_integer_bounds() {
		let sender = Account::from(H160::repeat_byte(0x42));
		let max = (BigInt::from(1) << 255usize) - 1u8;
		let mut request =
			Request::from_uri(&format!("neo:{ADDRESS}?asset=neo&amount={max}")).unwrap();
		assert!(request.build_transfer_from(&sender).await.is_ok());
		request.set_amount_str(&(max + 1u8).to_string()).unwrap();
		assert!(matches!(
			request.build_transfer_from(&sender).await,
			Err(ContractError::InvalidArgError(_))
		));
		for (token, text) in [("neo", "0.5"), ("gas", "0.000000001")] {
			request.try_set_token_str(token).unwrap().set_amount_str(text).unwrap();
			assert!(matches!(
				request.build_transfer_from(&sender).await,
				Err(ContractError::InvalidArgError(_))
			));
		}
	}

	#[tokio::test]
	async fn payment_uri_attaches_a_provider_for_custom_token_precision() {
		let sender = Account::from(H160::repeat_byte(0x42));
		let token = H160::repeat_byte(0x26);
		let request =
			Request::from_uri(&format!("neo:{ADDRESS}?asset=0x{token:x}&amount=12.34")).unwrap();
		assert!(matches!(
			request.build_transfer_from(&sender).await,
			Err(ContractError::ProviderNotSet(_))
		));
		let provider = MockProvider::new();
		let client = RpcClient::new(provider.clone());
		provider.push_result(
			"invokefunction",
			json!({
				"script":"","state":"HALT","gasconsumed":"0",
				"stack":[{"type":"Integer","value":"2"}]
			}),
		);
		let request = request.with_provider(&client);
		let tx = request.build_transfer_from(&sender).await.unwrap();
		assert!(tx.client.is_some());
		let expected = ScriptBuilder::new()
			.contract_call(
				&token,
				"transfer",
				&[
					ContractParameter::h160(&sender.get_script_hash()),
					ContractParameter::h160(&ScriptHash::from_address(ADDRESS).unwrap()),
					ContractParameter::integer(1234.into()),
					ContractParameter::any(),
				],
				None,
			)
			.unwrap()
			.to_bytes();
		assert_eq!(tx.script(), &Some(expected));
		let requests = provider.take_requests();
		assert_eq!(requests.len(), 1);
		assert_eq!(requests[0].1[1], "decimals");
	}

	#[tokio::test]
	async fn payment_uri_builds_exact_native_transfers_offline() {
		let sender = Account::from(H160::repeat_byte(0x42));
		for (asset, token, amount, units) in [
			("neo", Token::NEO, "1.0", 1i64),
			("gas", Token::GAS, "0.1", 10_000_000),
			("gas", Token::GAS, "0.00000001", 1),
			("gas", Token::GAS, "20", 2_000_000_000),
		] {
			let request =
				Request::from_uri(&format!("neo:{ADDRESS}?asset={asset}&amount={amount}")).unwrap();
			let tx = request.build_transfer_from(&sender).await.unwrap();
			let expected = ScriptBuilder::new()
				.contract_call(
					&token.contract_hash(),
					"transfer",
					&[
						ContractParameter::h160(&sender.get_script_hash()),
						ContractParameter::h160(&ScriptHash::from_address(ADDRESS).unwrap()),
						ContractParameter::integer(units.into()),
						ContractParameter::any(),
					],
					None,
				)
				.unwrap()
				.to_bytes();
			assert_eq!(tx.script(), &Some(expected));
			assert_eq!(tx.signers().len(), 1);
		}
	}
}
