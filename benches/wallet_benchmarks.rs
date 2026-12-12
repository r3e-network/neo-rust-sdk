//! Wallet operation benchmarks for the Neo Rust SDK.
//!
//! Establishes baselines for wallet lifecycle operations: creation, account
//! addition/derivation, scrypt-based encryption/decryption, password
//! verification, and backup/recovery round-trips.
//!
//! Run with:
//! ```bash
//! cargo criterion --bench wallet_benchmarks
//! cargo bench     --bench wallet_benchmarks
//! ```
//!
//! ## Performance Baselines (v3.3.0, x86_64, release profile)
//!
//! | Operation                              | Class | Note                       |
//! |----------------------------------------|-------|----------------------------|
//! | `wallet_creation`                      | micro | includes first keypair            |
//! | `account_addition`                     | micro | one keypair + insertion           |
//! | `encrypt_sequential/1`                    | macro | scrypt KDF dominated       |
//! | `encrypt_parallel_10_accounts`         | macro | rayon-parallel scrypt      |
//! | `password_verify_correct`              | macro | single scrypt decrypt      |
//! | `backup_5_accounts` / `recover_*`      | macro | serialization + IO         |
//!
//! NOTE: scrypt is intentionally CPU-expensive, so encryption/decryption
//! benchmarks use small sample sizes to keep wall-clock time bounded while
//! still yielding stable p50/p95/p99 estimates. Absolute timings are dominated
//! by the wallet's configured scrypt work factor, not SDK overhead.

use std::time::Duration;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use neo3::{
	neo_protocol::{Account, AccountTrait},
	neo_types::ScriptHash,
	neo_wallets::{Wallet, WalletBackup, WalletTrait},
	sdk::hd_wallet::{DerivationPath, HDWallet},
};
use tempfile::TempDir;

/// Fast group config for cheap operations (creation, account add).
fn fast_group<'a>(
	c: &'a mut Criterion,
	name: &str,
) -> criterion::BenchmarkGroup<'a, criterion::measurement::WallTime> {
	let mut group = c.benchmark_group(name);
	group
		.warm_up_time(Duration::from_secs(1))
		.measurement_time(Duration::from_secs(4))
		.sample_size(150);
	group
}

/// Slow group config for scrypt-heavy operations. Small sample size keeps the
/// overall run bounded; Criterion still computes robust percentile estimates.
fn kdf_group<'a>(
	c: &'a mut Criterion,
	name: &str,
) -> criterion::BenchmarkGroup<'a, criterion::measurement::WallTime> {
	let mut group = c.benchmark_group(name);
	group
		.warm_up_time(Duration::from_secs(1))
		.measurement_time(Duration::from_secs(8))
		.sample_size(10);
	group
}

fn seeded_wallet(count: usize) -> Wallet {
	let mut wallet = Wallet::default();
	for _ in 0..count {
		wallet.add_account(Account::create().unwrap());
	}
	assert_eq!(wallet.accounts.len(), count);
	wallet
}

// ---------------------------------------------------------------------------
// MICRO-BENCHMARKS: wallet structure & account derivation
// ---------------------------------------------------------------------------

fn bench_wallet_lifecycle(c: &mut Criterion) {
	let mut group = fast_group(c, "wallet/lifecycle");

	group.bench_function("wallet_creation", |b| {
		b.iter(|| std::hint::black_box(Wallet::try_new().unwrap()))
	});

	group.bench_function("account_addition", |b| {
		b.iter(|| {
			let mut wallet = Wallet::default();
			let account = Account::create().unwrap();
			wallet.add_account(account);
			std::hint::black_box(wallet)
		});
	});

	group.finish();
}

/// Time only construction, with deterministic watch-only inputs prepared outside the timer.
fn bench_from_accounts(c: &mut Criterion) {
	let mut group = fast_group(c, "wallet/from_accounts");
	for count in [500u64, 2000, 4000] {
		let accounts: Vec<_> = (1..=count)
			.map(|i| Account::from_script_hash(&ScriptHash::from_low_u64_be(i)).unwrap())
			.collect();
		group.throughput(criterion::Throughput::Elements(count));
		group.bench_function(BenchmarkId::from_parameter(count), |b| {
			b.iter_batched(
				|| accounts.clone(),
				|batch| Wallet::from_accounts(batch).unwrap(),
				criterion::BatchSize::PerIteration,
			)
		});
	}
	group.finish();
}

// ---------------------------------------------------------------------------
// MACRO-BENCHMARKS: encryption / decryption (scrypt KDF)
// ---------------------------------------------------------------------------

fn bench_encryption(c: &mut Criterion) {
	let mut group = kdf_group(c, "wallet/encryption");
	let password = "benchmark_password_123";

	// Sequential encryption scaling across account counts.
	for count in [1usize, 10] {
		let base = seeded_wallet(count);
		group.bench_with_input(BenchmarkId::new("encrypt_sequential", count), &count, |b, _| {
			b.iter_batched(
				|| base.clone(),
				|mut wallet| {
					wallet.encrypt_accounts(password).unwrap();
					std::hint::black_box(())
				},
				criterion::BatchSize::SmallInput,
			)
		});
	}

	// Parallel encryption for a larger wallet (rayon work-stealing path).
	let base_parallel = seeded_wallet(10);
	group.bench_function("encrypt_parallel_10_accounts", |b| {
		b.iter_batched(
			|| base_parallel.clone(),
			|mut wallet| {
				wallet.encrypt_accounts_parallel(password).unwrap();
				std::hint::black_box(())
			},
			criterion::BatchSize::SmallInput,
		)
	});

	group.finish();
}

fn bench_password_verification(c: &mut Criterion) {
	let mut group = kdf_group(c, "wallet/decryption");

	let mut wallet = seeded_wallet(1);
	wallet.encrypt_accounts("correct_password").unwrap();

	// Correct password exercises the full scrypt decrypt success path.
	group.bench_function("password_verify_correct", |b| {
		b.iter(|| std::hint::black_box(wallet.verify_password("correct_password")))
	});

	// The single encrypted account also exercises the rejection path.
	group.bench_function("password_verify_incorrect", |b| {
		b.iter(|| std::hint::black_box(wallet.verify_password("wrong_password")))
	});

	group.finish();
}

// ---------------------------------------------------------------------------
// MACRO-BENCHMARKS: backup / recovery workflows
// ---------------------------------------------------------------------------

fn bench_backup_recovery(c: &mut Criterion) {
	let mut group = kdf_group(c, "wallet/backup_recovery");

	let mut wallet = seeded_wallet(5);
	wallet.encrypt_accounts("test_password").unwrap();

	group.bench_function("backup_5_accounts", |b| {
		b.iter_batched(
			|| {
				// Keep the TempDir alive through the routine; dropping it in the
				// setup closure would delete the dir before the backup writes.
				let temp_dir = TempDir::new().unwrap();
				let backup_path = temp_dir.path().join("benchmark_wallet.json");
				(temp_dir, backup_path)
			},
			|(temp_dir, backup_path)| {
				WalletBackup::backup(&wallet, backup_path).unwrap();
				std::hint::black_box(());
				drop(temp_dir);
			},
			criterion::BatchSize::SmallInput,
		);
	});

	// Prepare a persistent backup for the recovery benchmark.
	let temp_dir = TempDir::new().unwrap();
	let backup_path = temp_dir.path().join("recovery_benchmark.json");
	WalletBackup::backup(&wallet, backup_path.clone()).unwrap();

	group.bench_function("recover_5_accounts", |b| {
		b.iter(|| std::hint::black_box(WalletBackup::recover(backup_path.clone()).unwrap()))
	});

	group.finish();
}

// Compare the same 32 addresses from a fresh cache. Wallet construction
// and mnemonic processing happen outside the timed portion of each sample.
fn bench_hd_derivation(c: &mut Criterion) {
	use criterion::BatchSize;
	const COUNT: u32 = 32;
	let fresh = || {
		HDWallet::from_phrase(
			"abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
			None,
			bip39::Language::English,
		)
		.unwrap()
	};
	let mut group = c.benchmark_group("wallet/hd");
	group
		.warm_up_time(Duration::from_secs(1))
		.measurement_time(Duration::from_secs(4))
		.sample_size(20);
	group.bench_function("individual_32", |b| {
		b.iter_batched_ref(
			fresh,
			|wallet| {
				(0..COUNT)
					.map(|index| {
						wallet.derive_path(DerivationPath::new_neo(0, index).unwrap()).unwrap()
					})
					.collect::<Vec<_>>()
			},
			BatchSize::PerIteration,
		)
	});
	group.bench_function("batch_32", |b| {
		b.iter_batched_ref(
			fresh,
			|wallet| wallet.derive_addresses(0, 0, COUNT).unwrap(),
			BatchSize::PerIteration,
		)
	});
	group.finish();
}

criterion_group!(
	wallet_benches,
	bench_hd_derivation,
	bench_wallet_lifecycle,
	bench_from_accounts,
	bench_encryption,
	bench_password_verification,
	bench_backup_recovery,
);
criterion_main!(wallet_benches);
