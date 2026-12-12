//! Dynamic, priority-aware fee estimation for the high-level [`Neo`](super::Neo) send flow.
//!
//! The transaction builder uses one invocation to estimate execution and apply
//! a [FeePriority] margin. A [FeePolicy::Fixed] policy supplies extra fees in
//! GAS base units. Both policies still require a network fee quote.
//!
//! [resolve_fee_adjustment] is available for callers who need a separate
//! estimate before building. It returns zero additional fees if the dynamic
//! estimate is unavailable. The SDK send path uses the builder directly.

use crate::neo_builder::{GasEstimator, Signer};
use crate::neo_clients::{APITrait, ProviderError};

/// Default safety margin applied by [`FeePriority::Medium`] (10%).
const MEDIUM_MARGIN_PERCENT: u8 = 10;
/// Aggressive safety margin applied by [`FeePriority::High`] (25%).
const HIGH_MARGIN_PERCENT: u8 = 25;

/// Execution fee safety margin applied by the dynamic fee policy.
///
/// The SDK rounds the margin up to the nearest GAS base unit and adds it
/// to the system fee. This setting leaves the network fee unchanged.
///
///
/// # Examples
///
/// ```
/// use neo3::sdk::fee::FeePriority;
///
/// assert_eq!(FeePriority::Low.margin_percent(), 0);
/// assert_eq!(FeePriority::Medium.margin_percent(), 10);
/// assert_eq!(FeePriority::High.margin_percent(), 25);
///
/// // 1_000 base fee + 10% margin => 1_100 total.
/// assert_eq!(FeePriority::Medium.apply(1_000), 1_100);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FeePriority {
	/// No margin: pay exactly the base estimated fee.
	Low,
	/// A moderate 10% margin — the SDK default.
	#[default]
	Medium,
	/// A 25% margin for larger variations in execution cost.
	High,
}

/// Round up in GAS base units. Widen before multiplying so an intermediate
/// product cannot silently reduce a margin that fits the output type.
pub(crate) fn fee_margin(base: u64, percent: u8) -> u64 {
	let margin = (u128::from(base) * u128::from(percent)).div_ceil(100);
	u64::try_from(margin).unwrap_or(u64::MAX)
}

impl FeePriority {
	/// The margin, expressed as a whole percentage, applied over the base fee.
	#[must_use]
	pub const fn margin_percent(self) -> u8 {
		match self {
			Self::Low => 0,
			Self::Medium => MEDIUM_MARGIN_PERCENT,
			Self::High => HIGH_MARGIN_PERCENT,
		}
	}

	/// The absolute margin (delta) added on top of `base_fee`.
	///
	/// Integer arithmetic rounds the margin *up* (`div_ceil`) so the adjusted
	/// fee never falls below the intended percentage of the base estimate.
	#[must_use]
	pub fn margin(self, base_fee: u64) -> u64 {
		fee_margin(base_fee, self.margin_percent())
	}

	/// The base fee with the priority margin applied.
	#[must_use]
	pub fn apply(self, base_fee: u64) -> u64 {
		base_fee.saturating_add(self.margin(base_fee))
	}
}

/// How the SDK should determine transaction fees before signing.
///
/// # Examples
///
/// ```
/// use neo3::sdk::fee::{FeePolicy, FeePriority};
///
/// // Dynamic estimation with a high-priority margin.
/// let dynamic = FeePolicy::dynamic(FeePriority::High);
/// assert!(dynamic.is_dynamic());
///
/// // A fixed addition to each base fee returned by the node.
/// let fixed = FeePolicy::fixed(1_000, 500);
/// assert!(fixed.is_fixed());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeePolicy {
	/// Apply a [FeePriority] margin to the estimated base system fee.
	Dynamic {
		/// The priority/margin selector applied over the base estimate.
		priority: FeePriority,
	},
	/// Add fixed amounts to the builder's estimated system and network fees.
	Fixed {
		/// Additional system fee (execution safety margin) in GAS base units.
		additional_system_fee: u64,
		/// Additional network fee (mempool priority) in GAS base units.
		additional_network_fee: u64,
	},
}

impl Default for FeePolicy {
	fn default() -> Self {
		Self::Dynamic { priority: FeePriority::default() }
	}
}

impl FeePolicy {
	/// Build a [`FeePolicy::Dynamic`] from a priority selector.
	#[must_use]
	pub const fn dynamic(priority: FeePriority) -> Self {
		Self::Dynamic { priority }
	}

	/// Build a [`FeePolicy::Fixed`] from additional system/network fees.
	#[must_use]
	pub const fn fixed(additional_system_fee: u64, additional_network_fee: u64) -> Self {
		Self::Fixed { additional_system_fee, additional_network_fee }
	}

	/// Returns `true` when the policy estimates fees dynamically.
	#[must_use]
	pub const fn is_dynamic(&self) -> bool {
		matches!(self, Self::Dynamic { .. })
	}

	/// Returns `true` when the policy uses fixed additional fees.
	#[must_use]
	pub const fn is_fixed(&self) -> bool {
		matches!(self, Self::Fixed { .. })
	}
}

/// The additional fees to layer onto a transaction before signing.
///
/// Produced by [`resolve_fee_adjustment`] and fed straight into
/// [`TransactionBuilder::set_additional_system_fee`](crate::neo_builder::TransactionBuilder)
/// and its network-fee counterpart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FeeAdjustment {
	/// Additional system fee in GAS base units.
	pub additional_system_fee: u64,
	/// Additional network fee in GAS base units.
	pub additional_network_fee: u64,
}

impl FeeAdjustment {
	/// A zero adjustment — the graceful-degradation fallback.
	#[must_use]
	pub const fn zero() -> Self {
		Self { additional_system_fee: 0, additional_network_fee: 0 }
	}

	/// Returns `true` when both additional fees are zero.
	#[must_use]
	pub const fn is_zero(&self) -> bool {
		self.additional_system_fee == 0 && self.additional_network_fee == 0
	}
}

/// Resolve the additional fees for a script under the given [`FeePolicy`].
///
/// For [`FeePolicy::Fixed`] the supplied fees are returned verbatim with no
/// network access. For [`FeePolicy::Dynamic`] the base execution fee is
/// estimated in real time via [`GasEstimator::estimate_gas_realtime`] and the
/// priority margin is applied to produce the additional system fee.
///
/// # Graceful degradation
///
/// Returns [FeeAdjustment::zero] when a separate estimate is unavailable or
/// non-positive. A fixed policy always returns the configured amounts.
pub async fn resolve_fee_adjustment<T>(
	client: &T,
	script: &[u8],
	signers: &[Signer],
	policy: &FeePolicy,
) -> FeeAdjustment
where
	T: APITrait,
	T::Error: Into<ProviderError>,
{
	match policy {
		FeePolicy::Fixed { additional_system_fee, additional_network_fee } => FeeAdjustment {
			additional_system_fee: *additional_system_fee,
			additional_network_fee: *additional_network_fee,
		},
		FeePolicy::Dynamic { priority } => {
			// Empty scripts cannot be estimated; Low priority (0% margin) adds zero
			// fee on top of what the builder estimates natively.
			if script.is_empty() || priority.margin_percent() == 0 {
				return FeeAdjustment::zero();
			}

			match GasEstimator::estimate_gas_realtime(client, script, signers.to_vec()).await {
				Ok(base_fee) if base_fee > 0 => {
					let base = base_fee as u64;
					FeeAdjustment {
						additional_system_fee: priority.margin(base),
						// Priority is expressed as an execution-fee safety margin;
						// the network fee is still estimated by the builder itself.
						additional_network_fee: 0,
					}
				},
				Ok(_) => FeeAdjustment::zero(),
				Err(err) => {
					// Degrade gracefully: no live estimate => existing behaviour.
					tracing::debug!(
						error = %err,
						"dynamic fee estimation unavailable; falling back to builder defaults"
					);
					FeeAdjustment::zero()
				},
			}
		},
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_builder::{AccountSigner, TransactionBuilder};
	use crate::neo_clients::{MockClient, RpcClient};
	use crate::neo_protocol::Account;
	use crate::neo_protocol::AccountTrait;
	use serde_json::json;
	use std::sync::Arc;
	use tokio::sync::Mutex;

	// ---- Pure FeePriority behaviour ---------------------------------------

	#[test]
	fn fee_priority_margin_percent_is_ordered() {
		assert_eq!(FeePriority::Low.margin_percent(), 0);
		assert_eq!(FeePriority::Medium.margin_percent(), 10);
		assert_eq!(FeePriority::High.margin_percent(), 25);
	}

	#[test]
	fn fee_priority_default_is_medium() {
		assert_eq!(FeePriority::default(), FeePriority::Medium);
		assert_eq!(FeePolicy::default(), FeePolicy::Dynamic { priority: FeePriority::Medium });
	}

	#[test]
	fn fee_priority_apply_matches_expected_margins() {
		// Low never adds a margin.
		assert_eq!(FeePriority::Low.margin(1_000), 0);
		assert_eq!(FeePriority::Low.apply(1_000), 1_000);

		// Medium adds exactly 10%.
		assert_eq!(FeePriority::Medium.margin(1_000), 100);
		assert_eq!(FeePriority::Medium.apply(1_000), 1_100);

		// High adds exactly 25%.
		assert_eq!(FeePriority::High.margin(1_000), 250);
		assert_eq!(FeePriority::High.apply(1_000), 1_250);
	}

	#[test]
	fn large_fee_margins_preserve_the_full_percentage() {
		assert_eq!(FeePriority::High.margin(u64::MAX), u64::MAX.div_ceil(4));
		assert_eq!(FeePriority::Medium.margin(u64::MAX), u64::MAX.div_ceil(10));
	}

	#[test]
	fn fee_priority_margin_rounds_up_and_handles_edge_cases() {
		// 30 * 10% = 3 exactly.
		assert_eq!(FeePriority::Medium.margin(30), 3);
		// 25 * 10% = 2.5 -> rounds up to 3 (never under-charge).
		assert_eq!(FeePriority::Medium.margin(25), 3);
		// Zero base fee yields zero margin for every priority.
		assert_eq!(FeePriority::High.margin(0), 0);
		// The final sum saturates if the adjusted fee cannot fit.
		assert_eq!(FeePriority::High.apply(u64::MAX), u64::MAX);
	}

	#[test]
	fn fee_policy_constructors_and_predicates() {
		let dynamic = FeePolicy::dynamic(FeePriority::High);
		assert!(dynamic.is_dynamic());
		assert!(!dynamic.is_fixed());

		let fixed = FeePolicy::fixed(100, 50);
		assert!(fixed.is_fixed());
		assert!(!fixed.is_dynamic());
		assert_eq!(
			fixed,
			FeePolicy::Fixed { additional_system_fee: 100, additional_network_fee: 50 }
		);
	}

	#[test]
	fn fee_adjustment_zero_helpers() {
		assert!(FeeAdjustment::zero().is_zero());
		assert!(!FeeAdjustment { additional_system_fee: 1, additional_network_fee: 0 }.is_zero());
	}

	// ---- Fixed policy needs no provider -----------------------------------

	#[tokio::test]
	async fn fixed_policy_returns_supplied_fees_without_estimation() {
		// No invokescript mock is registered: a Fixed policy must not touch the
		// network at all, so this succeeds purely from the supplied values.
		let mock = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let guard = mock.lock().await;
			Arc::new(guard.into_client())
		};

		let account = Account::create().unwrap();
		let signer: Signer = AccountSigner::none(&account).unwrap().into();

		let adjustment = resolve_fee_adjustment(
			client.as_ref(),
			&[1, 2, 3],
			std::slice::from_ref(&signer),
			&FeePolicy::fixed(1_234, 567),
		)
		.await;

		assert_eq!(adjustment.additional_system_fee, 1_234);
		assert_eq!(adjustment.additional_network_fee, 567);
	}

	// ---- Dynamic policy uses GasEstimator ---------------------------------

	async fn mock_client_with_gas(
		gas_consumed: &str,
	) -> Arc<RpcClient<crate::neo_clients::MockProvider>> {
		let mock = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut guard = mock.lock().await;
			guard
				.mock_response_ignore_param(
					"invokescript",
					json!({
						"script": "AQID",
						"state": "HALT",
						"gasconsumed": gas_consumed,
						"exception": null,
						"stack": []
					}),
				)
				.await;
			guard
				.mock_response_with_file_ignore_param("getblockcount", "getblockcount_1000.json")
				.await;
			guard
				.mock_response_with_file_ignore_param(
					"calculatenetworkfee",
					"calculatenetworkfee.json",
				)
				.await;
			guard.mount_mocks().await;
		}
		let guard = mock.lock().await;
		Arc::new(guard.into_client())
	}

	#[tokio::test]
	async fn dynamic_policy_applies_priority_margin_over_estimated_fee() {
		// invokescript reports gas_consumed = "30" (base execution fee).
		let client = mock_client_with_gas("30").await;
		let account = Account::create().unwrap();
		let signer: Signer = AccountSigner::none(&account).unwrap().into();
		let signers = std::slice::from_ref(&signer);

		let low = resolve_fee_adjustment(
			client.as_ref(),
			&[1, 2, 3],
			signers,
			&FeePolicy::dynamic(FeePriority::Low),
		)
		.await;
		assert_eq!(low.additional_system_fee, 0);

		let medium = resolve_fee_adjustment(
			client.as_ref(),
			&[1, 2, 3],
			signers,
			&FeePolicy::dynamic(FeePriority::Medium),
		)
		.await;
		// 10% of 30 = 3.
		assert_eq!(medium.additional_system_fee, 3);

		let high = resolve_fee_adjustment(
			client.as_ref(),
			&[1, 2, 3],
			signers,
			&FeePolicy::dynamic(FeePriority::High),
		)
		.await;
		// 25% of 30 = 7.5 -> rounds up to 8.
		assert_eq!(high.additional_system_fee, 8);
	}

	#[tokio::test]
	async fn dynamic_policy_degrades_gracefully_when_estimation_fails() {
		// No invokescript mock registered => the estimation RPC errors, and the
		// helper must return a zero adjustment instead of propagating the error.
		let mock = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let guard = mock.lock().await;
			Arc::new(guard.into_client())
		};

		let account = Account::create().unwrap();
		let signer: Signer = AccountSigner::none(&account).unwrap().into();

		let adjustment = resolve_fee_adjustment(
			client.as_ref(),
			&[1, 2, 3],
			std::slice::from_ref(&signer),
			&FeePolicy::dynamic(FeePriority::High),
		)
		.await;

		assert!(adjustment.is_zero());
	}

	#[tokio::test]
	async fn dynamic_policy_returns_zero_for_empty_script() {
		let client = mock_client_with_gas("30").await;
		let account = Account::create().unwrap();
		let signer: Signer = AccountSigner::none(&account).unwrap().into();

		let adjustment = resolve_fee_adjustment(
			client.as_ref(),
			&[],
			std::slice::from_ref(&signer),
			&FeePolicy::dynamic(FeePriority::High),
		)
		.await;

		assert!(adjustment.is_zero());
	}

	// ---- End-to-end: the adjustment flows into the built transaction ------

	#[tokio::test]
	async fn dynamic_fee_is_applied_to_the_transaction_send_flow() {
		let client = mock_client_with_gas("30").await;
		let account = Account::create().unwrap();
		let signer: Signer = AccountSigner::none(&account).unwrap().into();
		let signers = vec![signer.clone()];
		let script = vec![1u8, 2, 3];

		// Base system fee without any priority adjustment.
		let base_tx = TransactionBuilder::with_client(client.as_ref())
			.extend_script(script.clone())
			.set_signers(signers.clone())
			.unwrap()
			.valid_until_block(2_000)
			.unwrap()
			.get_unsigned_tx()
			.await
			.unwrap();
		let base_sys_fee = base_tx.sys_fee;
		assert_eq!(base_sys_fee, 30);

		let provider: &crate::neo_clients::MockProvider = client.as_ref().as_ref();
		provider.take_requests();
		let tx = TransactionBuilder::with_client(client.as_ref())
			.extend_script(script)
			.set_signers(signers)
			.unwrap()
			.valid_until_block(2_000)
			.unwrap()
			.with_fee_policy(FeePolicy::dynamic(FeePriority::Medium))
			.get_unsigned_tx()
			.await
			.unwrap();

		// The dynamic priority fee is layered onto the base estimate.
		assert_eq!(tx.sys_fee, base_sys_fee + 3);
		assert!(tx.witnesses.is_empty());
		let requests = provider.take_requests();
		let methods: Vec<_> = requests.iter().map(|(name, _)| name.as_str()).collect();
		assert_eq!(methods, ["invokescript", "calculatenetworkfee"]);
	}
}
