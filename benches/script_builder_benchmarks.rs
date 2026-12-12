//! Script builder & transaction assembly benchmarks for the Neo Rust SDK.
//!
//! Micro-benchmarks measure isolated script-builder primitives; macro-benchmarks
//! measure the full transaction-assembly workflow (script + signers + fees +
//! validity window) that an application performs before broadcasting.
//!
//! Run with:
//! ```bash
//! cargo criterion --bench script_builder_benchmarks
//! cargo bench     --bench script_builder_benchmarks
//! ```
//!
//! ## Performance Baselines (v3.3.0, x86_64, release profile)
//!
//! | Operation                          | Class | Target p50 | Target p99 |
//! |------------------------------------|-------|-----------:|-----------:|
//! | `script_builder_simple`            | micro |   ~250 ns  |   <1 µs    |
//! | `script_builder_contract_call`     | micro |   ~1.5 µs  |   <6 µs    |
//! | `transaction_assembly` (macro)     | macro |   ~60 µs   |   <250 µs  |
//!
//! Authoritative numbers live in `target/criterion/**/estimates.json`.

use std::str::FromStr;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use neo3::{
	crypto::{KeyPair, KeyPairExt},
	neo_builder::{
		AccountSigner, ScriptBuilder, ScriptBuilderExt, Signer, Transaction, TransactionBuilder,
		VerificationScript,
	},
	neo_clients::HttpProvider,
	neo_protocol::{Account, AccountTrait},
	neo_types::{ContractParameter, ContractParameterExt, OpCode, ScriptHash},
};
use num_bigint::BigInt;

fn configured_group<'a>(
	c: &'a mut Criterion,
	name: &str,
	sample_size: usize,
) -> criterion::BenchmarkGroup<'a, criterion::measurement::WallTime> {
	let mut group = c.benchmark_group(name);
	group
		.warm_up_time(Duration::from_secs(2))
		.measurement_time(Duration::from_secs(5))
		.sample_size(sample_size);
	group
}

// ---------------------------------------------------------------------------
// MICRO-BENCHMARKS: script builder primitives
// ---------------------------------------------------------------------------

fn bench_script_primitives(c: &mut Criterion) {
	let mut group = configured_group(c, "script/primitives", 200);

	group.bench_function("script_builder_simple", |b| {
		b.iter(|| {
			let mut builder = ScriptBuilder::new();
			builder.push_integer(std::hint::black_box(BigInt::from(42)));
			builder.push_data(std::hint::black_box(b"test".to_vec()));
			builder.op_code(&[std::hint::black_box(OpCode::ADD)]);
			std::hint::black_box(builder.to_bytes())
		});
	});

	let contract_hash = ScriptHash::from_str("0xd2a4cff31913016155e38e474a2c06d08be276cf").unwrap();
	group.bench_function("script_builder_contract_call", |b| {
		b.iter(|| {
			let mut builder = ScriptBuilder::new();
			builder
				.contract_call(
					std::hint::black_box(&contract_hash),
					std::hint::black_box("transfer"),
					std::hint::black_box(&[
						ContractParameter::h160(&contract_hash),
						ContractParameter::h160(&contract_hash),
						ContractParameter::integer(100.into()),
						ContractParameter::any(),
					]),
					None,
				)
				.unwrap();
			std::hint::black_box(builder.to_bytes())
		});
	});

	group.finish();
}

// ---------------------------------------------------------------------------
// MACRO-BENCHMARK: full transaction assembly workflow
// ---------------------------------------------------------------------------

fn bench_transaction_assembly(c: &mut Criterion) {
	let account = Account::create().unwrap();

	let mut group = configured_group(c, "script/transaction", 150);
	group.bench_function("transaction_assembly", |b| {
		// Benchmark the offline assembly stage. TransactionBuilder::build performs
		// RPC fee estimation, which belongs in an integration benchmark with a node.
		b.iter_batched(
			|| (),
			|_| {
				let builder: TransactionBuilder<HttpProvider> = TransactionBuilder::new();
				let builder = builder.set_script(Some(vec![0x00, 0x01, 0x02]));
				let signer: Signer =
					AccountSigner::called_by_entry_hash160(account.get_script_hash())
						.unwrap()
						.into();
				let builder = builder.set_signers(vec![signer]).unwrap();
				let builder = builder.nonce(12345).unwrap();
				let builder = builder.set_additional_system_fee(1_000_000);
				let builder = builder.set_additional_network_fee(500_000);
				let builder = builder.valid_until_block(1_000_000).unwrap();
				std::hint::black_box(builder);
			},
			criterion::BatchSize::SmallInput,
		)
	});
	group.finish();
}

// Generate the participants and their signatures outside the timed loops.
// A 2-of-3 witness exercises both signature verification and key ordering.
fn bench_multisig(c: &mut Criterion) {
	use std::hint::black_box;
	let participants = std::array::from_fn::<_, 3, _>(|_| KeyPair::generate().unwrap());
	let mut keys = participants.each_ref().map(KeyPairExt::public_key_ref);
	let script = VerificationScript::try_from_multi_sig(&mut keys, 2).unwrap();
	let mut unsigned = Transaction::<HttpProvider>::new();
	unsigned.nonce = 12345;
	unsigned.valid_until_block = 1000;
	unsigned.script = vec![0x40];
	unsigned
		.signers
		.push(AccountSigner::none_hash160(script.hash()).unwrap().into());
	let data = unsigned.get_hash_data_for_network(42).unwrap();
	let signatures: Vec<_> = participants[..2]
		.iter()
		.map(|key| (key.public_key_ref(), KeyPairExt::sign(key, &data).unwrap()))
		.collect();
	let mut signed = unsigned.clone();
	signed.add_multi_sig_witness(42, &script, &signatures).unwrap();
	let bytes = signed.try_to_array().unwrap();
	let mut group = configured_group(c, "script/multisig", 100);
	group.bench_function("parse_participants", |b| {
		b.iter(|| black_box(&script).multi_sig_parameters().unwrap())
	});
	group.bench_function("verify_and_assemble", |b| {
		b.iter_batched(
			|| unsigned.clone(),
			|mut tx| {
				tx.add_multi_sig_witness(42, black_box(&script), black_box(&signatures))
					.unwrap();
				black_box(tx)
			},
			criterion::BatchSize::SmallInput,
		)
	});
	group.bench_function("encode_transaction", |b| {
		b.iter(|| black_box(&signed).try_to_array().unwrap())
	});
	group.bench_function("decode_transaction", |b| {
		b.iter(|| Transaction::<HttpProvider>::from_bytes(black_box(&bytes)).unwrap())
	});
	group.finish();
}

criterion_group!(
	script_builder_benches,
	bench_script_primitives,
	bench_transaction_assembly,
	bench_multisig
);
criterion_main!(script_builder_benches);
