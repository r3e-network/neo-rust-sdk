//! # Metrics
//!
//! In-process metrics collection for the NeoRust SDK. Applications can export
//! snapshots to Prometheus, OpenTelemetry, logs, or their own monitoring stack.

use once_cell::sync::OnceCell;
use serde::{Deserialize, Serialize};
use std::{
	collections::HashMap,
	sync::{Arc, RwLock},
};

static METRICS: OnceCell<Arc<MetricsRegistry>> = OnceCell::new();

const DEFAULT_HISTOGRAM_BOUNDS: &[f64] =
	&[0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0];

/// Bounded summary/histogram statistics stored in O(1) memory per metric.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HistogramStats {
	/// Total number of observed values.
	pub count: u64,
	/// Running sum of observed values.
	pub sum: f64,
	/// Minimum observed value (`0.0` when `count == 0`).
	pub min: f64,
	/// Maximum observed value (`0.0` when `count == 0`).
	pub max: f64,
	/// Cumulative bucket counts `(upper_bound, count)`.
	pub buckets: Vec<(f64, u64)>,
}

impl HistogramStats {
	/// Create an empty `HistogramStats` with default cumulative buckets.
	#[must_use]
	pub fn new() -> Self {
		Self {
			count: 0,
			sum: 0.0,
			min: 0.0,
			max: 0.0,
			buckets: DEFAULT_HISTOGRAM_BOUNDS.iter().map(|&b| (b, 0)).collect(),
		}
	}

	/// Record a single finite observation in O(1) memory.
	pub fn observe(&mut self, value: f64) {
		if !value.is_finite() {
			return;
		}
		if self.buckets.is_empty() {
			self.buckets = DEFAULT_HISTOGRAM_BOUNDS.iter().map(|&b| (b, 0)).collect();
		}
		if self.count == 0 {
			self.min = value;
			self.max = value;
		} else {
			self.min = self.min.min(value);
			self.max = self.max.max(value);
		}
		self.count += 1;
		self.sum += value;
		for (bound, bucket_count) in &mut self.buckets {
			if value <= *bound {
				*bucket_count += 1;
			}
		}
	}
}

/// Snapshot of the current metrics registry.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetricsSnapshot {
	pub counters: HashMap<String, f64>,
	pub gauges: HashMap<String, f64>,
	pub histograms: HashMap<String, HistogramStats>,
}

#[derive(Debug, Default)]
struct MetricsRegistry {
	counters: RwLock<HashMap<String, f64>>,
	gauges: RwLock<HashMap<String, f64>>,
	histograms: RwLock<HashMap<String, HistogramStats>>,
}

/// Initialize metrics collection.
pub fn init(port: u16) -> Result<(), Box<dyn std::error::Error>> {
	let registry = Arc::new(MetricsRegistry::default());
	METRICS.set(registry).map_err(|_| "Metrics already initialized")?;
	set_gauge("metrics.configured_port", port as f64);
	Ok(())
}

fn with_registry<F>(f: F)
where
	F: FnOnce(&MetricsRegistry),
{
	if let Some(registry) = METRICS.get() {
		f(registry);
	}
}

/// Increment a named counter.
pub fn increment_counter(name: &str, value: f64) {
	with_registry(|registry| {
		let mut counters = registry.counters.write().unwrap_or_else(|e| e.into_inner());
		*counters.entry(name.to_string()).or_insert(0.0) += value;
	});
}

/// Set a named gauge.
pub fn set_gauge(name: &str, value: f64) {
	with_registry(|registry| {
		let mut gauges = registry.gauges.write().unwrap_or_else(|e| e.into_inner());
		gauges.insert(name.to_string(), value);
	});
}

/// Observe a histogram value.
pub fn observe_histogram(name: &str, value: f64) {
	with_registry(|registry| {
		let mut histograms = registry.histograms.write().unwrap_or_else(|e| e.into_inner());
		histograms
			.entry(name.to_string())
			.or_insert_with(HistogramStats::new)
			.observe(value);
	});
}

/// Return a point-in-time snapshot of all metrics.
pub fn snapshot() -> MetricsSnapshot {
	let Some(registry) = METRICS.get() else {
		return MetricsSnapshot::default();
	};

	MetricsSnapshot {
		counters: registry.counters.read().unwrap_or_else(|e| e.into_inner()).clone(),
		gauges: registry.gauges.read().unwrap_or_else(|e| e.into_inner()).clone(),
		histograms: registry.histograms.read().unwrap_or_else(|e| e.into_inner()).clone(),
	}
}

/// Record a transaction.
pub fn record_transaction(tx_type: &str, network: &str, duration: f64, success: bool) {
	let outcome = if success { "success" } else { "failure" };
	increment_counter(&format!("transactions.{network}.{tx_type}.{outcome}"), 1.0);
	observe_histogram(&format!("transactions.{network}.{tx_type}.duration_seconds"), duration);
}

/// Record an RPC request.
pub fn record_rpc_request(method: &str, endpoint: &str, duration: f64, success: bool) {
	let outcome = if success { "success" } else { "failure" };
	increment_counter(&format!("rpc.{endpoint}.{method}.{outcome}"), 1.0);
	observe_histogram(&format!("rpc.{endpoint}.{method}.duration_seconds"), duration);
}

/// Update blockchain metrics.
pub fn update_blockchain_metrics(network: &str, height: u64, synced: bool, nodes: u64) {
	set_gauge(&format!("blockchain.{network}.height"), height as f64);
	set_gauge(&format!("blockchain.{network}.nodes"), nodes as f64);
	set_gauge(&format!("blockchain.{network}.synced"), if synced { 1.0 } else { 0.0 });
}

/// Record contract invocation.
pub fn record_contract_invocation(contract: &str, method: &str, gas_used: f64) {
	increment_counter(&format!("contract.{contract}.{method}.invocations"), 1.0);
	observe_histogram(&format!("contract.{contract}.{method}.gas"), gas_used);
}

/// Shutdown metrics collection.
pub fn shutdown() {
	if let Some(registry) = METRICS.get() {
		registry.counters.write().unwrap_or_else(|e| e.into_inner()).clear();
		registry.gauges.write().unwrap_or_else(|e| e.into_inner()).clear();
		registry.histograms.write().unwrap_or_else(|e| e.into_inner()).clear();
	}
}

/// Increment a named counter.
#[macro_export]
macro_rules! counter {
	($name:expr, $value:expr) => {
		$crate::monitoring::metrics::increment_counter($name, $value as f64);
	};
}

/// Set a named gauge value.
#[macro_export]
macro_rules! gauge {
	($name:expr, $value:expr) => {
		$crate::monitoring::metrics::set_gauge($name, $value as f64);
	};
}

/// Observe a named histogram value.
#[macro_export]
macro_rules! histogram {
	($name:expr, $value:expr) => {
		$crate::monitoring::metrics::observe_histogram($name, $value as f64);
	};
}
