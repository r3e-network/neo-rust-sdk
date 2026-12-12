use crate::{
	neo_builder::{Signer, TransactionError, transaction::TransactionBuilder},
	neo_clients::{APITrait, JsonRpcProvider, ProviderError},
	sdk::DecimalAmount,
};

/// Decimal places of the GAS token.
const GAS_DECIMALS: u8 = 8;

/// Convert a node's `gasconsumed` text into GAS base units.
///
/// Nodes quote the field in two forms: as an integer number of base units (the
/// Rust and Go nodes, for example `"984030"`) and as decimal GAS text (C#
/// nodes, for example `"0.0098403"`). A value with a decimal point is GAS
/// text and is converted with exact decimal math; any other value is already
/// in base units.
///
/// # Errors
///
/// Returns [`TransactionError::IllegalState`] when the text is neither form or
/// does not fit an `i64`.
pub fn parse_gas_consumed(gas_consumed: &str) -> Result<i64, TransactionError> {
	let text = gas_consumed.trim();
	let invalid =
		|| TransactionError::IllegalState(format!("Failed to parse gas consumed: {gas_consumed}"));
	// Execution never yields gas back, so a negative figure is a malformed answer.
	if text.starts_with('-') {
		return Err(invalid());
	}

	if text.contains('.') {
		DecimalAmount::parse(text, GAS_DECIMALS)
			.map_err(|_| invalid())?
			.raw()
			.parse::<i64>()
			.map_err(|_| invalid())
	} else {
		text.parse::<i64>().map_err(|_| invalid())
	}
}

/// Enhanced gas estimation utilities for Neo N3 transactions
pub struct GasEstimator;

impl GasEstimator {
	/// Estimate gas consumption using real-time invokescript RPC call
	///
	/// This provides precise gas calculation by actually executing the script
	/// on the blockchain without committing the transaction.
	///
	/// # Arguments
	/// * `client` - The RPC client connected to a Neo node
	/// * `script` - The script bytes to estimate gas for
	/// * `signers` - The transaction signers
	///
	/// # Returns
	/// The estimated GAS consumption in base units.
	pub async fn estimate_gas_realtime<T>(
		client: &T,
		script: &[u8],
		signers: Vec<Signer>,
	) -> Result<i64, TransactionError>
	where
		T: APITrait,
		T::Error: Into<ProviderError>,
	{
		let result = client
			.invoke_script_bytes(script, &signers)
			.await
			.map_err(|e| TransactionError::ProviderError(e.into()))?;

		// Check if execution was successful
		if result.has_state_fault() {
			return Err(TransactionError::TransactionConfiguration(format!(
				"Script execution failed: {}",
				result.exception.as_deref().unwrap_or("Unknown error")
			)));
		}

		parse_gas_consumed(&result.gas_consumed)
	}

	/// Estimate gas with safety margin
	///
	/// Adds a configurable safety margin to the estimated gas to account for
	/// network conditions and small variations in execution.
	///
	/// # Arguments
	/// * `client` - The RPC client
	/// * `script` - The script to estimate
	/// * `signers` - Transaction signers
	/// * `margin_percent` - Safety margin as percentage (e.g., 10 for 10% extra)
	///
	/// # Returns
	/// The estimate in GAS base units. This method truncates fractional margin
	/// units for compatibility. [crate::sdk::FeePriority::margin] rounds up.
	pub async fn estimate_gas_with_margin<T>(
		client: &T,
		script: &[u8],
		signers: Vec<Signer>,
		margin_percent: u8,
	) -> Result<i64, TransactionError>
	where
		T: APITrait,
		T::Error: Into<ProviderError>,
	{
		let base_gas = Self::estimate_gas_realtime(client, script, signers).await?;
		let margin = i128::from(base_gas) * i128::from(margin_percent) / 100;
		i64::try_from(i128::from(base_gas) + margin).map_err(|_| {
			TransactionError::IllegalState("Gas estimate calculation overflowed".to_string())
		})
	}

	/// Estimate GAS in input order, with at most 16 concurrent requests.
	///
	/// Use [Self::batch_estimate_gas_with_concurrency] to customize the limit.
	pub async fn batch_estimate_gas<T>(
		client: &T,
		scripts: Vec<(&[u8], Vec<Signer>)>,
	) -> Result<Vec<i64>, TransactionError>
	where
		T: APITrait,
		T::Error: Into<ProviderError>,
	{
		Self::batch_estimate_gas_with_concurrency(client, scripts, 16).await
	}

	/// Estimate GAS in input order, limiting the number of in-flight requests.
	///
	/// A zero limit returns an error before any requests are made. The first
	/// failure in input order cancels outstanding work and skips remaining scripts.
	pub async fn batch_estimate_gas_with_concurrency<T>(
		client: &T,
		scripts: Vec<(&[u8], Vec<Signer>)>,
		max_concurrency: usize,
	) -> Result<Vec<i64>, TransactionError>
	where
		T: APITrait,
		T::Error: Into<ProviderError>,
	{
		use futures_util::{StreamExt, TryStreamExt, stream};
		if max_concurrency == 0 {
			return Err(TransactionError::IllegalState(
				"Batch concurrency must be positive".into(),
			));
		}
		stream::iter(scripts)
			.map(|(script, signers)| Self::estimate_gas_realtime(client, script, signers))
			.buffered(max_concurrency)
			.try_collect()
			.await
	}

	/// Compare estimated gas with actual gas after execution
	///
	/// Useful for calibrating estimation accuracy and adjusting safety margins.
	///
	/// # Arguments
	/// * `estimated` - The estimated gas consumption
	/// * `actual` - The actual gas consumed after execution
	///
	/// # Returns
	/// The percentage difference between estimated and actual
	pub fn calculate_estimation_accuracy(estimated: i64, actual: i64) -> f64 {
		if actual == 0 {
			return 0.0;
		}

		let diff = estimated.abs_diff(actual) as f64;
		(diff / actual as f64) * 100.0
	}
}

/// Extension trait for TransactionBuilder to add real-time gas estimation
#[allow(async_fn_in_trait)]
pub trait TransactionBuilderGasExt {
	/// Estimate gas using real-time invokescript
	async fn estimate_gas_realtime(&self) -> Result<i64, TransactionError>;

	/// Estimate gas with safety margin
	async fn estimate_gas_with_margin(&self, margin_percent: u8) -> Result<i64, TransactionError>;
}

impl<'a, P: JsonRpcProvider + 'static> TransactionBuilderGasExt for TransactionBuilder<'a, P> {
	async fn estimate_gas_realtime(&self) -> Result<i64, TransactionError> {
		let client = self.client.ok_or_else(|| {
			TransactionError::IllegalState(
				"Client is not set. Use with_client() to configure.".to_string(),
			)
		})?;

		let script = self.script().as_ref().ok_or(TransactionError::NoScript)?;
		if script.is_empty() {
			return Err(TransactionError::EmptyScript);
		}

		GasEstimator::estimate_gas_realtime(client, script, self.signers().clone()).await
	}

	async fn estimate_gas_with_margin(&self, margin_percent: u8) -> Result<i64, TransactionError> {
		let client = self.client.ok_or_else(|| {
			TransactionError::IllegalState(
				"Client is not set. Use with_client() to configure.".to_string(),
			)
		})?;

		let script = self.script().as_ref().ok_or(TransactionError::NoScript)?;
		if script.is_empty() {
			return Err(TransactionError::EmptyScript);
		}

		GasEstimator::estimate_gas_with_margin(
			client,
			script,
			self.signers().clone(),
			margin_percent,
		)
		.await
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_clients::{HttpProvider, MockClient};
	use std::sync::Arc;
	use tokio::sync::Mutex;

	#[test]
	fn test_parse_gas_consumed_reads_both_node_formats() {
		// Rust and Go nodes quote integer base units.
		assert_eq!(parse_gas_consumed("984030").unwrap(), 984_030);
		// C# nodes quote decimal GAS text.
		assert_eq!(parse_gas_consumed("0.0098403").unwrap(), 984_030);
		assert_eq!(parse_gas_consumed("1.0000000").unwrap(), 100_000_000);
		assert_eq!(parse_gas_consumed(" 0.000001 ").unwrap(), 100);

		// Anything else is rejected rather than guessed.
		assert!(parse_gas_consumed("0.000000001").is_err());
		assert!(parse_gas_consumed("").is_err());
		assert!(parse_gas_consumed("abc").is_err());
		assert!(parse_gas_consumed("-1").is_err());
	}

	#[test]
	fn test_calculate_estimation_accuracy() {
		// Perfect estimate
		assert_eq!(GasEstimator::calculate_estimation_accuracy(100, 100), 0.0);

		// 10% overestimate
		assert_eq!(GasEstimator::calculate_estimation_accuracy(110, 100), 10.0);

		// 10% underestimate
		assert_eq!(GasEstimator::calculate_estimation_accuracy(90, 100), 10.0);

		// Edge case: actual is 0
		assert_eq!(GasEstimator::calculate_estimation_accuracy(100, 0), 0.0);
	}

	#[derive(Debug, Default)]
	struct CountingProvider {
		active: std::sync::atomic::AtomicUsize,
		peak: std::sync::atomic::AtomicUsize,
		calls: std::sync::atomic::AtomicUsize,
	}

	#[async_trait::async_trait]
	impl JsonRpcProvider for CountingProvider {
		type Error = ProviderError;

		async fn fetch<T, R>(&self, method: &str, params: T) -> Result<R, ProviderError>
		where
			T: std::fmt::Debug + serde::Serialize + Send + Sync,
			R: serde::de::DeserializeOwned + Send,
		{
			use std::sync::atomic::Ordering::Relaxed;
			assert_eq!(method, "invokescript");
			self.calls.fetch_add(1, Relaxed);
			let active = self.active.fetch_add(1, Relaxed) + 1;
			self.peak.fetch_max(active, Relaxed);
			let params = serde_json::to_value(params)?;
			let gas = match params[0].as_str().unwrap() {
				"AQ==" => {
					tokio::task::yield_now().await;
					10
				},
				"Ag==" => 20,
				_ => 0,
			};
			self.active.fetch_sub(1, Relaxed);
			if gas == 0 {
				return Err(ProviderError::CustomError("unexpected script".into()));
			}
			Ok(serde_json::from_value(serde_json::json!({
				"state": "HALT", "gasconsumed": gas.to_string(), "script": params[0], "stack": [],
			}))?)
		}
	}

	#[tokio::test]
	async fn batch_estimation_bounds_parallelism_and_preserves_order() {
		use std::sync::atomic::Ordering::Relaxed;
		let client = crate::neo_clients::RpcClient::new(CountingProvider::default());
		let scripts =
			vec![(&[1][..], vec![]), (&[2][..], vec![]), (&[2][..], vec![]), (&[1][..], vec![])];
		assert!(
			GasEstimator::batch_estimate_gas_with_concurrency(&client, scripts.clone(), 0)
				.await
				.is_err()
		);
		assert_eq!(client.as_ref().calls.load(Relaxed), 0);
		let estimates = GasEstimator::batch_estimate_gas_with_concurrency(&client, scripts, 2)
			.await
			.unwrap();
		assert_eq!(estimates, [10, 20, 20, 10]);
		assert_eq!(client.as_ref().peak.load(Relaxed), 2);
		assert_eq!(client.as_ref().calls.load(Relaxed), 4);
		assert!(GasEstimator::batch_estimate_gas(&client, vec![]).await.unwrap().is_empty());
		let invalid = vec![(&[3][..], vec![]), (&[1][..], vec![])];
		assert!(
			GasEstimator::batch_estimate_gas_with_concurrency(&client, invalid, 1)
				.await
				.is_err()
		);
		assert_eq!(client.as_ref().calls.load(Relaxed), 5);
	}

	#[tokio::test]
	async fn gas_margins_truncate_and_only_reject_final_overflow() {
		for (gas, margin, expected) in [
			(1, 1, Some(1)),
			(25, 10, Some(27)),
			(i64::MAX / 2, 100, Some(i64::MAX - 1)),
			(i64::MAX, 0, Some(i64::MAX)),
			(i64::MAX, 1, None),
		] {
			let mut mock = MockClient::new().await;
			mock.mock_response_ignore_param(
				"invokescript",
				serde_json::json!({
					"state": "HALT", "gasconsumed": gas.to_string(), "script": "AQ==", "stack": [],
				}),
			)
			.await;
			let result =
				GasEstimator::estimate_gas_with_margin(&mock.into_client(), &[1], vec![], margin)
					.await;
			assert_eq!(result.ok(), expected, "base {gas}, margin {margin}");
		}
	}

	#[tokio::test]
	async fn test_gas_ext_without_client_returns_error() {
		let builder: TransactionBuilder<HttpProvider> = TransactionBuilder::default();

		// Should error because no client is set
		let result = builder.estimate_gas_realtime().await;
		assert!(result.is_err());
		assert!(matches!(result, Err(TransactionError::IllegalState(_))));
	}

	#[tokio::test]
	async fn test_gas_ext_without_script_returns_error() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let guard = mock_provider.lock().await;
			Arc::new(guard.into_client())
		};

		let builder = TransactionBuilder::with_client(&client);

		// Should error because no script is set
		let result = builder.estimate_gas_realtime().await;
		assert!(result.is_err());
		assert!(matches!(result, Err(TransactionError::NoScript)));
	}

	#[tokio::test]
	async fn test_gas_ext_with_empty_script_returns_error() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		let client = {
			let guard = mock_provider.lock().await;
			Arc::new(guard.into_client())
		};

		let builder = TransactionBuilder::with_client(&client).set_script(Some(vec![]));

		// Should error because script is empty
		let result = builder.estimate_gas_realtime().await;
		assert!(result.is_err());
		assert!(matches!(result, Err(TransactionError::EmptyScript)));
	}

	#[tokio::test]
	async fn test_gas_ext_with_mock_invokescript() {
		let mock_provider = Arc::new(Mutex::new(MockClient::new().await));
		{
			let mut guard = mock_provider.lock().await;
			guard
				.mock_response_with_file_ignore_param(
					"invokescript",
					"invokescript_necessary_mock.json",
				)
				.await;
			guard.mount_mocks().await;
		}

		let client = {
			let guard = mock_provider.lock().await;
			Arc::new(guard.into_client())
		};

		let builder = TransactionBuilder::with_client(&client).set_script(Some(vec![1, 2, 3]));

		// Should succeed with mock returning gas_consumed: "30"
		let result = builder.estimate_gas_realtime().await;
		assert!(result.is_ok());
		assert_eq!(result.unwrap(), 30);

		// Test with margin
		let result_with_margin = builder.estimate_gas_with_margin(10).await;
		assert!(result_with_margin.is_ok());
		assert_eq!(result_with_margin.unwrap(), 33); // 30 + 10% = 33
	}
}
