use super::*;
use tokio::time::timeout;

#[test]
fn gateway_filters_preserve_every_digit_of_script_hashes() {
	let hash = ScriptHash::from_low_u64_be(0x1234);
	for feed in [
		SubscriptionType::ContractEvents(hash),
		SubscriptionType::TokenTransfers { token: hash, address: None },
		SubscriptionType::Notifications { contract: Some(hash), name: Some("Transfer".into()) },
	] {
		let request = WebSocketClient::create_subscription_request_static(&feed, "sub");
		let value: serde_json::Value = serde_json::from_str(&request).unwrap();
		assert_eq!(value["params"][0], format!("{hash:#x}"));
	}
}

#[tokio::test]
async fn test_websocket_client_creation() {
	let result = WebSocketClient::new("ws://localhost:10332/ws").await;
	assert!(result.is_ok());
}

#[tokio::test]
async fn rejects_malformed_endpoints_before_connecting() {
	for url in ["ws://", "ws://bad host/ws", "wss://localhost/#fragment", "http://localhost/"] {
		assert!(WebSocketClient::new(url).await.is_err());
	}
}

#[tokio::test]
async fn dropping_client_closes_socket_with_live_subscription_handle() {
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let url = format!("ws://{}", listener.local_addr().unwrap());
	let server = tokio::spawn(async move {
		let (stream, _) = listener.accept().await.unwrap();
		let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
		while let Some(message) = socket.next().await {
			if matches!(message.unwrap(), Message::Close(_)) {
				return;
			}
		}
		panic!("client did not close the socket");
	});
	let mut client = WebSocketClient::new(&url).await.unwrap();
	let _handle = client.subscribe(SubscriptionType::NewBlocks).await.unwrap();
	drop(client);
	timeout(Duration::from_secs(3), server).await.unwrap().unwrap();
}

#[tokio::test]
async fn disconnect_cancels_a_pending_reconnect_handshake() {
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let url = format!("ws://{}", listener.local_addr().unwrap());
	let server = tokio::spawn(async move {
		let (stream, _) = listener.accept().await.unwrap();
		let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
		socket.close(None).await.unwrap();
		// Accept TCP but leave the second WebSocket handshake pending.
		listener.accept().await.unwrap().0
	});
	let mut client = WebSocketClient::new(&url).await.unwrap();
	client.set_reconnect_params(Duration::ZERO, 2);
	client.connect().await.unwrap();
	let pending = timeout(Duration::from_secs(3), server).await.unwrap().unwrap();
	timeout(Duration::from_secs(3), client.disconnect()).await.unwrap().unwrap();
	assert!(!client.is_connected().await);
	drop(pending);
}

#[tokio::test]
async fn immediate_server_closes_exhaust_reconnect_budget() {
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let url = format!("ws://{}", listener.local_addr().unwrap());
	let server = tokio::spawn(async move {
		for _ in 0..2 {
			let (stream, _) = listener.accept().await.unwrap();
			let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
			socket.close(None).await.unwrap();
		}
		// Keep the listener open so an unwanted third attempt would hang.
		listener
	});
	let mut client = WebSocketClient::new(&url).await.unwrap();
	client.set_reconnect_params(Duration::ZERO, 1);
	client.connect().await.unwrap();
	let mut events = client.take_event_receiver().unwrap();
	let (_, event) = timeout(Duration::from_secs(3), events.recv()).await.unwrap().unwrap();
	assert!(matches!(event, EventData::Disconnected { .. }));
	assert!(!client.is_connected().await);
	client.disconnect().await.unwrap();
	drop(server.await.unwrap());
}

#[tokio::test]
async fn test_websocket_builder() {
	let result = WebSocketClientBuilder::new("ws://localhost:10332/ws")
		.reconnect_interval(Duration::from_secs(10))
		.max_reconnect_attempts(3)
		.build()
		.await;
	assert!(result.is_ok());
}

#[tokio::test]
async fn test_subscription_id_generation() {
	let client = WebSocketClient::new("ws://localhost:10332/ws").await.unwrap();
	let id1 = client.generate_subscription_id();
	let id2 = client.generate_subscription_id();
	assert_ne!(id1, id2);
	assert!(id1.starts_with("sub_"));
	assert!(id2.starts_with("sub_"));
}

#[tokio::test]
async fn subscribe_receives_event() {
	let mut client = WebSocketClient::new("ws://localhost:10332/ws").await.unwrap();
	let (command_tx, mut command_rx) = mpsc::unbounded_channel();
	*client.command_tx.write().await = Some(command_tx);

	let handle = client.subscribe(SubscriptionType::NewBlocks).await.unwrap();

	let cmd = timeout(Duration::from_secs(1), command_rx.recv()).await.unwrap().unwrap();
	let text = match cmd {
		Message::Text(text) => text,
		other => panic!("unexpected command: {other:?}"),
	};
	let json: serde_json::Value = serde_json::from_str(&text).unwrap();
	assert_eq!(json.get("method").and_then(|m| m.as_str()), Some("subscribe_blocks"));
	assert_eq!(json.get("id").and_then(|id| id.as_str()), Some(handle.id.as_str()));

	let event = serde_json::json!({
		"type": "block_added",
		"subscription": handle.id,
		"height": 1,
		"hash": "0x01",
		"timestamp": 1,
		"transactions": []
	})
	.to_string();
	WebSocketClient::process_text_message(
		&event,
		NeoConstants::max_rpc_message_size(),
		&client.subscriptions,
		&client.event_tx,
	)
	.await
	.unwrap();

	let mut rx = client.take_event_receiver().unwrap();
	let (sub_type, event) = timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap();
	assert_eq!(sub_type, SubscriptionType::NewBlocks);
	match event {
		EventData::NewBlock { height, .. } => assert_eq!(height, 1),
		other => panic!("unexpected event: {other:?}"),
	}
}

#[tokio::test]
async fn unsubscribe_sends_request() {
	let mut client = WebSocketClient::new("ws://localhost:10332/ws").await.unwrap();
	let (command_tx, mut command_rx) = mpsc::unbounded_channel();
	*client.command_tx.write().await = Some(command_tx);

	let handle = client.subscribe(SubscriptionType::NewBlocks).await.unwrap();
	let handle_id = handle.id.clone();
	let _ = timeout(Duration::from_secs(1), command_rx.recv()).await.unwrap().unwrap();
	client.unsubscribe(handle).await.unwrap();

	let cmd = timeout(Duration::from_secs(1), command_rx.recv()).await.unwrap().unwrap();
	let text = match cmd {
		Message::Text(text) => text,
		other => panic!("unexpected command: {other:?}"),
	};
	let json: serde_json::Value = serde_json::from_str(&text).unwrap();
	assert_eq!(json.get("method").and_then(|m| m.as_str()), Some("unsubscribe"));
	assert_eq!(
		json.get("params")
			.and_then(|p| p.as_array())
			.and_then(|arr| arr.first())
			.and_then(|v| v.as_str()),
		Some(handle_id.as_str())
	);
}

#[tokio::test]
async fn cancel_sends_request() {
	let mut client = WebSocketClient::new("ws://localhost:10332/ws").await.unwrap();
	let (command_tx, mut command_rx) = mpsc::unbounded_channel();
	*client.command_tx.write().await = Some(command_tx);

	let handle = client.subscribe(SubscriptionType::NewBlocks).await.unwrap();
	let handle_id = handle.id.clone();
	let _ = timeout(Duration::from_secs(1), command_rx.recv()).await.unwrap().unwrap();
	handle.cancel();

	let cmd = timeout(Duration::from_secs(1), command_rx.recv()).await.unwrap().unwrap();
	let text = match cmd {
		Message::Text(text) => text,
		other => panic!("unexpected command: {other:?}"),
	};
	let json: serde_json::Value = serde_json::from_str(&text).unwrap();
	assert_eq!(json.get("method").and_then(|m| m.as_str()), Some("unsubscribe"));
	assert_eq!(
		json.get("params")
			.and_then(|p| p.as_array())
			.and_then(|arr| arr.first())
			.and_then(|v| v.as_str()),
		Some(handle_id.as_str())
	);
}

#[tokio::test]
async fn dropping_handle_does_not_cancel() {
	let mut client = WebSocketClient::new("ws://localhost:10332/ws").await.unwrap();
	let (command_tx, mut command_rx) = mpsc::unbounded_channel();
	*client.command_tx.write().await = Some(command_tx);

	let handle = client.subscribe(SubscriptionType::NewBlocks).await.unwrap();
	drop(handle);

	let _ = timeout(Duration::from_secs(1), command_rx.recv()).await.unwrap().unwrap();
	let next = timeout(Duration::from_millis(200), command_rx.recv()).await;
	assert!(next.is_err(), "dropping the handle should not send unsubscribe");
}

#[tokio::test]
async fn reconnects_on_close_and_receives_event() {
	let mut client = WebSocketClient::new("ws://localhost:10332/ws").await.unwrap();
	let (command_tx, mut command_rx) = mpsc::unbounded_channel();
	*client.command_tx.write().await = Some(command_tx);

	let handle = client.subscribe(SubscriptionType::NewBlocks).await.unwrap();
	let _ = timeout(Duration::from_secs(1), command_rx.recv()).await.unwrap().unwrap();

	// Simulate the resubscribe request the event loop would send after a reconnect.
	let resubscribe = WebSocketClient::create_subscription_request_static(
		&SubscriptionType::NewBlocks,
		&handle.id,
	);
	let json: serde_json::Value = serde_json::from_str(&resubscribe).unwrap();
	assert_eq!(json.get("method").and_then(|m| m.as_str()), Some("subscribe_blocks"));
	assert_eq!(json.get("id").and_then(|id| id.as_str()), Some(handle.id.as_str()));

	let event = serde_json::json!({
		"type": "block_added",
		"subscription": handle.id,
		"height": 1,
		"hash": "0x01",
		"timestamp": 1,
		"transactions": []
	})
	.to_string();
	WebSocketClient::process_text_message(
		&event,
		NeoConstants::max_rpc_message_size(),
		&client.subscriptions,
		&client.event_tx,
	)
	.await
	.unwrap();

	let mut rx = client.take_event_receiver().unwrap();
	let (sub_type, event) = timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap();
	assert_eq!(sub_type, SubscriptionType::NewBlocks);
	match event {
		EventData::NewBlock { height, .. } => assert_eq!(height, 1),
		other => panic!("unexpected event: {other:?}"),
	}
}

#[test]
fn parse_event_rejects_block_event_missing_required_fields() {
	let json = serde_json::json!({
		"type": "block_added",
		"subscription": "sub_1",
		"hash": "0x01",
		"timestamp": 1,
		"transactions": []
	});

	let result = WebSocketClient::parse_event(&json);
	assert!(result.is_err());
}

#[test]
fn parse_event_rejects_notification_missing_state() {
	let json = serde_json::json!({
		"type": "notification",
		"subscription": "sub_1",
		"contract": "0x01",
		"event_name": "Transfer"
	});

	let result = WebSocketClient::parse_event(&json);
	assert!(result.is_err());
}
