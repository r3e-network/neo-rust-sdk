# NeoFS Module

This module provides REST and HTTP gateway access for NeoFS, Neo's decentralized object storage system.

## Features

- Container requests through a configured REST gateway.
- Object upload, download, listing, and deletion through gateway endpoints.
- Multipart upload helpers for gateways that expose multipart endpoints.
- Access-control data types for callers that integrate a native NeoFS signer.

Native signed operations such as bearer-token minting, session-token negotiation, and owner-only ACL updates require a native NeoFS backend. The REST gateway client reports those operations as unsupported instead of generating credentials that a NeoFS node would not accept.

## Usage

```rust
use neo3::neo_fs::client::{NeoFSClient, NeoFSConfig, DEFAULT_TESTNET_REST_API};
use neo3::neo_fs::{NeoFSAuth, NeoFSService};
use std::env;

async fn example() -> Result<(), Box<dyn std::error::Error>> {
    let endpoint = env::var("NEOFS_ENDPOINT")
        .unwrap_or_else(|_| DEFAULT_TESTNET_REST_API.to_string());
    let wallet_address = env::var("NEOFS_WALLET")?;
    let config = NeoFSConfig::builder()
        .endpoint(endpoint)
        .auth(NeoFSAuth { wallet_address, private_key: None })
        .timeout_sec(10)
        .build();
    let client = NeoFSClient::try_new(config)?;
    let containers = client.list_containers().await?;
    println!("containers: {}", containers.len());
    Ok(())
}
```

`NeoFSConfig::default()` and the configuration builder use the TestNet REST
gateway. The legacy `NeoFSClient::default()` uses MainNet. Choose the gateway
explicitly for writes. The REST client appends `/v1` and the operation path
to the gateway prefix, keeping any query parameters. The two built-in gRPC
host and port constants map to their corresponding REST gateways.

`NEOFS_WALLET` must contain a valid N3 address. This identifies the owner.
Operations that require a native signature need a separate signing backend.

## Multipart uploads

The inherent methods on `NeoFSClient` take a `Part` for each upload and part
numbers for completion. Use one-based numbers and keep each payload at or
below the configured part size. The final part may be shorter.

```rust
use neo3::neo_fs::{NeoFSClient, NeoFSResult, Object, ObjectId, Part};

async fn upload(client: &NeoFSClient, object: &Object) -> NeoFSResult<ObjectId> {
    let upload = client.init_multipart_upload(&object.container_id, object, 1024 * 1024).await?;
    let result = async {
        client.upload_part(&upload, Part::new(1, vec![1; 1024 * 1024])).await?;
        client.upload_part(&upload, Part::new(2, vec![2; 256])).await?;
        client.complete_multipart_upload(&upload, vec![1, 2]).await
    }.await;
    if result.is_err() {
        let _ = client.abort_multipart_upload(&upload).await;
    }
    Ok(result?.object_id)
}
```

For the matching trait methods use fully qualified calls such as
`NeoFSService::upload_part(&client, &upload, number, data)`. The trait returns
a `Part` and accepts a `Vec<Part>` at completion.

See the [examples directory](../../examples/neo_fs/) for complete usage examples.
