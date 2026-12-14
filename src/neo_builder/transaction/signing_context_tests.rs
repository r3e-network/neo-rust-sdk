use super::*;
use crate::{
	builder::AccountSigner,
	crypto::{KeyPair, KeyPairExt},
	neo_clients::MockProvider,
};

const MAGIC: u32 = 42;

fn transaction(scripts: &[&VerificationScript]) -> Transaction<'static, MockProvider> {
	let mut tx = Transaction::new();
	tx.script = vec![0x40];
	tx.valid_until_block = 100;
	for script in scripts {
		tx.signers.push(AccountSigner::none_hash160(script.hash()).unwrap().into());
	}
	tx
}

fn exchange(state: &TransactionSigningContext) -> TransactionSigningContext {
	let json = serde_json::to_vec(&state.to_context()).unwrap();
	let received = serde_json::from_slice(&json).unwrap();
	let imported = TransactionSigningContext::from_context(&received, MAGIC).unwrap();
	assert_eq!(serde_json::to_vec(&imported.to_context()).unwrap(), json);
	imported
}

#[test]
fn contract_signer_json_keeps_identity_with_verification_parameters() {
	use crate::builder::{ContractSigner, SignerTrait};
	let mut signer =
		ContractSigner::global(H160::from_low_u64_be(3), &[ContractParameter::integer(2.into())]);
	let json = serde_json::to_value(&signer).unwrap();
	assert_eq!(serde_json::from_value::<ContractSigner>(json.clone()).unwrap(), signer);
	let mut legacy = json.clone();
	legacy.as_object_mut().unwrap().remove("contract_hash");
	assert_eq!(serde_json::from_value::<ContractSigner>(legacy).unwrap(), signer);
	let mut mismatch = json;
	mismatch["contract_hash"] = serde_json::json!(H160::from_low_u64_be(8));
	assert!(serde_json::from_value::<ContractSigner>(mismatch).is_err());
	signer.set_signer_hash(H160::from_low_u64_be(5));
	let json = serde_json::to_value(&signer).unwrap();
	assert_eq!(json["contract_hash"], json["signer_hash"]);
}

#[test]
fn deployed_contract_context_retains_parameters_in_neo_order() {
	use crate::builder::ContractSigner;
	let hash = H160::from_low_u64_be(3);
	let params = [ContractParameter::string("neo".into()), ContractParameter::integer(2.into())];
	let contract = ContractSigner::called_by_entry(hash, &params);
	let mut tx = transaction(&[]);
	tx.signers.push(contract.into());
	let state = TransactionSigningContext::new(&tx, MAGIC).unwrap();
	let json = serde_json::to_value(state.to_context()).unwrap();
	let item = &json["items"][format!("{hash:#x}")];
	assert_eq!(item["parameters"], serde_json::json!([params[1], params[0]]));
	assert!(item["script"].is_null());
	assert_eq!(item["signatures"], serde_json::json!({}));
	assert!(state.is_complete());
	let signed = state.finish::<MockProvider>().unwrap();
	assert!(signed.witnesses[0].verification_script().is_empty());
	assert_eq!(signed.witnesses[0].invocation_script(), b"\x0c\x03neo\x12");
}

#[tokio::test]
async fn contract_pricing_and_both_signing_paths_use_identical_invocations() {
	use crate::{
		builder::TransactionBuilder,
		neo_clients::{APITrait, RpcClient, node_version_json},
		neo_protocol::{Account, AccountTrait},
	};
	use serde_json::json;
	let provider = MockProvider::new();
	provider.push_result("getversion", node_version_json());
	provider.push_result(
		"invokescript",
		json!({
			"script":"EQ==","state":"HALT","gasconsumed":"30","exception":null,"stack":[]
		}),
	);
	provider.push_result("calculatenetworkfee", json!({"networkfee":500}));
	let client = RpcClient::new(provider.clone());
	let magic = client.network().await.unwrap();
	let pair = KeyPair::generate().unwrap();
	let account = Account::from_key_pair(pair.clone(), None, None).unwrap();
	let script = VerificationScript::from_public_key(&pair.public_key_ref());
	let contract = ContractSigner::called_by_entry(
		H160::from_low_u64_be(7),
		&[
			ContractParameter::array(vec![
				ContractParameter::integer(2.into()),
				ContractParameter::integer(3.into()),
			]),
			ContractParameter::string("ok".into()),
		],
	);
	let builder = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x11])
		.valid_until_block(100)
		.unwrap()
		.set_signers(vec![
			AccountSigner::called_by_entry(&account).unwrap().into(),
			contract.clone().into(),
		])
		.unwrap();
	let tx = builder.clone().get_unsigned_tx().await.unwrap();
	let (_, params) = provider
		.take_requests()
		.into_iter()
		.find(|(method, _)| method == "calculatenetworkfee")
		.unwrap();
	let quote = Transaction::<MockProvider>::from_bytes(
		&STANDARD.decode(params[0].as_str().unwrap()).unwrap(),
	)
	.unwrap();
	let state = TransactionSigningContext::new(&tx, magic).unwrap();
	let json = serde_json::to_string(&state.to_context()).unwrap();
	let mut offline = TransactionSigningContext::from_context_with_contracts(
		&serde_json::from_str(&json).unwrap(),
		magic,
		&[contract],
	)
	.unwrap();
	let signature = KeyPairExt::sign(&pair, &offline.signing_data()).unwrap();
	offline.add_signature(&script, &pair.public_key_ref(), &signature).unwrap();
	let signed = offline.finish::<MockProvider>().unwrap();
	assert!(provider.take_requests().is_empty());
	assert_eq!(quote.witnesses[1], signed.witnesses[1]);
	let online = builder.sign().await.unwrap();
	assert_eq!(online.try_to_array().unwrap(), signed.try_to_array().unwrap());
}

#[test]
fn imported_contract_needs_local_approval_even_when_transaction_ids_match() {
	let hash = H160::from_low_u64_be(7);
	let key = KeyPair::generate().unwrap();
	let script = VerificationScript::from_public_key(&key.public_key_ref());
	let params = [ContractParameter::integer(2.into())];
	let contract = ContractSigner::called_by_entry(hash, &params);
	let mut tx = transaction(&[&script]);
	tx.signers.insert(0, contract.clone().into());
	let mut local = TransactionSigningContext::new(&tx, MAGIC).unwrap();
	let json = serde_json::to_vec(&local.to_context()).unwrap();
	let dto: ContractParametersContext = serde_json::from_slice(&json).unwrap();
	assert!(TransactionSigningContext::from_context(&dto, MAGIC).is_err());
	let import = TransactionSigningContext::from_context_with_contracts;
	assert!(import(&dto, MAGIC, &[ContractSigner::global(hash, &params)]).is_err());
	assert!(import(&dto, MAGIC, &[contract.clone(), contract.clone()]).is_err());
	let expected = std::slice::from_ref(&contract);
	let mut missing = dto.clone();
	missing.items.clear();
	assert!(import(&missing, MAGIC, expected).is_err());
	let mut injected = dto.clone();
	injected
		.items
		.values_mut()
		.next()
		.unwrap()
		.signatures
		.insert("key".into(), "sig".into());
	assert!(import(&injected, MAGIC, expected).is_err());
	let mut remote = import(&dto, MAGIC, expected).unwrap();
	assert!(!remote.is_complete());
	let sig = KeyPairExt::sign(&key, &remote.signing_data()).unwrap();
	remote.add_signature(&script, &key.public_key_ref(), &sig).unwrap();
	let returned = import(&remote.to_context(), MAGIC, expected).unwrap();
	assert_eq!(local.merge(&returned).unwrap(), 1);
	let signed = local.finish::<MockProvider>().unwrap();
	assert_eq!(signed.witnesses[0].invocation_script(), [0x12]);
	assert_eq!(signed.witnesses[1].verification_script(), script.script());
	assert_eq!(signed.tx_id().unwrap(), tx.tx_id().unwrap());
	tx.signers[0] = ContractSigner::called_by_entry(hash, &[]).into();
	let other = TransactionSigningContext::new(&tx, MAGIC).unwrap();
	assert_eq!(other.signing_data(), local.signing_data());
	assert!(import(&other.to_context(), MAGIC, expected).is_err());
	let before = local.to_context();
	assert!(local.merge(&other).is_err());
	assert_eq!(local.to_context(), before);
}

#[test]
fn deployed_context_checks_null_slots_and_supports_empty_argument_lists() {
	let hash = H160::from_low_u64_be(3);
	let mut tx = transaction(&[]);
	for value in [ContractParameterValue::Any, ContractParameterValue::Signature(vec![])] {
		tx.signers = vec![ContractSigner::global(hash, &[ContractParameter::new(value)]).into()];
		assert!(TransactionSigningContext::new(&tx, MAGIC).is_err());
	}
	let contract = ContractSigner::global(hash, &[]);
	tx.signers = vec![contract.clone().into()];
	let dto = TransactionSigningContext::new(&tx, MAGIC).unwrap().to_context();
	let restored =
		TransactionSigningContext::from_context_with_contracts(&dto, MAGIC, &[contract]).unwrap();
	assert!(restored.is_complete());
	let tx = restored.finish::<MockProvider>().unwrap();
	assert!(tx.witnesses[0].invocation_script().is_empty());
	assert!(tx.witnesses[0].verification_script().is_empty());
}

#[test]
fn contract_witness_limit_includes_push_prefix_and_nested_instructions() {
	let argument = ContractParameter::string("x".repeat(MAX_SCRIPT - 3));
	let invocation = contract_witness(std::slice::from_ref(&argument)).unwrap();
	assert_eq!(invocation.invocation_script().len(), MAX_SCRIPT);
	assert!(contract_witness(&[ContractParameter::array(vec![argument])]).is_err());
	let mut nested = ContractParameter::integer(1.into());
	for _ in 0..512 {
		nested = ContractParameter::array(vec![nested]);
	}
	assert!(contract_witness(&[nested]).is_err());
}

#[tokio::test]
async fn oversized_contract_witness_fails_before_estimation() {
	use crate::{
		builder::{ContractSigner, TransactionBuilder, Witness, WitnessExt},
		neo_clients::RpcClient,
	};
	let hash = H160::from_low_u64_be(3);
	let params = vec![ContractParameter::string("x".repeat(MAX_SCRIPT - 2))];
	let contract = ContractSigner::called_by_entry(hash, &params);
	let provider = MockProvider::new();
	let client = RpcClient::new(provider.clone());
	let builder = TransactionBuilder::with_client(&client)
		.extend_script(vec![0x40])
		.set_signers(vec![
			AccountSigner::none_hash160(H160::from_low_u64_be(1)).unwrap().into(),
			contract.into(),
		])
		.unwrap();
	assert!(builder.validate().is_err());
	assert!(builder.get_unsigned_tx().await.is_err());
	assert!(provider.take_requests().is_empty());
	assert!(Witness::create_contract_witness(params).is_err());
}

#[test]
fn unsigned_exchange_contains_empty_slots_and_rejects_aliases() {
	let a = KeyPair::generate().unwrap();
	let b = KeyPair::generate().unwrap();
	let mut keys = [a.public_key_ref(), b.public_key_ref()];
	let script = VerificationScript::try_from_multi_sig(&mut keys, 2).unwrap();
	let other = VerificationScript::from_public_key(&b.public_key_ref());
	let tx = transaction(&[&script, &other]);
	let mut state = TransactionSigningContext::new(&tx, MAGIC).unwrap();
	state.register_script(&script).unwrap();
	let mut state = exchange(&state);
	let account = format!("{:#x}", script.hash());
	let context = state.to_context();
	assert_eq!(
		serde_json::to_value(&context.items[&account]).unwrap(),
		serde_json::json!({
			"script":STANDARD.encode(script.script()),
			"parameters":[{"type":"Signature"},{"type":"Signature"}],
			"signatures":{}
		})
	);
	let sig = KeyPairExt::sign(&a, &state.signing_data()).unwrap();
	state.add_signature(&script, &a.public_key_ref(), &sig).unwrap();
	state.register_script(&script).unwrap();
	let mut context = state.to_context();
	let item = context.items[&account].clone();
	assert_eq!(item.signatures.len(), 1);
	context.items.insert(account[2..].to_string(), item);
	assert!(TransactionSigningContext::from_context(&context, MAGIC).is_err());
	let mut context = state.to_context();
	let signatures = &mut context.items.values_mut().next().unwrap().signatures;
	let (key, value) = signatures.iter().next().unwrap();
	signatures.insert(format!("0x{key}"), value.clone());
	assert!(TransactionSigningContext::from_context(&context, MAGIC).is_err());
}

#[test]
fn independent_multisig_copies_merge_in_any_order() {
	let participants =
		[KeyPair::generate().unwrap(), KeyPair::generate().unwrap(), KeyPair::generate().unwrap()];
	let mut keys = participants.each_ref().map(|pair| pair.public_key_ref());
	let script = VerificationScript::try_from_multi_sig(&mut keys, 2).unwrap();
	let mut tx = transaction(&[&script]);
	let initial = TransactionSigningContext::new(&tx, MAGIC).unwrap();
	let data = initial.signing_data();
	assert_eq!(data, tx.get_hash_data_for_network(MAGIC).unwrap());
	let signatures = participants
		.each_ref()
		.map(|pair| (pair.public_key_ref(), KeyPairExt::sign(pair, &data).unwrap()));
	let partials = signatures.each_ref().map(|(key, sig)| {
		let mut copy = initial.clone();
		assert!(copy.add_signature(&script, key, sig).unwrap());
		assert!(!copy.add_signature(&script, key, sig).unwrap());
		assert!(!copy.is_complete());
		assert!(copy.finish::<MockProvider>().is_err());
		exchange(&copy)
	});
	let mut left = partials[0].clone();
	assert_eq!(left.merge(&partials[1]).unwrap(), 1);
	assert_eq!(left.merge(&partials[1]).unwrap(), 0);
	assert!(exchange(&left).is_complete());
	assert_eq!(left.merge(&partials[2]).unwrap(), 1);
	let mut right = initial;
	for state in partials.iter().rev() {
		right.merge(state).unwrap();
	}
	assert_eq!(
		serde_json::to_vec(&left.to_context()).unwrap(),
		serde_json::to_vec(&right.to_context()).unwrap()
	);
	tx.add_multi_sig_witness(MAGIC, &script, &signatures).unwrap();
	let signed = exchange(&left).finish::<MockProvider>().unwrap();
	assert_eq!(signed.try_to_array().unwrap(), tx.try_to_array().unwrap());
	assert_eq!(signed.try_to_unsigned_array().unwrap(), tx.try_to_unsigned_array().unwrap());
	assert_eq!(signed.size as usize, tx.try_to_array().unwrap().len());
	assert!(TransactionSigningContext::new(&signed, MAGIC).is_err());
	let mut bad = left.to_context();
	bad.items.values_mut().next().unwrap().parameters.as_mut().unwrap().reverse();
	assert!(TransactionSigningContext::from_context(&bad, MAGIC).is_err());
}

#[test]
fn single_signature_witnesses_follow_transaction_signer_order() {
	let a = KeyPair::generate().unwrap();
	let b = KeyPair::generate().unwrap();
	let first = VerificationScript::from_public_key(&a.public_key_ref());
	let second = VerificationScript::from_public_key(&b.public_key_ref());
	let mut tx = transaction(&[&first, &second]);
	let mut state = TransactionSigningContext::new(&tx, MAGIC).unwrap();
	let data = state.signing_data();
	let sig = KeyPairExt::sign(&b, &data).unwrap();
	assert!(state.add_signature(&first, &b.public_key_ref(), &sig).is_err());
	assert!(state.add_signature(&first, &a.public_key_ref(), &sig).is_err());
	assert!(state.to_context().items.is_empty());
	state.add_signature(&second, &b.public_key_ref(), &sig).unwrap();
	assert!(!state.is_complete());
	let before = state.to_context();
	let wrong = TransactionSigningContext::new(&tx, MAGIC + 1).unwrap();
	assert!(state.merge(&wrong).is_err());
	tx.nonce += 1;
	assert!(state.merge(&TransactionSigningContext::new(&tx, MAGIC).unwrap()).is_err());
	assert_eq!(state.to_context(), before);
	let mut restored = exchange(&state);
	restored
		.add_signature(&first, &a.public_key_ref(), &KeyPairExt::sign(&a, &data).unwrap())
		.unwrap();
	let signed = exchange(&restored).finish::<MockProvider>().unwrap();
	assert_eq!(signed.witnesses[0].verification_script(), first.script());
	assert_eq!(signed.witnesses[1].verification_script(), second.script());
	assert_eq!(signed.get_hash_data_for_network(MAGIC).unwrap(), data);
}

#[test]
fn rejects_inconsistent_or_unverified_context_fields() {
	let a = KeyPair::generate().unwrap();
	let script = VerificationScript::from_public_key(&a.public_key_ref());
	let mut tx = transaction(&[&script]);
	let mut state = TransactionSigningContext::new(&tx, MAGIC).unwrap();
	let sig = KeyPairExt::sign(&a, &state.signing_data()).unwrap();
	state.add_signature(&script, &a.public_key_ref(), &sig).unwrap();
	let original = state.to_context();
	let rejected = |ctx: &ContractParametersContext| {
		assert!(TransactionSigningContext::from_context(ctx, MAGIC).is_err())
	};
	assert!(TransactionSigningContext::from_context(&original, MAGIC + 1).is_err());
	let mut changed = original.clone();
	changed.type_ = "Other".into();
	rejected(&changed);
	let mut changed = original.clone();
	changed.hash = format!("{:#x}", H256::zero());
	rejected(&changed);
	tx.net_fee += 1;
	let mut changed = TransactionSigningContext::new(&tx, MAGIC).unwrap().to_context();
	changed.items = original.items.clone();
	rejected(&changed);
	for script in [String::new(), STANDARD.encode([0u8; MAX_SCRIPT + 1]), "!!!".into()] {
		let mut changed = original.clone();
		changed.items.values_mut().next().unwrap().script = script;
		rejected(&changed);
	}
	let mut changed = original.clone();
	changed.items.values_mut().next().unwrap().parameters = None;
	rejected(&changed);
	let mut changed = original.clone();
	changed.items.values_mut().next().unwrap().signatures.clear();
	rejected(&changed);
	for len in [63, 65] {
		let mut changed = original.clone();
		*changed
			.items
			.values_mut()
			.next()
			.unwrap()
			.signatures
			.values_mut()
			.next()
			.unwrap() = STANDARD.encode(vec![1; len]);
		rejected(&changed);
	}
}
