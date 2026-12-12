use super::{
	ContractError, ContractParameter, ContractParameterExt, H160, JsonRpcProvider, NNSName,
	NNSRoot, NeoNameService, RecordType, SmartContractTrait, StackItem, TransactionBuilder,
	decode_token_integer,
};
use crate::neo_builder::Signer;

/// A single NeoNS operation. The same arguments drive offline construction
/// and simulation. Neither operation signs or submits a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameServiceChange<'a> {
	/// Add a root label with committee authorization.
	AddRoot(&'a str),
	/// Replace the entire price list in GAS base units. Index zero is
	/// the default. Use -1 at a nonzero index to require committee approval.
	SetPrice(&'a [i64]),
	/// Register a second-level name with the owner's authorization.
	Register { name: &'a str, owner: H160 },
	/// Extend an active registration by one to ten years.
	Renew { name: &'a str, years: u32 },
	/// The owner and new administrator must authorize an assignment.
	/// Use `None` to remove the administrator with the owner's authorization.
	SetAdmin { name: &'a str, admin: Option<H160> },
	/// Store a record under the domain or one of its subdomains.
	SetRecord { name: &'a str, record_type: RecordType, data: &'a str },
	/// Remove one stored record.
	DeleteRecord { name: &'a str, record_type: RecordType },
}

/// A successful simulation of one NeoNS change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameServicePreview {
	/// Exact invocation script sent to the node.
	pub script: Vec<u8>,
	/// Execution cost in GAS base units. Excludes the network fee.
	pub gas_consumed: i64,
	/// New expiration returned by `renew`, in the contract's original units.
	pub expiration: Option<u64>,
}

impl<P: JsonRpcProvider + 'static> NeoNameService<'_, P> {
	fn change_args(
		change: NameServiceChange<'_>,
	) -> Result<(&'static str, Vec<ContractParameter>), ContractError> {
		use NameServiceChange::*;
		let string = |s: &str| ContractParameter::string(s.into());
		Ok(match change {
			AddRoot(root) => {
				NNSRoot::validate(root)
					.map_err(|e| ContractError::InvalidNeoNameServiceRoot(e.to_string()))?;
				(Self::ADD_ROOT, vec![string(root)])
			},
			SetPrice(prices) => {
				if prices.is_empty() {
					return Err(ContractError::InvalidArgError(
						"NeoNS requires a default price".into(),
					));
				}
				let mut values = Vec::with_capacity(prices.len());
				for (index, &price) in prices.iter().enumerate() {
					let min = if index == 0 { 0 } else { -1 };
					if !(min..=Self::MAX_ANNUAL_PRICE).contains(&price) {
						return Err(ContractError::InvalidArgError(format!(
							"NeoNS price at index {index} must be between {min} and {} GAS base units",
							Self::MAX_ANNUAL_PRICE
						)));
					}
					values.push(ContractParameter::integer(price.into()));
				}
				(Self::SET_PRICE, vec![ContractParameter::array(values)])
			},
			Register { name, owner } => {
				Self::check_name(name, false)?;
				(Self::REGISTER, vec![string(name), ContractParameter::h160(&owner)])
			},
			Renew { name, years } => {
				if !(1..=10).contains(&years) {
					return Err(ContractError::InvalidArgError(
						"Renewal must be between 1 and 10 years".into(),
					));
				}
				Self::check_name(name, false)?;
				(Self::RENEW, vec![string(name), ContractParameter::integer(years.into())])
			},
			SetAdmin { name, admin } => {
				Self::check_name(name, false)?;
				let value =
					admin.as_ref().map_or_else(ContractParameter::any, ContractParameter::h160);
				(Self::SET_ADMIN, vec![string(name), value])
			},
			SetRecord { name, record_type, data } => {
				Self::check_name(name, true)?;
				let valid = match record_type {
					RecordType::TXT => data.len() <= 255,
					RecordType::CNAME => NNSName::validate(data, true).is_ok(),
					RecordType::A => data.parse::<std::net::Ipv4Addr>().is_ok(),
					RecordType::AAAA => {
						!data.contains('.') && data.parse::<std::net::Ipv6Addr>().is_ok()
					},
				};
				if !valid {
					return Err(ContractError::InvalidArgError(format!(
						"Invalid {record_type} record data"
					)));
				}
				let mut args = Self::record_args(name, record_type);
				args.push(string(data));
				(Self::SET_RECORD, args)
			},
			DeleteRecord { name, record_type } => {
				Self::check_name(name, true)?;
				(Self::DELETE_RECORD, Self::record_args(name, record_type))
			},
		})
	}

	/// Validate local inputs and build an unsigned transaction offline.
	/// This skips availability, ownership and expiration checks. Use
	/// [Self::preview_change] to test execution against the selected network.
	pub async fn build_change(
		&self,
		change: NameServiceChange<'_>,
	) -> Result<TransactionBuilder<'_, P>, ContractError> {
		let (method, args) = Self::change_args(change)?;
		self.invoke_function(method, args).await
	}

	/// Simulate one change in a single RPC with the supplied signer context.
	/// Explicit registration rejection returns [ContractError::DomainNameNotAvailable].
	/// Neither signer ownership nor inclusion in a future block is guaranteed.
	pub async fn preview_change(
		&self,
		change: NameServiceChange<'_>,
		signers: &[Signer],
	) -> Result<NameServicePreview, ContractError> {
		let (method, args) = Self::change_args(change)?;
		let script = self.build_invoke_function_script(method, args).await?;
		let result = self.call_script_value(&script, signers).await?;
		let invalid =
			|| ContractError::InvalidResponse(format!("Unexpected NeoNS {method} result"));
		let expiration = match (change, result.stack.as_slice()) {
			(NameServiceChange::Register { .. }, [StackItem::Boolean(true)]) => None,
			(NameServiceChange::Register { name, .. }, [StackItem::Boolean(false)]) => {
				return Err(ContractError::DomainNameNotAvailable(name.into()));
			},
			(NameServiceChange::Renew { .. }, [value]) => {
				let timestamp: u64 = decode_token_integer(value, "NeoNS renewal expiration")?;
				if timestamp == 0 {
					return Err(invalid());
				}
				Some(timestamp)
			},
			(NameServiceChange::Renew { .. } | NameServiceChange::Register { .. }, _) => {
				return Err(invalid());
			},
			(_, [] | [StackItem::Null]) => None,
			_ => return Err(invalid()),
		};
		let gas_consumed = result
			.gas_consumed_units()
			.map_err(|e| ContractError::InvalidResponse(e.to_string()))?
			.ok_or_else(|| ContractError::InvalidResponse("Missing NeoNS execution cost".into()))?;
		Ok(NameServicePreview { script, gas_consumed, expiration })
	}
}
