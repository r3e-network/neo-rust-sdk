use hex_literal::hex;
use lazy_static::lazy_static;
use primitive_types::H160;
use serde::{Deserialize, Serialize};
use std::{
	collections::HashMap,
	hash::{Hash, Hasher},
	sync::{
		Arc, Mutex, MutexGuard,
		atomic::{AtomicU32, Ordering},
	},
};

/// Network identifiers used to build the N3 signing payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[repr(u32)]
pub enum NeoNetwork {
	MainNet = neo3_primitives::constants::MAINNET_MAGIC,
	TestNet = neo3_primitives::constants::TESTNET_MAGIC,
	PrivateNet = 0x4e454e,
}

impl NeoNetwork {
	pub const fn to_magic(&self) -> u32 {
		*self as u32
	}

	pub const fn from_magic(magic: u32) -> Option<NeoNetwork> {
		match magic {
			neo3_primitives::constants::MAINNET_MAGIC => Some(Self::MainNet),
			neo3_primitives::constants::TESTNET_MAGIC => Some(Self::TestNet),
			_ if magic == Self::PrivateNet.to_magic() => Some(Self::PrivateNet),
			_ => None,
		}
	}
}

pub const DEFAULT_BLOCK_TIME: u64 = 15_000;
pub const DEFAULT_ADDRESS_VERSION: u8 = 0x35;
pub const MAX_VALID_UNTIL_BLOCK_INCREMENT_BASE: u64 = 86_400_000;

#[derive(Clone, Debug, Deserialize)]
pub struct NeoConfig {
	pub network: Option<u32>,
	pub address_version: u8,
	pub milliseconds_per_block: u32,
	pub max_transactions_per_block: u32,
	pub memory_pool_max_transactions: u32,
	pub max_traceable_blocks: u32,
	pub hardforks: HashMap<String, u32>,
	pub initial_gas_distribution: u64,
	pub validators_count: u32,
	pub standby_committee: Vec<String>,
	pub seed_list: Vec<String>,
	pub nns_resolver: H160,
	#[serde(skip)]
	pub allows_transmission_on_fault: bool,
}

lazy_static! {
	pub static ref NEOCONFIG: Mutex<NeoConfig> = Mutex::new(NeoConfig::default());
}

/// Acquires the global [`NEOCONFIG`] lock, recovering from poison if a
/// previous holder panicked.  Centralises the lock+recovery pattern so
/// callers never duplicate the `unwrap_or_else` boilerplate.
pub fn neo_config_lock() -> MutexGuard<'static, NeoConfig> {
	NEOCONFIG.lock().unwrap_or_else(|e| {
		tracing::warn!("NEOCONFIG mutex poisoned; recovering inner state");
		e.into_inner()
	})
}

impl Hash for NeoConfig {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.network.hash(state);
		self.milliseconds_per_block.hash(state);
		self.max_transactions_per_block.hash(state);
		self.memory_pool_max_transactions.hash(state);
		self.max_traceable_blocks.hash(state);
		self.initial_gas_distribution.hash(state);
		self.validators_count.hash(state);
		self.nns_resolver.hash(state);
	}
}

impl Default for NeoConfig {
	fn default() -> Self {
		let mut hardforks = HashMap::new();
		hardforks.insert("HF_Aspidochelone".to_string(), 1730000);
		hardforks.insert("HF_Basilisk".to_string(), 4120000);
		hardforks.insert("HF_Cockatrice".to_string(), 5450000);
		hardforks.insert("HF_Domovoi".to_string(), 5570000);
		hardforks.insert("HF_Echidna".to_string(), 7300000);
		hardforks.insert("HF_Faun".to_string(), 8800000);
		hardforks.insert("HF_Gorgon".to_string(), 12020000);
		hardforks.insert("HF_Huyao".to_string(), 15_990_000);
		// Hardforks after HF_Huyao (Iara, Jackalope) are not config-managed; they are
		// activated on-chain via committee calls to native Policy's `activateHardfork`.

		NeoConfig {
			// Default to auto-detecting the network magic from the connected node.
			// Users doing offline signing can set this manually if needed.
			network: None,
			address_version: 53,
			milliseconds_per_block: 15000,
			max_transactions_per_block: 512,
			memory_pool_max_transactions: 50000,
			max_traceable_blocks: 2102400,
			hardforks,
			initial_gas_distribution: 5200000000000000,
			validators_count: 7,
			standby_committee: vec![
				"03b209fd4f53a7170ea4444e0cb0a6bb6a53c2bd016926989cf85f9b0fba17a70c".to_string(),
				"02df48f60e8f3e01c48ff40b9b7f1310d7a8b2a193188befe1c2e3df740e895093".to_string(),
				"03b8d9d5771d8f513aa0869b9cc8d50986403b78c6da36890638c3d46a5adce04a".to_string(),
				"02ca0e27697b9c248f6f16e085fd0061e26f44da85b58ee835c110caa5ec3ba554".to_string(),
				"024c7b7fb6c310fccf1ba33b082519d82964ea93868d676662d4a59ad548df0e7d".to_string(),
				"02aaec38470f6aad0042c6e877cfd8087d2676b0f516fddd362801b9bd3936399e".to_string(),
				"02486fd15702c4490a26703112a5cc1d0923fd697a33406bd5a1c00e0013b09a70".to_string(),
				"023a36c72844610b4d34d1968662424011bf783ca9d984efa19a20babf5582f3fe".to_string(),
				"03708b860c1de5d87f5b151a12c2a99feebd2e8b315ee8e7cf8aa19692a9e18379".to_string(),
				"03c6aa6e12638b36e88adc1ccdceac4db9929575c3e03576c617c49cce7114a050".to_string(),
				"03204223f8c86b8cd5c89ef12e4f0dbb314172e9241e30c9ef2293790793537cf0".to_string(),
				"02a62c915cf19c7f19a50ec217e79fac2439bbaad658493de0c7d8ffa92ab0aa62".to_string(),
				"03409f31f0d66bdc2f70a9730b66fe186658f84a8018204db01c106edc36553cd0".to_string(),
				"0288342b141c30dc8ffcde0204929bb46aed5756b41ef4a56778d15ada8f0c6654".to_string(),
				"020f2887f41474cfeb11fd262e982051c1541418137c02a0f4961af911045de639".to_string(),
				"0222038884bbd1d8ff109ed3bdef3542e768eef76c1247aea8bc8171f532928c30".to_string(),
				"03d281b42002647f0113f36c7b8efb30db66078dfaaa9ab3ff76d043a98d512fde".to_string(),
				"02504acbc1f4b3bdad1d86d6e1a08603771db135a73e61c9d565ae06a1938cd2ad".to_string(),
				"0226933336f1b75baa42d42b71d9091508b638046d19abd67f4e119bf64a7cfb4d".to_string(),
				"03cdcea66032b82f5c30450e381e5295cae85c5e6943af716cc6b646352a6067dc".to_string(),
				"02cd5a5547119e24feaa7c2a0f37b8c9366216bab7054de0065c9be42084003c8a".to_string(),
			],
			seed_list: vec![
				"seed1.neo.org:10333".to_string(),
				"seed2.neo.org:10333".to_string(),
				"seed3.neo.org:10333".to_string(),
				"seed4.neo.org:10333".to_string(),
				"seed5.neo.org:10333".to_string(),
			],
			nns_resolver: H160::from_slice(&hex!("50ac1c37690cc2cfc594472833cf57505d5f46de")),
			allows_transmission_on_fault: false,
		}
	}
}

impl NeoConfig {
	pub fn new(json_config: &str) -> Result<Self, serde_json::Error> {
		let mut config: NeoConfig = serde_json::from_str(json_config)?;
		config.allows_transmission_on_fault = false;
		Ok(config)
	}

	pub fn set_network(&mut self, magic: u32) -> Result<(), &'static str> {
		// u32 can't exceed 0xFFFFFFFF, so this check is redundant
		// Keeping the function signature for API compatibility

		self.network = Some(magic);
		Ok(())
	}

	/// Offline fallback for clients without a node version. An invalid block
	/// interval returns zero, which transaction builders reject.
	pub fn get_max_valid_until_block_increment(&self) -> u32 {
		MAX_VALID_UNTIL_BLOCK_INCREMENT_BASE
			.checked_div(u64::from(self.milliseconds_per_block))
			.unwrap_or(0) as u32
	}

	/// Checks if a hardfork is enabled at the given block height.
	///
	/// # Arguments
	///
	/// * `hardfork` - The hardfork name (e.g., "HF_Aspidochelone", "HF_Echidna")
	/// * `block_height` - The current block height
	///
	/// # Returns
	///
	/// `true` if the hardfork is enabled at the given block height, `false` otherwise.
	pub fn is_hardfork_enabled(&self, hardfork: &str, block_height: u32) -> bool {
		match self.hardforks.get(hardfork) {
			Some(&activation_height) => block_height >= activation_height,
			None => false,
		}
	}

	/// Gets the activation height for a hardfork.
	///
	/// # Arguments
	///
	/// * `hardfork` - The hardfork name (e.g., "HF_Aspidochelone", "HF_Echidna")
	///
	/// # Returns
	///
	/// The activation block height, or `None` if the hardfork is not configured.
	pub fn get_hardfork_height(&self, hardfork: &str) -> Option<u32> {
		self.hardforks.get(hardfork).copied()
	}

	/// Sets the activation height for a hardfork.
	///
	/// # Arguments
	///
	/// * `hardfork` - The hardfork name (e.g., "HF_Echidna", "HF_Faun")
	/// * `height` - The block height at which the hardfork should activate
	pub fn set_hardfork_height(&mut self, hardfork: &str, height: u32) {
		self.hardforks.insert(hardfork.to_string(), height);
	}

	pub fn mainnet() -> Self {
		Self { network: Some(NeoNetwork::MainNet.to_magic()), ..Self::default() }
	}

	/// Creates a configuration for Neo N3 Testnet (T5).
	pub fn testnet() -> Self {
		let mut hardforks = HashMap::new();
		hardforks.insert("HF_Aspidochelone".to_string(), 210000);
		hardforks.insert("HF_Basilisk".to_string(), 2680000);
		hardforks.insert("HF_Cockatrice".to_string(), 3967000);
		hardforks.insert("HF_Domovoi".to_string(), 4144000);
		hardforks.insert("HF_Echidna".to_string(), 5870000);
		hardforks.insert("HF_Faun".to_string(), 12960000);
		hardforks.insert("HF_Gorgon".to_string(), 17960000);
		hardforks.insert("HF_Huyao".to_string(), 21_560_000);
		// Hardforks after HF_Huyao (Iara, Jackalope) are not config-managed; they are
		// activated on-chain via committee calls to native Policy's `activateHardfork`.

		NeoConfig {
			network: Some(NeoNetwork::TestNet.to_magic()),
			address_version: 53,
			milliseconds_per_block: 15000,
			max_transactions_per_block: 5000, // Higher than mainnet
			memory_pool_max_transactions: 50000,
			max_traceable_blocks: 2102400,
			hardforks,
			initial_gas_distribution: 5200000000000000,
			validators_count: 7,
			standby_committee: vec![
				"023e9b32ea89b94d066e649b124fd50e396ee91369e8e2a6ae1b11c170d022256d".to_string(),
				"03009b7540e10f2562e5fd8fac9eaec25166a58b26e412348ff5a86927bfac22a2".to_string(),
				"02ba2c70f5996f357a43198705859fae2cfea13e1172962800772b3d588a9d4abd".to_string(),
				"03408dcd416396f64783ac587ea1e1593c57d9fea880c8a6a1920e92a259477806".to_string(),
				"02a7834be9b32e2981d157cb5bbd3acb42cfd11ea5c3b10224d7a44e98c5910f1b".to_string(),
				"0214baf0ceea3a66f17e7e1e839ea25fd8bed6cd82e6bb6e68250189065f44ff01".to_string(),
				"030205e9cefaea5a1dfc580af20c8d5aa2468bb0148f1a5e4605fc622c80e604ba".to_string(),
				"025831cee3708e87d78211bec0d1bfee9f4c85ae784762f042e7f31c0d40c329b8".to_string(),
				"02cf9dc6e85d581480d91e88e8cbeaa0c153a046e89ded08b4cefd851e1d7325b5".to_string(),
				"03840415b0a0fcf066bcc3dc92d8349ebd33a6ab1402ef649bae00e5d9f5840828".to_string(),
				"026328aae34f149853430f526ecaa9cf9c8d78a4ea82d08bdf63dd03c4d0693be6".to_string(),
				"02c69a8d084ee7319cfecf5161ff257aa2d1f53e79bf6c6f164cff5d94675c38b3".to_string(),
				"0207da870cedb777fceff948641021714ec815110ca111ccc7a54c168e065bda70".to_string(),
				"035056669864feea401d8c31e447fb82dd29f342a9476cfd449584ce2a6165e4d7".to_string(),
				"0370c75c54445565df62cfe2e76fbec4ba00d1298867972213530cae6d418da636".to_string(),
				"03957af9e77282ae3263544b7b2458903624adc3f5dee303957cb6570524a5f254".to_string(),
				"03d84d22b8753cf225d263a3a782a4e16ca72ef323cfde04977c74f14873ab1e4c".to_string(),
				"02147c1b1d5728e1954958daff2f88ee2fa50a06890a8a9db3fa9e972b66ae559f".to_string(),
				"03c609bea5a4825908027e4ab217e7efc06e311f19ecad9d417089f14927a173d5".to_string(),
				"0231edee3978d46c335e851c76059166eb8878516f459e085c0dd092f0f1d51c21".to_string(),
				"03184b018d6b2bc093e535519732b3fd3f7551c8cffaf4621dd5a0b89482ca66c9".to_string(),
			],
			seed_list: vec![
				"seed1t5.neo.org:20333".to_string(),
				"seed2t5.neo.org:20333".to_string(),
				"seed3t5.neo.org:20333".to_string(),
				"seed4t5.neo.org:20333".to_string(),
				"seed5t5.neo.org:20333".to_string(),
			],
			nns_resolver: H160::from_slice(&hex!("50ac1c37690cc2cfc594472833cf57505d5f46de")),
			allows_transmission_on_fault: false,
		}
	}
}

/// A thread-safe sequence starting at one. Clones share the same sequence.
#[derive(Clone, Debug)]
pub struct Counter {
	count: Arc<AtomicU32>,
}

impl Hash for Counter {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.count.load(Ordering::Relaxed).hash(state);
	}
}

impl PartialEq for Counter {
	fn eq(&self, other: &Self) -> bool {
		Arc::ptr_eq(&self.count, &other.count)
			|| self.count.load(Ordering::Relaxed) == other.count.load(Ordering::Relaxed)
	}
}

impl Default for Counter {
	fn default() -> Self {
		Self::new()
	}
}

impl Counter {
	pub fn new() -> Self {
		Counter { count: Arc::new(AtomicU32::new(1)) }
	}

	/// Return the current value and advance, wrapping from `u32::MAX` to one.
	pub fn get_and_increment(&self) -> u32 {
		// Only the sequence number is shared. No other memory is published.
		self.count
			.update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1).unwrap_or(1))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn counter_clones_compare_and_advance_without_nested_locks() {
		let counter = Counter::new();
		let other = counter.clone();
		assert_eq!(counter, other);
		assert_eq!(counter, Counter::default());
		let workers: Vec<_> = (0..4)
			.map(|_| {
				let counter = counter.clone();
				std::thread::spawn(move || {
					(0..1000).map(|_| counter.get_and_increment()).collect::<Vec<_>>()
				})
			})
			.collect();
		let mut values: Vec<_> =
			workers.into_iter().flat_map(|worker| worker.join().unwrap()).collect();
		values.sort_unstable();
		assert_eq!(values, (1..=4000).collect::<Vec<_>>());
		assert_eq!(other.get_and_increment(), 4001);
		assert_ne!(counter, Counter::new());
		counter.count.store(u32::MAX, Ordering::Relaxed);
		assert_eq!(other.get_and_increment(), u32::MAX);
		assert_eq!(counter.get_and_increment(), 1);
	}

	#[test]
	fn huyao_activates_at_each_network_boundary() {
		for (config, height) in
			[(NeoConfig::mainnet(), 15_990_000), (NeoConfig::testnet(), 21_560_000)]
		{
			assert!(!config.is_hardfork_enabled("HF_Huyao", height - 1));
			assert!(config.is_hardfork_enabled("HF_Huyao", height));
		}
	}

	#[test]
	fn network_magic_agrees_with_presets_and_round_trips() {
		for (network, config, magic) in [
			(NeoNetwork::MainNet, NeoConfig::mainnet(), 860_833_102),
			(NeoNetwork::TestNet, NeoConfig::testnet(), 894_710_606),
		] {
			assert_eq!(network.to_magic(), magic);
			assert_eq!(config.network, Some(magic));
			assert_eq!(NeoNetwork::from_magic(magic), Some(network));
			assert_eq!(network as u32, magic);
		}
		assert_eq!(NeoNetwork::from_magic(1_953_787_457), None);
		assert_eq!(
			NeoNetwork::from_magic(NeoNetwork::PrivateNet.to_magic()),
			Some(NeoNetwork::PrivateNet)
		);
	}

	#[test]
	fn invalid_block_interval_does_not_panic_or_create_a_validity_window() {
		let config = NeoConfig { milliseconds_per_block: 0, ..Default::default() };
		assert_eq!(config.get_max_valid_until_block_increment(), 0);
		assert_eq!(NeoConfig::default().get_max_valid_until_block_increment(), 5760);
	}
}
