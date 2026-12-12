//! Local fee and script-building benchmarks.
//!
//! Run cargo bench --locked -p neo3 --bench gas_estimator_benchmarks.
//! The fee cases exercise the SDK's integer priority margins and both wire
//! formats for gas consumption. The decimal cases include NEP-11 shares and
//! NEP-17 amounts. These measurements exclude RPC latency.

use std::time::Duration;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use neo3::neo_builder::{GasEstimator, ScriptBuilder, ScriptBuilderExt, parse_gas_consumed};
use neo3::neo_types::OpCode;
use neo3::sdk::{DecimalAmount, FeePriority};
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
// MICRO-BENCHMARKS: fee arithmetic
// ---------------------------------------------------------------------------

/// Fee estimation accuracy math and margin computation across load levels.
fn bench_gas_calculations(c: &mut Criterion) {
	let mut group = configured_group(c, "gas/calculations", 300);

	group.bench_function("accuracy_calculation", |b| {
		b.iter(|| {
			GasEstimator::calculate_estimation_accuracy(
				std::hint::black_box(1100),
				std::hint::black_box(1000),
			)
		})
	});

	// Use distinct IDs so legacy floating-point measurements cannot serve as
	// the baseline for the SDK's integer fee policy.
	for gas in [1u64, 25, 1_000, 984_030, 10_000_000, i64::MAX as u64] {
		group.bench_with_input(BenchmarkId::new("apply_medium_priority", gas), &gas, |b, &base| {
			b.iter(|| FeePriority::Medium.apply(std::hint::black_box(base)))
		});
	}
	for (format, quote) in [("base_units", "984030"), ("decimal", "0.0098403")] {
		assert_eq!(parse_gas_consumed(quote).unwrap(), 984_030);
		group.bench_with_input(
			BenchmarkId::new("parse_gas_consumed", format),
			&quote,
			|b, quote| b.iter(|| parse_gas_consumed(std::hint::black_box(quote)).unwrap()),
		);
	}

	group.finish();
}

// ---------------------------------------------------------------------------
// MICRO / MACRO BENCHMARKS: script assembly feeding fee estimation
// ---------------------------------------------------------------------------

/// Exact display input to base units and back, including high precision.
fn bench_decimal_amounts(c: &mut Criterion) {
	let mut group = configured_group(c, "amounts/parse_and_format", 100);
	for (text, scale, expected) in [
		("42", 0, "42"),
		("0.05", 2, "5"),
		("0.00000001", 8, "1"),
		("0.98765432109876543210", 20, "98765432109876543210"),
	] {
		let amount = DecimalAmount::parse(text, scale).unwrap();
		assert_eq!(amount.raw(), expected);
		assert_eq!(amount.to_fixed_string(), text);
		group.bench_with_input(
			BenchmarkId::from_parameter(scale),
			&(text, scale),
			|b, &(text, scale)| {
				b.iter(|| {
					DecimalAmount::parse(std::hint::black_box(text), std::hint::black_box(scale))
						.unwrap()
						.to_fixed_string()
				});
			},
		);
	}
	group.finish();
}

/// Small, fixed-shape scripts (micro) and a packed 100-element script (macro).
fn bench_script_building(c: &mut Criterion) {
	let mut group = configured_group(c, "gas/script_building", 200);

	group.bench_function("simple_script", |b| {
		b.iter(|| {
			ScriptBuilder::new()
				.push_integer(std::hint::black_box(BigInt::from(42)))
				.push_integer(std::hint::black_box(BigInt::from(13)))
				.op_code(&[OpCode::ADD])
				.to_bytes()
		})
	});

	group.bench_function("complex_script", |b| {
		b.iter(|| {
			let mut builder = ScriptBuilder::new();
			for i in 0..100 {
				builder.push_integer(std::hint::black_box(BigInt::from(i)));
			}
			builder.push_integer(std::hint::black_box(BigInt::from(100)));
			builder.pack().to_bytes()
		})
	});

	group.bench_function("string_script", |b| {
		let test_string_bytes = "Hello, Neo Blockchain!".as_bytes().to_vec();
		let world_bytes = "World".as_bytes().to_vec();
		b.iter(|| {
			ScriptBuilder::new()
				.push_data(std::hint::black_box(test_string_bytes.clone()))
				.push_data(std::hint::black_box(world_bytes.clone()))
				.op_code(&[OpCode::CAT])
				.to_bytes()
		})
	});

	group.finish();
}

/// Script compilation speed scaling with instruction count. Throughput is
/// reported in elements so per-push cost regressions are visible.
fn bench_script_sizes(c: &mut Criterion) {
	let mut group = configured_group(c, "gas/script_sizes", 100);

	for size in [10u64, 50, 100, 500, 1000, 5000] {
		group.throughput(Throughput::Elements(size));
		group.bench_with_input(BenchmarkId::from_parameter(size), &size, |b, &size| {
			b.iter(|| {
				let mut builder = ScriptBuilder::new();
				for i in 0..size {
					builder.push_integer(std::hint::black_box(BigInt::from(i)));
				}
				builder.to_bytes()
			})
		});
	}

	group.finish();
}

/// Individual and batched opcode emission.
fn bench_opcode_emission(c: &mut Criterion) {
	let mut group = configured_group(c, "gas/opcode_emission", 200);

	group.bench_function("single_opcode", |b| {
		b.iter(|| {
			let opcode = std::hint::black_box(OpCode::NOP);
			ScriptBuilder::new().op_code(&[opcode]).to_bytes()
		})
	});

	group.bench_function("multiple_opcodes", |b| {
		b.iter(|| {
			ScriptBuilder::new()
				.op_code(&[
					std::hint::black_box(OpCode::PUSH1),
					std::hint::black_box(OpCode::PUSH2),
					std::hint::black_box(OpCode::ADD),
					std::hint::black_box(OpCode::PUSH3),
					std::hint::black_box(OpCode::MUL),
				])
				.to_bytes()
		})
	});

	group.bench_function("opcode_with_params", |b| {
		let syscall_arg = vec![0u8; 4];
		b.iter(|| {
			ScriptBuilder::new()
				.op_code_with_arg(OpCode::SYSCALL, std::hint::black_box(syscall_arg.clone()))
				.to_bytes()
		})
	});

	group.finish();
}

criterion_group!(
	gas_benches,
	bench_gas_calculations,
	bench_decimal_amounts,
	bench_script_building,
	bench_script_sizes,
	bench_opcode_emission,
);
criterion_main!(gas_benches);
