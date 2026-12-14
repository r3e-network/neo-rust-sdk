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
	assert_eq!(RpcCache::block_ttl(&json!({"index":1, "confirmations":1})), Duration::from_secs(5));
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
