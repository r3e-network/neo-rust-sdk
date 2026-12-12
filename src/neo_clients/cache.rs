use serde::{Deserialize, Serialize};
use std::{
	collections::HashMap,
	hash::Hash,
	sync::{
		Arc,
		atomic::{AtomicU64, AtomicUsize, Ordering},
	},
	time::{Duration, Instant},
};
use tokio::sync::RwLock;

/// Cache configuration
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct CacheConfig {
	/// Maximum number of entries in the cache
	pub max_entries: usize,
	/// Default TTL for cache entries
	pub default_ttl: Duration,
	/// Cleanup interval for expired entries. Zero disables background cleanup.
	pub cleanup_interval: Duration,
	/// Enable LRU eviction when cache is full
	pub enable_lru: bool,
}

impl CacheConfig {
	/// Creates a new builder for the configuration
	#[must_use]
	pub fn builder() -> CacheConfigBuilder {
		CacheConfigBuilder::default()
	}
}

/// Builder for `CacheConfig`
#[derive(Debug, Default, Clone)]
pub struct CacheConfigBuilder {
	max_entries: Option<usize>,
	default_ttl: Option<Duration>,
	cleanup_interval: Option<Duration>,
	enable_lru: Option<bool>,
}

impl CacheConfigBuilder {
	/// Sets the maximum number of entries
	#[must_use]
	pub fn max_entries(mut self, val: usize) -> Self {
		self.max_entries = Some(val);
		self
	}

	/// Sets the default TTL
	#[must_use]
	pub fn default_ttl(mut self, val: Duration) -> Self {
		self.default_ttl = Some(val);
		self
	}

	/// Sets the cleanup interval
	#[must_use]
	pub fn cleanup_interval(mut self, val: Duration) -> Self {
		self.cleanup_interval = Some(val);
		self
	}

	/// Enables or disables LRU eviction
	#[must_use]
	pub fn enable_lru(mut self, val: bool) -> Self {
		self.enable_lru = Some(val);
		self
	}

	/// Builds the `CacheConfig`
	pub fn build(self) -> CacheConfig {
		let default = CacheConfig::default();
		CacheConfig {
			max_entries: self.max_entries.unwrap_or(default.max_entries),
			default_ttl: self.default_ttl.unwrap_or(default.default_ttl),
			cleanup_interval: self.cleanup_interval.unwrap_or(default.cleanup_interval),
			enable_lru: self.enable_lru.unwrap_or(default.enable_lru),
		}
	}
}

impl Default for CacheConfig {
	fn default() -> Self {
		Self {
			max_entries: 1000,
			default_ttl: Duration::from_secs(300), // 5 minutes
			cleanup_interval: Duration::from_secs(60), // 1 minute
			enable_lru: true,
		}
	}
}

/// Cache entry with expiration and access tracking
#[derive(Debug)]
struct CacheEntry<V> {
	value: V,
	inserted_at: Instant,
	ttl: Duration,
	last_access_seq: AtomicU64,
}

impl<V> CacheEntry<V> {
	fn new(value: V, ttl: Duration, access_seq: u64) -> Self {
		Self {
			value,
			inserted_at: Instant::now(),
			ttl,
			last_access_seq: AtomicU64::new(access_seq),
		}
	}

	fn is_expired(&self) -> bool {
		self.expired_at(Instant::now())
	}

	fn expired_at(&self, now: Instant) -> bool {
		now.saturating_duration_since(self.inserted_at) >= self.ttl
	}
}

#[derive(Debug, Default)]
struct AtomicCacheStats {
	hits: AtomicU64,
	misses: AtomicU64,
	evictions: AtomicU64,
	expired_removals: AtomicU64,
	current_size: AtomicUsize,
	max_size_reached: AtomicU64,
	invalidation_epoch: AtomicU64,
}

/// High-performance cache with TTL and LRU eviction
#[derive(Debug)]
pub struct Cache<K, V> {
	config: CacheConfig,
	entries: Arc<RwLock<HashMap<K, CacheEntry<V>>>>,
	stats: Arc<AtomicCacheStats>,
	access_counter: Arc<AtomicU64>,
}

impl<K, V> Clone for Cache<K, V> {
	fn clone(&self) -> Self {
		Self {
			config: self.config,
			entries: Arc::clone(&self.entries),
			stats: Arc::clone(&self.stats),
			access_counter: Arc::clone(&self.access_counter),
		}
	}
}

/// Cache statistics
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct CacheStats {
	/// Number of cache hits
	pub hits: u64,
	/// Number of cache misses
	pub misses: u64,
	/// Number of entries evicted due to capacity limits
	pub evictions: u64,
	/// Number of expired entries removed
	pub expired_removals: u64,
	/// Current number of entries in the cache
	pub current_size: usize,
	/// Maximum number of entries reached during the cache lifetime
	pub max_size_reached: u64,
}

impl CacheStats {
	/// Compute the cache hit rate as `hits / (hits + misses)`.
	///
	/// Returns `0.0` when no requests have been recorded.
	#[must_use]
	pub fn hit_rate(&self) -> f64 {
		if self.hits == 0 && self.misses == 0 {
			0.0
		} else {
			self.hits as f64 / (self.hits as f64 + self.misses as f64)
		}
	}
}

impl<K, V> Cache<K, V>
where
	K: Hash + Eq + Clone + Send + Sync + 'static,
	V: Clone + Send + Sync + 'static,
{
	/// Create a new cache with the given configuration
	pub fn new(config: CacheConfig) -> Self {
		Self {
			config,
			entries: Arc::new(RwLock::new(HashMap::new())),
			stats: Arc::new(AtomicCacheStats::default()),
			access_counter: Arc::new(AtomicU64::new(0)),
		}
	}

	fn record_access(&self, entry: &CacheEntry<V>) {
		if self.config.enable_lru {
			let seq = self.access_counter.fetch_add(1, Ordering::Relaxed);
			entry.last_access_seq.fetch_max(seq, Ordering::Relaxed);
		}
	}

	/// Get a value from the cache
	///
	/// PERFORMANCE: Uses a two-phase approach - first tries with read lock,
	/// only acquires write lock if the entry is expired and needs removal.
	pub async fn get(&self, key: &K) -> Option<V> {
		// Phase 1: Try to get with read lock first (fast path)
		{
			let entries = self.entries.read().await;
			if let Some(entry) = entries.get(key) {
				if !entry.is_expired() {
					self.record_access(entry);
					self.stats.hits.fetch_add(1, Ordering::Relaxed);
					return Some(entry.value.clone());
				}
				// Entry is expired - fall through to write lock path
			} else {
				// Entry doesn't exist
				self.stats.misses.fetch_add(1, Ordering::Relaxed);
				return None;
			}
		}

		// Phase 2: Entry was expired, need write lock to remove it
		let mut entries = self.entries.write().await;

		// Double-check the entry (another thread may have already removed it)
		if let Some(entry) = entries.get(key) {
			if entry.is_expired() {
				entries.remove(key);
				self.stats.expired_removals.fetch_add(1, Ordering::Relaxed);
				self.stats.misses.fetch_add(1, Ordering::Relaxed);
				self.stats.current_size.store(entries.len(), Ordering::Relaxed);
				return None;
			}
			// Entry was refreshed by another thread
			self.record_access(entry);
			self.stats.hits.fetch_add(1, Ordering::Relaxed);
			Some(entry.value.clone())
		} else {
			self.stats.misses.fetch_add(1, Ordering::Relaxed);
			None
		}
	}

	/// Insert a value into the cache with default TTL
	pub async fn insert(&self, key: K, value: V) {
		self.insert_with_ttl(key, value, self.config.default_ttl).await;
	}

	/// Insert a value with a custom TTL. Zero invalidates only this key.
	pub async fn insert_with_ttl(&self, key: K, value: V, ttl: Duration) {
		self.insert_if_current(key, value, ttl, None).await;
	}

	/// Snapshot this counter before starting a remote read. Invalidations
	/// advance it even when the corresponding cache entry is still absent.
	pub(crate) fn invalidation_epoch(&self) -> u64 {
		self.stats.invalidation_epoch.load(Ordering::Relaxed)
	}

	pub(crate) async fn insert_if_current(
		&self,
		key: K,
		value: V,
		ttl: Duration,
		epoch: Option<u64>,
	) {
		if self.config.max_entries == 0 {
			return;
		}

		let mut entries = self.entries.write().await;

		// Compare under the same write lock used by every invalidation, so an
		// older RPC cannot repopulate a just-invalidated entry.
		if epoch.is_some_and(|expected| expected != self.invalidation_epoch()) {
			return;
		}
		if ttl.is_zero() {
			self.stats.invalidation_epoch.fetch_add(1, Ordering::Relaxed);
			if entries.remove(&key).is_some() {
				self.stats.current_size.store(entries.len(), Ordering::Relaxed);
			}
			return;
		}

		// Check if we need to make room (purge expired entries before evicting live ones)
		if entries.len() >= self.config.max_entries && !entries.contains_key(&key) {
			let before_purge = entries.len();
			let now = Instant::now();
			entries.retain(|_, entry| !entry.expired_at(now));
			let purged = before_purge - entries.len();
			if purged > 0 {
				self.stats.expired_removals.fetch_add(purged as u64, Ordering::Relaxed);
			}

			if entries.len() >= self.config.max_entries {
				if self.config.enable_lru {
					self.evict_lru(&mut entries);
				} else if let Some(first_key) = entries.keys().next().cloned() {
					entries.remove(&first_key);
					self.stats.evictions.fetch_add(1, Ordering::Relaxed);
				}
			}
		}

		let seq = self.access_counter.fetch_add(1, Ordering::Relaxed);
		entries.insert(key, CacheEntry::new(value, ttl, seq));
		self.stats.max_size_reached.fetch_max(entries.len() as u64, Ordering::Relaxed);
		self.stats.current_size.store(entries.len(), Ordering::Relaxed);
	}

	/// Remove a value from the cache
	pub async fn remove(&self, key: &K) -> Option<V> {
		let mut entries = self.entries.write().await;
		self.stats.invalidation_epoch.fetch_add(1, Ordering::Relaxed);
		let result = entries.remove(key).and_then(|entry| {
			if entry.is_expired() {
				self.stats.expired_removals.fetch_add(1, Ordering::Relaxed);
				None
			} else {
				Some(entry.value)
			}
		});
		self.stats.current_size.store(entries.len(), Ordering::Relaxed);
		result
	}

	/// Clear all entries from the cache
	pub async fn clear(&self) {
		let mut entries = self.entries.write().await;
		self.stats.invalidation_epoch.fetch_add(1, Ordering::Relaxed);
		entries.clear();
		self.stats.current_size.store(0, Ordering::Relaxed);
	}

	/// Get cache statistics
	pub async fn stats(&self) -> CacheStats {
		CacheStats {
			hits: self.stats.hits.load(Ordering::Relaxed),
			misses: self.stats.misses.load(Ordering::Relaxed),
			evictions: self.stats.evictions.load(Ordering::Relaxed),
			expired_removals: self.stats.expired_removals.load(Ordering::Relaxed),
			current_size: self.stats.current_size.load(Ordering::Relaxed),
			max_size_reached: self.stats.max_size_reached.load(Ordering::Relaxed),
		}
	}

	/// Clean up expired entries
	pub async fn cleanup_expired(&self) {
		Self::purge_expired(&self.entries, &self.stats).await;
	}

	async fn purge_expired(entries: &RwLock<HashMap<K, CacheEntry<V>>>, stats: &AtomicCacheStats) {
		let mut entries = entries.write().await;
		let initial_size = entries.len();
		let now = Instant::now();
		entries.retain(|_, entry| !entry.expired_at(now));
		let removed = initial_size - entries.len();

		if removed > 0 {
			stats.expired_removals.fetch_add(removed as u64, Ordering::Relaxed);
		}
		stats.current_size.store(entries.len(), Ordering::Relaxed);
	}

	/// Get current cache size
	pub async fn size(&self) -> usize {
		let entries = self.entries.read().await;
		entries.len()
	}

	/// Check if cache contains a non-expired entry for `key`
	pub async fn contains_key(&self, key: &K) -> bool {
		let entries = self.entries.read().await;
		entries.get(key).is_some_and(|entry| !entry.is_expired())
	}

	/// Evict least recently used entry
	fn evict_lru(&self, entries: &mut HashMap<K, CacheEntry<V>>) {
		if let Some(lru_key) = entries
			.iter()
			.min_by_key(|(_, entry)| entry.last_access_seq.load(Ordering::Relaxed))
			.map(|(k, _)| k.clone())
		{
			entries.remove(&lru_key);
			self.stats.evictions.fetch_add(1, Ordering::Relaxed);
		}
	}

	/// Invalidate all entries matching a predicate.
	///
	/// Returns the number of entries removed.
	pub async fn invalidate_where<F>(&self, predicate: F) -> usize
	where
		F: Fn(&K) -> bool,
	{
		let mut entries = self.entries.write().await;

		let initial_size = entries.len();
		entries.retain(|key, _| !predicate(key));
		self.stats.invalidation_epoch.fetch_add(1, Ordering::Relaxed);
		let removed = initial_size - entries.len();

		if removed > 0 {
			self.stats.evictions.fetch_add(removed as u64, Ordering::Relaxed);
		}
		self.stats.current_size.store(entries.len(), Ordering::Relaxed);
		removed
	}

	/// Start background cleanup. The task exits when the last cache handle is dropped.
	pub fn start_cleanup_task(&self) -> tokio::task::JoinHandle<()> {
		let entries = Arc::downgrade(&self.entries);
		let stats = Arc::clone(&self.stats);
		let period = self.config.cleanup_interval;
		tokio::spawn(async move {
			if period.is_zero() {
				return;
			}
			loop {
				let Some(live) = entries.upgrade() else { break };
				Self::purge_expired(&live, &stats).await;
				drop(live);
				tokio::time::sleep(period).await;
			}
		})
	}
}

/// Specialized cache for RPC responses
pub type RpcCache = Cache<String, serde_json::Value>;

impl RpcCache {
	/// Create a new RPC cache with optimized settings
	pub fn new_rpc_cache() -> Self {
		let config = CacheConfig {
			max_entries: 5000,
			default_ttl: Duration::from_secs(30), // 30 seconds for RPC responses
			cleanup_interval: Duration::from_secs(60),
			enable_lru: true,
		};
		Self::new(config)
	}

	/// Cache a block. Verbose replies have mutable confirmation and tip metadata.
	pub async fn cache_block(&self, identifier: String, block: serde_json::Value) {
		let ttl = Self::block_ttl(&block);
		self.insert_with_ttl(format!("block:{identifier}"), block, ttl).await;
	}

	/// Cache a confirmed transaction. An unconfirmed response invalidates any
	/// previous value so confirmation polling can reach the node.
	pub async fn cache_transaction(&self, tx_hash: String, transaction: serde_json::Value) {
		let ttl = Self::transaction_ttl(&transaction);
		self.insert_with_ttl(format!("tx:{tx_hash}"), transaction, ttl).await;
	}

	pub(crate) fn block_ttl(block: &serde_json::Value) -> Duration {
		match block {
			serde_json::Value::String(bytes) if !bytes.is_empty() => Duration::from_secs(3600),
			serde_json::Value::Object(data) if !data.is_empty() => Duration::from_secs(5),
			_ => Duration::ZERO,
		}
	}

	pub(crate) fn transaction_ttl(transaction: &serde_json::Value) -> Duration {
		let Some(hash) = transaction.get("blockhash").and_then(serde_json::Value::as_str) else {
			return Duration::ZERO;
		};
		let hash = hash.trim();
		let digits = hash.strip_prefix("0x").or_else(|| hash.strip_prefix("0X")).unwrap_or(hash);
		if digits.bytes().all(|digit| digit == b'0') {
			return Duration::ZERO;
		}
		match transaction.get("confirmations") {
			Some(value) if value.as_u64().is_some_and(|count| count > 0) => Duration::from_secs(5),
			Some(_) => Duration::ZERO,
			None => Duration::from_secs(3600),
		}
	}

	/// Cache contract state
	pub async fn cache_contract_state(&self, contract_hash: String, state: serde_json::Value) {
		// Contract state can change, so shorter TTL
		self.insert_with_ttl(
			format!("contract:{}", contract_hash),
			state,
			Duration::from_secs(60), // 1 minute
		)
		.await;
	}

	/// Cache balance information
	pub async fn cache_balance(&self, address: String, balance: serde_json::Value) {
		// Balances change frequently, so very short TTL
		self.insert_with_ttl(
			format!("balance:{}", address),
			balance,
			Duration::from_secs(10), // 10 seconds
		)
		.await;
	}

	/// Invalidate all cached entries with keys matching the given prefix.
	///
	/// Useful for clearing stale data after state changes, e.g.:
	/// - `invalidate_by_prefix("balance:")` after sending a transaction
	/// - `invalidate_by_prefix("contract:0xabc...")` after a contract update
	pub async fn invalidate_by_prefix(&self, prefix: &str) -> usize {
		self.invalidate_where(|key| key.starts_with(prefix)).await
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::time::{Duration, sleep};

	#[tokio::test]
	async fn invalidation_prevents_late_reads_from_overwriting_new_results() {
		let cache = RpcCache::new_rpc_cache();
		let pending = cache.clone();
		let epoch = pending.invalidation_epoch();
		let key = "balance:address".to_owned();
		assert_eq!(cache.invalidate_by_prefix("balance:").await, 0);
		cache.insert(key.clone(), 10.into()).await;
		pending
			.insert_if_current(key.clone(), 5.into(), Duration::from_secs(60), Some(epoch))
			.await;
		assert_eq!(cache.get(&key).await, Some(10.into()));
		let epoch = cache.invalidation_epoch();
		cache.clear().await;
		pending
			.insert_if_current(key, 5.into(), Duration::from_secs(60), Some(epoch))
			.await;
		assert_eq!(cache.size().await, 0);
	}

	#[test]
	fn pending_or_malformed_confirmation_counts_are_not_cached() {
		use serde_json::json;
		let hash = "ab".repeat(32);
		for count in [json!(0), json!(-1), json!(null), json!("invalid")] {
			let tx = json!({"blockhash":hash, "confirmations":count});
			assert_eq!(RpcCache::transaction_ttl(&tx), Duration::ZERO);
		}
		for missing in ["0".repeat(64), format!("0X{}", "0".repeat(64)), " ".into()] {
			let tx = json!({"blockhash":missing, "confirmations":1});
			assert_eq!(RpcCache::transaction_ttl(&tx), Duration::ZERO);
		}
	}

	#[tokio::test]
	async fn confirmation_metadata_expires_quickly_and_unconfirmed_transactions_are_removed() {
		use serde_json::json;
		let cache = RpcCache::new_rpc_cache();
		let tx = json!({"blockhash":"0xabc", "confirmations":1});
		assert_eq!(RpcCache::transaction_ttl(&tx), Duration::from_secs(5));
		assert_eq!(
			RpcCache::block_ttl(&json!({"index":1, "confirmations":1})),
			Duration::from_secs(5)
		);
		assert_eq!(RpcCache::block_ttl(&json!("AQID")), Duration::from_secs(3600));
		cache.cache_transaction("123".into(), tx.clone()).await;
		assert_eq!(cache.get(&"tx:123".to_string()).await, Some(tx));
		cache.cache_transaction("123".into(), json!({"hash":"123"})).await;
		assert_eq!(cache.size().await, 0);
	}

	#[tokio::test]
	async fn test_cache_basic_operations() {
		let cache = Cache::new(CacheConfig::default());

		// Test insert and get
		cache.insert("key1".to_string(), "value1".to_string()).await;
		assert_eq!(cache.get(&"key1".to_string()).await, Some("value1".to_string()));

		// Test miss
		assert_eq!(cache.get(&"nonexistent".to_string()).await, None);

		// Test remove
		assert_eq!(cache.remove(&"key1".to_string()).await, Some("value1".to_string()));
		assert_eq!(cache.get(&"key1".to_string()).await, None);
	}

	#[tokio::test]
	async fn test_cache_expiration() {
		let config = CacheConfig { default_ttl: Duration::from_millis(100), ..Default::default() };
		let cache = Cache::new(config);

		cache.insert("key1".to_string(), "value1".to_string()).await;
		assert_eq!(cache.get(&"key1".to_string()).await, Some("value1".to_string()));

		// Wait for expiration
		sleep(Duration::from_millis(150)).await;
		assert_eq!(cache.get(&"key1".to_string()).await, None);
	}

	#[tokio::test]
	async fn test_cache_stats() {
		let cache = Cache::new(CacheConfig::default());

		// Test hits and misses
		cache.insert("key1".to_string(), "value1".to_string()).await;
		cache.get(&"key1".to_string()).await; // hit
		cache.get(&"nonexistent".to_string()).await; // miss

		let stats = cache.stats().await;
		assert_eq!(stats.hits, 1);
		assert_eq!(stats.misses, 1);
		assert_eq!(stats.hit_rate(), 0.5);
	}

	#[tokio::test]
	async fn test_rpc_cache() {
		let cache = RpcCache::new_rpc_cache();

		let block_data = serde_json::json!({
			"hash": "0x1234",
			"index": 100
		});

		cache.cache_block("100".to_string(), block_data.clone()).await;
		assert_eq!(cache.get(&"block:100".to_string()).await, Some(block_data));
	}

	#[tokio::test]
	async fn test_cache_lru_eviction_order() {
		let config = CacheConfig { max_entries: 2, enable_lru: true, ..Default::default() };
		let cache = Cache::new(config);

		cache.insert("a".to_string(), 1).await;
		cache.insert("b".to_string(), 2).await;
		// Access "a" so "b" becomes the least recently used entry
		assert_eq!(cache.get(&"a".to_string()).await, Some(1));

		cache.insert("c".to_string(), 3).await;
		assert_eq!(cache.get(&"a".to_string()).await, Some(1));
		assert_eq!(cache.get(&"b".to_string()).await, None);
		assert_eq!(cache.get(&"c".to_string()).await, Some(3));
	}

	#[tokio::test]
	async fn test_cache_zero_max_entries() {
		let config = CacheConfig { max_entries: 0, ..Default::default() };
		let cache = Cache::new(config);

		cache.insert("a".to_string(), 1).await;
		assert_eq!(cache.size().await, 0);
		assert_eq!(cache.get(&"a".to_string()).await, None);
	}

	#[tokio::test]
	async fn test_cache_contains_key_respects_expiration() {
		let config = CacheConfig { default_ttl: Duration::from_millis(30), ..Default::default() };
		let cache = Cache::new(config);

		cache.insert("a".to_string(), 1).await;
		assert!(cache.contains_key(&"a".to_string()).await);

		sleep(Duration::from_millis(60)).await;
		assert!(!cache.contains_key(&"a".to_string()).await);
	}

	#[tokio::test]
	async fn peak_size_counts_entries_and_survives_eviction_and_clear() {
		let cache = Cache::new(CacheConfig { max_entries: 2, ..Default::default() });
		for key in 0..8 {
			cache.insert(key, key).await;
		}
		cache.clear().await;
		let stats = cache.stats().await;
		assert_eq!(stats.current_size, 0);
		assert_eq!(stats.evictions, 6);
		assert_eq!(stats.max_size_reached, 2);
	}

	#[tokio::test]
	async fn extreme_ttls_do_not_overflow_or_evict_unrelated_keys() {
		let cache = Cache::new(CacheConfig { max_entries: 1, ..Default::default() });
		cache.insert_with_ttl("a", 1, Duration::MAX).await;
		cache.insert_with_ttl("b", 2, Duration::ZERO).await;
		assert_eq!(cache.get(&"a").await, Some(1));
		cache.insert_with_ttl("a", 3, Duration::ZERO).await;
		assert_eq!(cache.size().await, 0);
		assert_eq!(cache.stats().await.evictions, 0);
	}

	#[tokio::test]
	async fn cleanup_does_not_own_entries_or_panic_on_zero_interval() {
		let cache = Cache::<u32, u32>::new(CacheConfig {
			cleanup_interval: Duration::ZERO,
			..Default::default()
		});
		cache.start_cleanup_task().await.unwrap();
		let cache = Cache::<u32, u32>::new(CacheConfig::default());
		let entries = Arc::downgrade(&cache.entries);
		let task = cache.start_cleanup_task();
		drop(cache);
		assert!(entries.upgrade().is_none());
		task.await.unwrap();
	}
}
