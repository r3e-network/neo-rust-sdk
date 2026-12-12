//! Local benchmarks for key generation, signing and verification of SHA-256
//! digests, hashing, account creation and WIF round trips.
//!
//! Run with cargo bench --locked -p neo3 --bench crypto_benchmarks.
//! A failed verification aborts the benchmark. The benchmark workflow compares
//! means across revisions and reports percentiles from Criterion's samples.

use std::time::Duration;

use criterion::{
	BenchmarkId, Criterion, SamplingMode, Throughput, criterion_group, criterion_main,
};
use neo3::{
	neo_crypto::{HashableForVec, KeyPair, KeyPairExt, Secp256r1PublicKeyExt},
	neo_protocol::{Account, AccountTrait},
};

/// Shared sampling settings for the cryptographic microbenchmarks.
fn micro_group<'a>(
	c: &'a mut Criterion,
	name: &str,
) -> criterion::BenchmarkGroup<'a, criterion::measurement::WallTime> {
	let mut group = c.benchmark_group(name);
	group
		.warm_up_time(Duration::from_secs(2))
		.measurement_time(Duration::from_secs(5))
		.sample_size(200)
		.sampling_mode(SamplingMode::Auto);
	group
}

// ---------------------------------------------------------------------------
// MICRO-BENCHMARKS: individual cryptographic primitives
// ---------------------------------------------------------------------------

/// ECDSA key-pair generation over secp256r1.
fn bench_key_generation(c: &mut Criterion) {
	let mut group = micro_group(c, "crypto/keygen");
	group.bench_function("key_pair_generation", |b| {
		b.iter(|| std::hint::black_box(KeyPair::generate().unwrap()))
	});
	group.finish();
}

/// ECDSA signing over a precomputed 32-byte digest.
fn bench_signing(c: &mut Criterion) {
	let key_pair = KeyPair::generate().unwrap();
	let message = b"Neo N3 signing benchmark payload - deterministic content.";
	let message_hash = message.sha256();

	let mut group = micro_group(c, "crypto/sign");
	group.bench_function("ecdsa_sign_prehash", |b| {
		b.iter(|| {
			std::hint::black_box(
				key_pair.private_key_ref().unwrap().sign_prehash(&message_hash).unwrap(),
			)
		});
	});
	group.finish();
}

/// ECDSA signature verification.
fn bench_verification(c: &mut Criterion) {
	let key_pair = KeyPair::generate().unwrap();
	let message = b"Neo N3 signing benchmark payload - deterministic content.";
	let message_hash = message.sha256();
	let signature = key_pair.private_key_ref().unwrap().sign_prehash(&message_hash).unwrap();

	let mut group = micro_group(c, "crypto/verify");
	group.bench_function("ecdsa_verify", |b| {
		b.iter(|| {
			key_pair
				.public_key_ref()
				.verify_prehash(std::hint::black_box(&message_hash), &signature)
				.expect("benchmark signature must verify")
		});
	});
	group.finish();
}

/// SHA-256 double-hash (`hash256`) across representative payload sizes.
/// Throughput is reported so byte-normalised regressions are visible.
fn bench_hashing(c: &mut Criterion) {
	let mut group = micro_group(c, "crypto/hash256");
	// Hashing large buffers is slower; reduce sample size to keep wall-time sane.
	group.sample_size(100);

	for size in [64usize, 256, 1024, 16 * 1024, 1024 * 1024] {
		let data = vec![0u8; size];
		group.throughput(Throughput::Bytes(size as u64));
		group.bench_with_input(BenchmarkId::from_parameter(size), &data, |b, data| {
			b.iter(|| std::hint::black_box(data.sha256()))
		});
	}
	group.finish();
}

// ---------------------------------------------------------------------------
// MACRO-BENCHMARKS: full derivation workflows built on the primitives above
// ---------------------------------------------------------------------------

/// Full account creation workflow (keygen + address derivation + metadata).
fn bench_account_creation(c: &mut Criterion) {
	let mut group = micro_group(c, "crypto/account");
	group.bench_function("account_create", |b| {
		b.iter(|| std::hint::black_box(Account::create().unwrap()))
	});

	let key_pair = KeyPair::generate().unwrap();
	group.bench_function("address_from_public_key", |b| {
		b.iter(|| {
			let account = Account::from_key_pair(key_pair.clone(), None, None).unwrap();
			std::hint::black_box(account.get_address())
		});
	});
	group.finish();
}

/// WIF export/import round-trip (base58 + checksum + key material handling).
fn bench_wif_roundtrip(c: &mut Criterion) {
	let key_pair = KeyPair::generate().unwrap();
	let wif = key_pair.export_as_wif().unwrap();

	let mut group = micro_group(c, "crypto/wif");
	group.bench_function("wif_export", |b| {
		b.iter(|| std::hint::black_box(key_pair.export_as_wif().unwrap()))
	});
	group.bench_function("wif_import", |b| {
		b.iter(|| std::hint::black_box(Account::from_wif(&wif).unwrap()))
	});
	group.bench_function("wif_roundtrip", |b| {
		b.iter(|| {
			let exported = key_pair.export_as_wif().unwrap();
			std::hint::black_box(Account::from_wif(&exported).unwrap())
		})
	});
	group.finish();
}

criterion_group!(
	crypto_benches,
	bench_key_generation,
	bench_signing,
	bench_verification,
	bench_hashing,
	bench_account_creation,
	bench_wif_roundtrip,
);
criterion_main!(crypto_benches);
