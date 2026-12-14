use super::*;
use crate::neo_builder::{BuilderError, VerificationScript, Witness, WitnessExt};
use crate::neo_crypto::{KeyPair, KeyPairExt, Secp256r1PublicKeyExt};
use crate::neo_protocol::AccountTrait;

#[tokio::test]
async fn signing_rejects_locked_or_mismatched_accounts_before_fee_queries() {
	use crate::{builder::AccountSigner, neo_clients::MockProvider};
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let mut account = Account::create().unwrap();
	for locked in [true, false] {
		account.is_locked = locked;
		if !locked {
			account.key_pair = Some(KeyPair::generate().unwrap());
		}
		let tx = TransactionBuilder::with_client(&client)
			.extend_script(vec![0x40])
			.set_signers(vec![AccountSigner::none(&account).unwrap().into()])
			.unwrap();
		let err = tx.sign().await.unwrap_err();
		assert!(err.to_string().contains(if locked { "locked" } else { "key" }), "{err}");
		assert!(provider.take_requests().is_empty());
	}
}

#[test]
fn builder_rejects_oracle_failure_with_a_result_before_fee_queries() {
	use crate::{
		builder::{AccountSigner, OracleResponse, OracleResponseCode},
		neo_clients::MockProvider,
	};
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let tx = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x40])
		.set_signers(vec![AccountSigner::none_hash160(H160::zero()).unwrap().into()])
		.unwrap()
		.add_attributes(vec![TransactionAttribute::OracleResponse(OracleResponse::new(
			7,
			OracleResponseCode::Timeout,
			vec![1],
		))])
		.unwrap();
	assert!(tx.validate().is_err());
}

#[test]
fn checked_fees_cannot_wrap_or_hide_negative_node_values() {
	assert_eq!(checked_fee(1, i64::MAX as u64 - 1).unwrap(), i64::MAX);
	assert!(checked_fee(2, u64::MAX).is_err());
	assert!(checked_fee(i64::MAX, 1).is_err());
	assert!(checked_fee(-1, 10).is_err());
}

#[test]
fn excessive_additional_fees_are_rejected_before_any_rpc() {
	use crate::neo_builder::AccountSigner;
	use crate::neo_clients::MockProvider;
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let account = Account::create().unwrap();
	let builder = TransactionBuilder::with_client(&client)
		.set_signers(vec![AccountSigner::called_by_entry(&account).unwrap().into()])
		.unwrap()
		.set_script(Some(vec![1]));
	assert!(builder.is_ready());
	assert!(!builder.clone().set_additional_system_fee(u64::MAX).is_ready());
	assert!(!builder.clone().set_additional_network_fee(u64::MAX).is_ready());
	assert!(
		!builder
			.set_additional_system_fee(i64::MAX as u64)
			.set_additional_network_fee(1)
			.is_ready()
	);
	assert!(provider.take_requests().is_empty());
}

#[test]
fn multisig_witness_preserves_imported_key_order_and_rejects_inconsistent_metadata() {
	use crate::neo_clients::HttpProvider;
	type Builder = TransactionBuilder<'static, HttpProvider>;
	let first = KeyPair::generate().unwrap();
	let second = KeyPair::generate().unwrap();
	let message = [7; 36];
	let sig_a = KeyPairExt::sign(&first, &message).unwrap();
	let sig_b = KeyPairExt::sign(&second, &message).unwrap();
	let collected = [(first.public_key_ref(), sig_a), (second.public_key_ref(), sig_b)];
	let mut keys = [first.public_key_ref(), second.public_key_ref()];
	let mut raw = VerificationScript::from_multi_sig(&mut keys, 2).script().clone();
	// Import the same two participants in the opposite script order.
	let (left, right) = raw[1..71].split_at_mut(35);
	left.swap_with_slice(right);
	let script = VerificationScript::from(raw.clone());
	let mut account = Account::from_verification_script(&script).unwrap();
	let witness =
		Builder::create_multi_sig_witness_for_account(&account, &collected, &message).unwrap();
	assert_eq!(witness.verification_script(), raw);
	let signatures =
		crate::builder::InvocationScript::new_with_script(witness.invocation_script().to_vec())
			.get_signatures();
	assert_eq!(signatures.len(), 2);
	for (key, sig) in keys.iter().rev().zip(signatures) {
		key.verify(&message, &sig).unwrap();
	}

	let stale = Builder::create_multi_sig_witness_for_account(&account, &collected, &[8; 36]);
	assert!(matches!(stale, Err(BuilderError::SignerConfiguration(_))));
	let swapped = [
		(collected[0].0.clone(), collected[1].1.clone()),
		(collected[1].0.clone(), collected[0].1.clone()),
	];
	assert!(Builder::create_multi_sig_witness_for_account(&account, &swapped, &message).is_err());
	account.signing_threshold = Some(1);
	assert!(Builder::create_multi_sig_witness_for_account(&account, &collected, &message).is_err());
	account.signing_threshold = Some(2);
	account.nr_of_participants = Some(3);
	assert!(Builder::create_multi_sig_witness_for_account(&account, &collected, &message).is_err());
	account.nr_of_participants = Some(2);
	account.verification_script = Some(VerificationScript::from_multi_sig(&mut keys, 2));
	assert!(Builder::create_multi_sig_witness_for_account(&account, &collected, &message).is_err());
}

#[test]
fn repeated_keys_do_not_satisfy_a_multisig_threshold() {
	let key = KeyPair::generate().unwrap();
	let sig = KeyPairExt::sign(&key, &[7; 36]).unwrap();
	let mut keys = vec![key.public_key_ref(), key.public_key_ref()];
	assert!(
		Witness::create_multi_sig_witness(2, vec![(key.public_key_ref(), sig)], keys.clone())
			.is_err()
	);
	assert!(Account::multi_sig_from_public_keys(&mut keys, 2).is_err());
}

#[test]
fn test_create_multi_sig_witness_for_account_success() {
	// Create 3 key pairs
	let key_pair1 = KeyPair::generate().unwrap();
	let key_pair2 = KeyPair::generate().unwrap();
	let key_pair3 = KeyPair::generate().unwrap();

	let mut public_keys =
		vec![key_pair1.public_key_ref(), key_pair2.public_key_ref(), key_pair3.public_key_ref()];

	// Create a 2-of-3 multisig account
	let threshold = 2u32;
	let account = Account::multi_sig_from_public_keys(&mut public_keys, threshold).unwrap();

	// Sign a test message with 2 key pairs (meeting threshold)
	let message = vec![0u8; 32];
	let sig1 = KeyPairExt::sign(&key_pair1, &message).unwrap();
	let sig2 = KeyPairExt::sign(&key_pair2, &message).unwrap();

	let collected = vec![(key_pair1.public_key_ref(), sig1), (key_pair2.public_key_ref(), sig2)];

	// This should succeed
	let result = TransactionBuilder::<crate::neo_clients::HttpProvider>::create_multi_sig_witness_for_account(
			&account,
			&collected,
			&message,
		);
	assert!(result.is_ok(), "Multi-sig witness creation should succeed with enough signatures");

	let witness = result.unwrap();
	// Verify the witness has a verification script
	assert!(!witness.verification_script().is_empty());
}

#[test]
fn test_create_multi_sig_witness_for_account_below_threshold() {
	// Create 3 key pairs
	let key_pair1 = KeyPair::generate().unwrap();
	let key_pair2 = KeyPair::generate().unwrap();
	let key_pair3 = KeyPair::generate().unwrap();

	let mut public_keys =
		vec![key_pair1.public_key_ref(), key_pair2.public_key_ref(), key_pair3.public_key_ref()];

	// Create a 2-of-3 multisig account
	let threshold = 2u32;
	let account = Account::multi_sig_from_public_keys(&mut public_keys, threshold).unwrap();

	// Sign with only 1 key pair (below threshold)
	let message = vec![0u8; 32];
	let sig1 = KeyPairExt::sign(&key_pair1, &message).unwrap();

	let collected = vec![(key_pair1.public_key_ref(), sig1)];

	// This should fail
	let result = TransactionBuilder::<crate::neo_clients::HttpProvider>::create_multi_sig_witness_for_account(
			&account,
			&collected,
			&message,
		);
	assert!(result.is_err(), "Multi-sig witness creation should fail below threshold");

	let err = result.unwrap_err();
	assert!(matches!(err, BuilderError::SignerConfiguration(_)));
}

#[test]
fn test_create_multi_sig_witness_ignores_non_participant_signatures() {
	// Create 3 participant key pairs
	let key_pair1 = KeyPair::generate().unwrap();
	let key_pair2 = KeyPair::generate().unwrap();
	let key_pair3 = KeyPair::generate().unwrap();

	// Create an outsider key pair (not a participant)
	let outsider_key_pair = KeyPair::generate().unwrap();

	let mut public_keys =
		vec![key_pair1.public_key_ref(), key_pair2.public_key_ref(), key_pair3.public_key_ref()];

	// Create a 2-of-3 multisig account
	let threshold = 2u32;
	let account = Account::multi_sig_from_public_keys(&mut public_keys, threshold).unwrap();

	// Sign with 1 participant and 1 outsider
	let message = vec![0u8; 32];
	let sig1 = KeyPairExt::sign(&key_pair1, &message).unwrap();
	let outsider_sig = KeyPairExt::sign(&outsider_key_pair, &message).unwrap();

	let collected = vec![
		(key_pair1.public_key_ref(), sig1),
		(outsider_key_pair.public_key_ref(), outsider_sig),
	];

	// This should fail because only 1 valid participant signature (outsider doesn't count)
	let result = TransactionBuilder::<crate::neo_clients::HttpProvider>::create_multi_sig_witness_for_account(
			&account,
			&collected,
			&message,
		);
	assert!(result.is_err(), "Should reject non-participant signatures");
}

#[test]
fn test_add_multi_sig_signature_and_set_multi_sig_signatures() {
	let builder: TransactionBuilder<crate::neo_clients::HttpProvider> = TransactionBuilder::new();

	let key_pair = KeyPair::generate().unwrap();
	let message = vec![0u8; 32];
	let signature = KeyPairExt::sign(&key_pair, &message).unwrap();

	let signer_hash = H160::random();

	// Test add_multi_sig_signature
	let builder =
		builder.add_multi_sig_signature(&signer_hash, key_pair.public_key_ref(), signature.clone());
	assert_eq!(builder.multi_sig_signatures.get(&signer_hash).unwrap().len(), 1);

	// Add another signature
	let key_pair2 = KeyPair::generate().unwrap();
	let signature2 = KeyPairExt::sign(&key_pair2, &message).unwrap();
	let builder =
		builder.add_multi_sig_signature(&signer_hash, key_pair2.public_key_ref(), signature2);
	assert_eq!(builder.multi_sig_signatures.get(&signer_hash).unwrap().len(), 2);

	// Test set_multi_sig_signatures (should replace)
	let new_signatures = vec![(key_pair.public_key_ref(), signature)];
	let builder = builder.set_multi_sig_signatures(&signer_hash, new_signatures);
	assert_eq!(builder.multi_sig_signatures.get(&signer_hash).unwrap().len(), 1);
}

#[test]
fn test_create_multi_sig_witness_deduplicates_same_participant_signature() {
	let key_pair1 = KeyPair::generate().unwrap();
	let key_pair2 = KeyPair::generate().unwrap();
	let mut public_keys = vec![key_pair1.public_key_ref(), key_pair2.public_key_ref()];
	let account = Account::multi_sig_from_public_keys(&mut public_keys, 2).unwrap();

	let message = vec![0u8; 32];
	let sig1 = KeyPairExt::sign(&key_pair1, &message).unwrap();
	let collected =
		vec![(key_pair1.public_key_ref(), sig1.clone()), (key_pair1.public_key_ref(), sig1)];

	let result = TransactionBuilder::<crate::neo_clients::HttpProvider>::create_multi_sig_witness_for_account(
			&account,
			&collected,
			&message,
		);
	assert!(result.is_err(), "Duplicate signatures from one participant must not meet threshold");
}
