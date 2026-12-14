//! Fixed-scale non-negative decimal token amount representation.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Exact token amount represented as a non-negative integer with an implied decimal scale.
///
/// Neo N3 NEP-17 balances are returned as raw integers (base units). This type keeps the raw
/// amount exact and provides safe, deterministic formatting without floating-point rounding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DecimalAmount {
	raw: String,
	decimals: u8,
}

impl<'de> Deserialize<'de> for DecimalAmount {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: serde::Deserializer<'de>,
	{
		#[derive(Deserialize)]
		struct DecimalAmountRepr {
			raw: String,
			decimals: u8,
		}

		let value = DecimalAmountRepr::deserialize(deserializer)?;
		Self::try_from_raw(value.raw, value.decimals).map_err(serde::de::Error::custom)
	}
}

/// Reasons [`DecimalAmount::parse`] can reject a string input.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecimalAmountParseError {
	/// The supplied input was empty after trimming whitespace.
	Empty,
	/// The input started with `-`; negative balances are not representable.
	NegativeNotAllowed,
	/// The input did not match the expected `<digits>[.<digits>]` shape.
	InvalidFormat,
	/// The input contained a non-digit, non-`.` character.
	InvalidCharacter,
	/// The fractional part contained more digits than the declared `decimals` allow.
	TooManyFractionalDigits {
		/// How many fractional digits the input supplied.
		provided: usize,
		/// How many fractional digits are allowed (== the token's `decimals`).
		allowed: u8,
	},
}

impl fmt::Display for DecimalAmountParseError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Empty => f.write_str("amount is empty"),
			Self::NegativeNotAllowed => f.write_str("amount must be non-negative"),
			Self::InvalidFormat => f.write_str("invalid amount format"),
			Self::InvalidCharacter => f.write_str("amount contains invalid characters"),
			Self::TooManyFractionalDigits { provided, allowed } => {
				write!(f, "too many fractional digits: provided {}, allowed {}", provided, allowed)
			},
		}
	}
}

impl std::error::Error for DecimalAmountParseError {}

impl DecimalAmount {
	/// Try to create an amount from a raw (base-unit) integer string and a decimal scale.
	///
	/// `raw` must be a non-negative base-10 integer. Surrounding whitespace and a leading `+`
	/// are accepted, and leading zeros are normalized.
	pub fn try_from_raw(
		raw: impl Into<String>,
		decimals: u8,
	) -> Result<Self, DecimalAmountParseError> {
		let owned = raw.into();
		let raw = owned.trim();
		if raw.is_empty() {
			return Err(DecimalAmountParseError::Empty);
		}
		if raw.starts_with('-') {
			return Err(DecimalAmountParseError::NegativeNotAllowed);
		}

		let raw = raw.strip_prefix('+').unwrap_or(raw);
		if raw.is_empty() {
			return Err(DecimalAmountParseError::InvalidFormat);
		}
		if !raw.chars().all(|c| c.is_ascii_digit()) {
			return Err(DecimalAmountParseError::InvalidCharacter);
		}

		let raw = raw.trim_start_matches('0');
		let raw = if raw.is_empty() { "0" } else { raw };
		// Reuse the allocation for canonical wire values.
		let raw = if raw.len() == owned.len() { owned } else { raw.to_owned() };
		Ok(Self { raw, decimals })
	}

	/// Create an amount from a raw (base-unit) integer string and a decimal scale.
	///
	/// `raw` must be a non-negative base-10 integer. Prefer [`Self::try_from_raw`] when the
	/// value comes from an RPC response, cache, configuration, or user input. Malformed input
	/// produces zero here for backward compatibility with this deprecated constructor.
	#[deprecated(note = "use DecimalAmount::try_from_raw to handle malformed input")]
	pub fn from_raw(raw: impl Into<String>, decimals: u8) -> Self {
		Self::try_from_raw(raw, decimals)
			.unwrap_or_else(|_| Self { raw: "0".to_string(), decimals })
	}

	/// Parse a human-formatted decimal string into base units with a fixed `decimals` scale.
	///
	/// Examples:
	/// - `decimals = 8`, `"50.5"` -> raw `"5050000000"`
	/// - `decimals = 0`, `"10"` -> raw `"10"`
	pub fn parse(amount: &str, decimals: u8) -> Result<Self, DecimalAmountParseError> {
		let amount = amount.trim();
		if amount.is_empty() {
			return Err(DecimalAmountParseError::Empty);
		}
		if amount.starts_with('-') {
			return Err(DecimalAmountParseError::NegativeNotAllowed);
		}
		let amount = amount.strip_prefix('+').unwrap_or(amount);
		if amount.is_empty() || !amount.chars().any(|c| c.is_ascii_digit()) {
			return Err(DecimalAmountParseError::InvalidFormat);
		}

		let mut iter = amount.split('.');
		let whole = iter.next().unwrap_or("");
		let frac = iter.next();
		if iter.next().is_some() {
			return Err(DecimalAmountParseError::InvalidFormat);
		}

		let whole = if whole.is_empty() { "0" } else { whole };
		let frac = frac.unwrap_or("");

		if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
			return Err(DecimalAmountParseError::InvalidCharacter);
		}

		let scale = usize::from(decimals);
		// Both parts contain only ASCII digits, so the byte index is valid.
		let (fraction, excess) = frac.split_at(frac.len().min(scale));
		if excess.bytes().any(|b| b != b'0') {
			return Err(DecimalAmountParseError::TooManyFractionalDigits {
				provided: frac.len(),
				allowed: decimals,
			});
		}
		// Build the canonical base units once, without formatting and
		// reparsing them. Leading fractional zeros matter after a whole part.
		let padding = scale - fraction.len();
		let whole = whole.trim_start_matches('0');
		let fraction = if whole.is_empty() { fraction.trim_start_matches('0') } else { fraction };
		if whole.is_empty() && fraction.is_empty() {
			return Ok(Self { raw: "0".into(), decimals });
		}
		let mut raw = String::with_capacity(whole.len() + fraction.len() + padding);
		raw.push_str(whole);
		raw.push_str(fraction);
		raw.extend(std::iter::repeat_n('0', padding));
		Ok(Self { raw, decimals })
	}

	/// Raw base-unit integer as a base-10 string.
	pub fn raw(&self) -> &str {
		&self.raw
	}

	/// Decimal scale (number of fractional digits).
	pub fn decimals(&self) -> u8 {
		self.decimals
	}

	/// Format as a fixed-scale decimal string (always prints exactly `decimals` fractional digits).
	pub fn to_fixed_string(&self) -> String {
		self.to_string()
	}

	/// Returns `true` when the underlying raw amount is zero.
	#[must_use]
	pub fn is_zero(&self) -> bool {
		self.raw == "0"
	}

	/// Convert base units to a non-negative Neo N3 VM integer.
	/// Returns `None` above `2^255 - 1`. The decimal itself remains usable
	/// for larger aggregates or balances on other networks.
	#[must_use]
	pub fn raw_vm_integer(&self) -> Option<num_bigint::BigInt> {
		// Bound conversion work even for arbitrarily long user input.
		if self.raw.len() > 77 {
			return None;
		}
		let units = self.raw.parse::<num_bigint::BigInt>().ok()?;
		crate::neo_contract::is_valid_transfer_amount(&units).then_some(units)
	}

	/// Convert raw base-units to `u64` when it fits.
	#[must_use]
	pub fn raw_u64(&self) -> Option<u64> {
		self.raw.parse::<u64>().ok()
	}

	/// Convert raw base-units to `u128` when it fits.
	#[must_use]
	pub fn raw_u128(&self) -> Option<u128> {
		self.raw.parse::<u128>().ok()
	}

	/// Convert raw base-units to `i64` when it fits (useful for Neo VM integers).
	pub fn raw_i64(&self) -> Option<i64> {
		self.raw.parse::<i64>().ok()
	}
}

impl fmt::Display for DecimalAmount {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let decimals = self.decimals as usize;
		if decimals == 0 {
			return f.write_str(&self.raw);
		}

		let raw = self.raw.as_str();
		let len = raw.len();
		if len > decimals {
			let (int_part, frac_part) = raw.split_at(len - decimals);
			f.write_str(int_part)?;
			f.write_str(".")?;
			f.write_str(frac_part)
		} else {
			f.write_str("0.")?;
			for _ in 0..(decimals - len) {
				f.write_str("0")?;
			}
			f.write_str(raw)
		}
	}
}
