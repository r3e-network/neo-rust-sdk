use super::*;
use neo3_primitives::UInt160;

#[test]
fn saved_invocations_use_rpc_state_names_and_accept_legacy_case() {
	for name in ["HALT", "FAULT", "BREAK", "NONE"] {
		let legacy = serde_json::json!({"state": name.to_ascii_lowercase()});
		let result: InvocationResult = serde_json::from_value(legacy).unwrap();
		let wire = serde_json::to_value(&result).unwrap();
		assert_eq!(wire["state"], name);
		assert_eq!(serde_json::from_value::<InvocationResult>(wire).unwrap().state, result.state);
	}
}

#[test]
fn deserialize_missing_state_defaults_to_none() {
	let result: InvocationResult =
		serde_json::from_str(r#"{"script":"00","gasconsumed":"1","stack":[]}"#).unwrap();
	assert_eq!(result.state, neo3_vm::VmState::None);
}

#[test]
fn deserialize_empty_state_is_none() {
	let result: InvocationResult =
		serde_json::from_str(r#"{"script":"00","state":"","gasconsumed":"1","stack":[]}"#).unwrap();
	assert_eq!(result.state, neo3_vm::VmState::None);
}

#[test]
fn non_halt_states_are_treated_as_faults() {
	let mut result = InvocationResult::new(
		String::new(),
		neo3_vm::VmState::Halt,
		"0".to_string(),
		None,
		vec![],
		None,
		vec![],
		None,
		None,
	);
	for state in [neo3_vm::VmState::None, neo3_vm::VmState::Break, neo3_vm::VmState::Fault] {
		result.state = state;
		assert!(result.has_state_fault());
	}

	result.state = neo3_vm::VmState::Halt;
	assert!(!result.has_state_fault());
}

#[test]
fn saved_reports_preserve_missing_amounts_and_exact_events() {
	use serde_json::json;
	let raw = json!({"state":"HALT","notifications":[
		{"contract":primitive_types::H160::zero(),"eventname":"Valid","state":{"type":"Integer","value":9007199254740993u64}},
		{"contract":primitive_types::H160::zero(),"eventname":"Invalid","state":{"type":"Integer","value":0.75}}
	]});
	let result: InvocationResult = serde_json::from_value(raw).unwrap();
	assert_eq!(result.gas_consumed_units().unwrap(), None);
	let saved: InvocationResult =
		serde_json::from_value(serde_json::to_value(&result).unwrap()).unwrap();
	assert_eq!(saved, result);
	assert_eq!(saved.clone().with_gas_consumed("0").gas_consumed_units().unwrap(), Some(0));
	assert!(saved.with_gas_consumed("1.000000001").gas_consumed_units().is_err());
	assert_eq!(result.notifications.len(), 1);
	assert_eq!(result.notifications[0].state, StackItem::Integer(9007199254740993));
	for gas in [json!(1.5), json!(false), json!(-1), json!(u64::MAX)] {
		assert!(serde_json::from_value::<InvocationResult>(json!({"gasconsumed":gas})).is_err());
	}
}

#[test]
fn exact_rpc_integers_at_deeply_nested_positions() {
	let raw = format!(
		r#"{{"stack":[{}{{"type":"Integer","value":"42"}}{}]}}"#,
		r#"{"type":"Array","value":["#.repeat(60),
		"]}".repeat(60)
	);
	let result =
		InvocationResult::from_rpc_value("invokefunction", serde_json::from_str(&raw).unwrap())
			.unwrap();
	let mut item = &result.stack[0];
	for _ in 0..60 {
		let StackItem::Array(children) = item else { panic!("Missing child") };
		item = &children[0];
	}
	assert_eq!(item, &StackItem::Integer(42));
}

#[test]
fn exact_rpc_integers_reject_lossy_conversion_at_every_position() {
	use serde_json::json;
	let boundary = num_bigint::BigInt::from(1) << 255usize;
	for value in [
		json!(1.75),
		json!(1.0),
		json!(-1.2),
		json!(1e20),
		json!("1_0"),
		json!("+1"),
		json!(boundary.to_string()),
		json!((-&boundary - 1u8).to_string()),
		json!("1".repeat(1024)),
	] {
		let integer = json!({"type":"Integer","value":value});
		let nested = json!({"type":"Struct","value":[{"type":"Map","value":[
			{"key":{"type":"Integer","value":"1"},"value":integer}]}]});
		for raw in [
			json!({"state":"HALT","stack":[integer]}),
			json!({"state":"HALT","stack":[nested]}),
			json!({"state":"HALT","stack":[{"type":"InteropInterface","iterator":[nested]}]}),
			json!({"state":"HALT","notifications":[{"contract":primitive_types::H160::zero(),
				"eventname":"Transfer","state":nested}]}),
		] {
			let result = InvocationResult::from_rpc_value("invokefunction", raw);
			assert!(result.is_err(), "{value} became {result:?}");
		}
		assert!(decode_iterator_values(json!([nested])).is_err());
	}
}

#[test]
fn exact_rpc_integers_round_trip_both_signed_bounds_and_unsigned_numbers() {
	use serde_json::json;
	let bound = num_bigint::BigInt::from(1) << 255usize;
	for n in [
		json!((-&bound).to_string()),
		json!((&bound - 1u8).to_string()),
		json!(u64::MAX),
		json!(i64::MIN),
		json!(-1),
		json!(0),
	] {
		let text = n.as_str().map(str::to_owned).unwrap_or_else(|| n.to_string());
		let item = json!({"type":"Integer","value":n});
		let wire = json!({"state":"HALT","stack":[item],"gasconsumed":"0",
			"notifications":[{"contract":primitive_types::H160::zero(),"eventname":"Value","state":item}]});
		let result = InvocationResult::from_rpc_value("invokefunction", wire).unwrap();
		assert_eq!(result.stack[0].to_bigint().unwrap().to_string(), text);
		let saved = serde_json::to_value(&result).unwrap();
		assert_eq!(saved["stack"][0]["value"], text);
		assert_eq!(saved["notifications"][0]["state"]["value"], text);
		let parsed = serde_json::from_value::<InvocationResult>(saved).unwrap();
		assert_eq!(result.stack, parsed.stack);
		assert_eq!(result.notifications, parsed.notifications);
	}
}

#[test]
fn exact_rpc_maps_only_accept_distinct_primitive_keys() {
	use serde_json::json;
	let make = |key: Value| json!({"key":key,"value":{"type":"Any"}});
	let decode = |pairs: Value| decode_iterator_values(json!([{"type":"Map","value":pairs}]));
	for key in [
		json!({"type":"Any"}),
		json!({"type":"Pointer","value":1}),
		json!({"type":"Array","value":[]}),
		json!({"type":"Buffer","value":"AA=="}),
		json!({"type":"ByteString","value":"AAAA".repeat(22)}),
	] {
		assert!(decode(json!([make(key)])).is_err());
	}
	let one = make(json!({"type":"Integer","value":"1"}));
	let same = make(json!({"type":"Integer","value":1}));
	assert!(decode(json!([one, same])).is_err());
	let other = make(json!({"type":"Boolean","value":true}));
	let items = decode(json!([other, one])).unwrap();
	assert_eq!(serde_json::to_value(items).unwrap()[0]["value"], json!([other, one]));
}

#[test]
fn rpc_rejects_unknown_types_in_notification_state() {
	let value = serde_json::json!({"state":"HALT","gasconsumed":"0","notifications":[{
		"contract":primitive_types::H160::zero(),"eventname":"Transfer",
		"state":{"type":"Array","value":[{"type":"FutureType","value":"x"}]}
	}]});
	assert!(InvocationResult::from_rpc_value("invokefunction", value).is_err());
}

#[test]
fn rpc_rejects_unknown_types_in_nested_stack_items_and_iterator_values() {
	use serde_json::json;
	let unknown = json!({"type":"FutureType","value":"text"});
	for item in [
		unknown.clone(),
		json!({"type":"Array","value":[{"type":"Struct","value":[unknown]}]}),
		json!({"type":"Map","value":[{"key":unknown,"value":{"type":"Any"}}]}),
		json!({"type":"Map","value":[{"key":{"type":"Integer","value":"2"},"value":unknown}]}),
	] {
		let raw = json!({"state":"HALT","stack":[item]});
		assert!(serde_json::from_value::<InvocationResult>(raw.clone()).is_ok());
		assert!(InvocationResult::from_rpc_value("invokefunction", raw).is_err());
		let expanded = json!({"stack":[{"type":"InteropInterface","iterator":[item]}]});
		assert!(serde_json::from_value::<InvocationResult>(expanded).is_err());
	}
}

#[test]
fn rpc_rejects_misleading_null_and_iterator_metadata() {
	use serde_json::json;
	for item in [
		json!({"type":"Any","value":"not null"}),
		json!({"type":"InteropInterface","id":false,"iterator":[]}),
	] {
		let raw = json!({"state":"HALT","stack":[item]});
		assert!(InvocationResult::from_rpc_value("invokefunction", raw).is_err());
	}
	let valid = json!({"state":"HALT","stack":[{"type":"Any","value":null}]});
	let parsed = InvocationResult::from_rpc_value("invokefunction", valid).unwrap();
	assert_eq!(parsed.stack, [StackItem::Null]);
}

#[test]
fn expanded_iterators_roundtrip_with_their_stack_positions() {
	let stack = serde_json::json!([
		{"type":"Integer","value":"3"},
		{"type":"InteropInterface","iterator":[]},
		{"type":"InteropInterface","iterator":[{"type":"Integer","value":"7"}],"truncated":true},
		{"type":"InteropInterface","interface":"IIterator","id":"it","iterator":[{"type":"Boolean","value":false}]}
	]);
	let wire = serde_json::json!({"state":"HALT","session":"s","stack":stack});
	let result: InvocationResult = serde_json::from_value(wire).unwrap();
	assert_eq!(result.iterator_id(3), Some("it"));
	assert_eq!(serde_json::to_value(&result).unwrap()["stack"], stack);
	let replaced = result.with_stack(vec![StackItem::Interop(0); 4]);
	assert_eq!(
		serde_json::to_value(replaced).unwrap()["stack"][1],
		serde_json::json!({"type":"InteropInterface"})
	);
}

#[test]
fn session_iterator_ids_survive_the_roundtrip() {
	let wire = serde_json::json!({
		"script": "00",
		"state": "HALT",
		"gasconsumed": "1",
		"session": "session-1",
		"stack": [
			{"type": "InteropInterface", "id": "iter-1", "interface": "IIterator"},
			{"type": "Integer", "value": "5"}
		]
	});
	let result: InvocationResult = serde_json::from_value(wire.clone()).unwrap();
	assert_eq!(result.iterator_id(0), Some("iter-1"));
	assert_eq!(result.iterator_id(1), None);
	assert_eq!(result.iterator_id(2), None);
	assert_eq!(result.stack, vec![StackItem::Interop(0), StackItem::Integer(5)]);
	// The VM state is the node's type, read from either letter case.
	assert_eq!(result.state, neo3_vm::VmState::Halt);
	assert_eq!(result.vm_state(), NeoVMStateType::Halt);

	// The ids are not part of the stack values themselves.
	assert_eq!(
		serde_json::to_value(&result.stack).unwrap(),
		serde_json::json!([{"type": "InteropInterface"}, {"type": "Integer", "value": "5"}])
	);
	// Serializing the whole result restores the session envelopes.
	let rendered = serde_json::to_value(&result).unwrap();
	assert_eq!(rendered["stack"], wire["stack"]);
	assert_eq!(rendered["session"], "session-1");
}

#[test]
fn replacing_the_stack_does_not_reuse_old_iterator_ids() {
	let mut result: InvocationResult = serde_json::from_value(serde_json::json!({
		"stack": [{"type": "InteropInterface", "id": "previous"}]
	}))
	.unwrap();
	result.stack[0] = StackItem::Integer(1);
	assert_eq!(result.iterator_id(0), None);
	let result = result.with_stack(vec![StackItem::Interop(0)]);
	assert_eq!(result.iterator_id(0), None);
	let wire = serde_json::to_value(result).unwrap();
	assert!(wire["stack"][0].get("id").is_none());
}

#[test]
fn invalid_result_or_stack_shape_is_not_an_empty_success() {
	for malformed in ["null", "[]", "42", r#"{"state":"HALT","stack":{}}"#, r#"{"stack":"bad"}"#] {
		assert!(serde_json::from_str::<InvocationResult>(malformed).is_err(), "{malformed}");
	}
	for empty in [r#"{}"#, r#"{"stack":null}"#, r#"{"stack":[]}"#] {
		assert!(serde_json::from_str::<InvocationResult>(empty).unwrap().stack.is_empty());
	}
}

#[test]
fn numeric_iterator_ids_are_read_as_text() {
	let result: InvocationResult = serde_json::from_value(serde_json::json!({
		"stack": [{"type": "InteropInterface", "id": 7}]
	}))
	.unwrap();
	assert_eq!(result.iterator_id(0), Some("7"));
}

#[test]
fn non_iterator_stack_items_never_record_an_id() {
	let result: InvocationResult = serde_json::from_value(serde_json::json!({
		"stack": [{"type": "ByteString", "value": "AQ==", "id": "not-an-iterator"}]
	}))
	.unwrap();
	assert_eq!(result.iterator_ids, vec![None]);
}

#[test]
fn neo_go_diagnostics_preserve_nested_calls_and_deletions() {
	let hash = "0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5";
	let wire = serde_json::json!({
		"state":"HALT","gasconsumed":"42","script":"EQ==",
		"diagnostics":{
			"invokedcontracts":[{"hash":hash,"call":[{"hash":hash}]}],
			"storagechanges":[
				{"state":"Deleted","key":"AQ=="},
				{"state":"Deleted","key":"Ag==","value":null},
				{"state":"Added","key":"Aw==","value":""},
				{"state":"Changed","key":"BA==","value":"BQ=="}
			]
		}
	});
	let live = InvocationResult::from_rpc_value("invokescript", wire.clone()).unwrap();
	let saved: InvocationResult = serde_json::from_value(wire.clone()).unwrap();
	assert_eq!(live, saved);
	let diag = live.diagnostics.as_ref().unwrap();
	let root = diag.invoked_contracts.as_ref().unwrap();
	assert_eq!(root.call[0].hash, UInt160::parse(hash).unwrap());
	assert_eq!(diag.storage_changes.len(), 4);
	assert_eq!(diag.storage_changes[0].state, "Deleted");
	assert_eq!(diag.storage_changes[0].value, "");
	assert_eq!(diag.storage_changes[3].value, "BQ==");
	let mut empty = wire;
	empty["diagnostics"]["invokedcontracts"] = serde_json::json!([]);
	let result = InvocationResult::from_rpc_value("invokescript", empty).unwrap();
	assert!(result.diagnostics.as_ref().unwrap().invoked_contracts.is_none());
}

#[test]
fn notifications_and_diagnostics_are_the_node_models() {
	let contract = "0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5";
	let wire = serde_json::json!({
		"script": "00",
		"state": "HALT",
		"gasconsumed": "0.0984060",
		"notifications": [
			{
				"contract": contract,
				"eventname": "Transfer",
				"state": {"type": "Integer", "value": "1"}
			}
		],
		"diagnostics": {
			"invokedcontracts": {
				"hash": contract,
				"call": []
			},
			"storagechanges": [
				{"state": "Changed", "key": "AQ==", "value": "Ag=="}
			]
		}
	});
	let result: InvocationResult = serde_json::from_value(wire.clone()).unwrap();

	// The decimal gas report is kept as text.
	assert_eq!(result.gas_consumed, "0.0984060");
	assert_eq!(result.notifications.len(), 1);
	assert_eq!(result.notifications[0].contract, UInt160::parse(contract).unwrap());
	assert_eq!(result.notifications[0].event_name, "Transfer");
	let diagnostics = result.diagnostics.as_ref().unwrap();
	assert_eq!(diagnostics.storage_changes[0].state, "Changed");
	assert_eq!(diagnostics.invoked_contracts.as_ref().unwrap().call.len(), 0);

	// The node models render their own wire form (an empty `call` list is omitted).
	let rendered = serde_json::to_value(&result).unwrap();
	assert_eq!(rendered["notifications"], wire["notifications"]);
	assert_eq!(rendered["diagnostics"]["invokedcontracts"]["hash"], contract);
	assert_eq!(rendered["diagnostics"]["storagechanges"], wire["diagnostics"]["storagechanges"]);
	assert_eq!(rendered["gasconsumed"], "0.0984060");
}

#[test]
fn a_malformed_notification_is_skipped_like_the_node_does() {
	let result: InvocationResult = serde_json::from_value(serde_json::json!({
		"notifications": [{"eventname": "Transfer"}]
	}))
	.unwrap();
	assert!(result.notifications.is_empty());
}
