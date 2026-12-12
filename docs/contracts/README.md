# Neo N3 Smart Contracts

## Overview

Smart contracts are self-executing agreements with the terms directly written into code. The Neo Rust SDK provides comprehensive utilities for interacting with Neo N3 smart contracts, allowing developers to deploy, invoke, and manage contracts through a type-safe Rust interface.

## Key Features

- **System Contract Interfaces**: Ready-to-use interfaces for Neo N3 native contracts
- **Token Standards Support**: APIs for NEP-17 (fungible) and NEP-11 (non-fungible) tokens
- **Contract Deployment**: Utilities for deploying smart contracts to the Neo blockchain
- **Contract Invocation**: Methods for executing contract functions and reading results
- **Event Handling**: Support for subscribing to and processing contract events
- **Name Services**: Integration with Neo Name Service for domain resolution

## System Contracts

The Neo N3 blockchain includes several native system contracts that manage core blockchain functionality:

| Contract | Description | SDK Interface |
| -------- | ----------- | ------------ |
| NeoToken | NEO governance token | `NeoToken` |
| GasToken | GAS utility token | `GasToken` |
| PolicyContract | Network policy parameters | `PolicyContract` |
| RoleManagement | Consensus roles management | `RoleManagement` |
| ContractManagement | Contract deployment and updates | `ContractManagement` |

## Token Standards

### NEP-17 (Fungible Tokens)

Use `get_balance_of_exact` to read a balance in base units. The returned
integer can represent balances larger than `i64::MAX`.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, FungibleTokenContract, FungibleTokenTrait, TokenTrait},
    prelude::H160,
};

async fn inspect_token(
    client: &RpcClient<HttpProvider>,
    contract: H160,
    owner: H160,
) -> Result<(), ContractError> {
    let mut token = FungibleTokenContract::new(&contract, Some(client));
    let symbol = token.get_symbol().await?;
    let decimals = token.get_decimals().await?;
    let balance = token.get_balance_of_exact(&owner).await?;
    println!("{symbol} balance {balance} base units, {decimals} decimals");
    Ok(())
}
```

See [Token standards](./token-standards.md) for native tokens and transfers.

### NEP-11 (Non-Fungible Tokens)

Use `NftContract` to read the collection symbol and the owner of a
non-divisible token. `owner_of` takes the raw token ID bytes.

```rust,no_run
use neo3::{neo_clients::{HttpProvider, RpcClient}, neo_contract::TokenTrait, prelude::*};

async fn inspect_nft(
    client: &RpcClient<HttpProvider>,
    contract: H160,
    token_id: Vec<u8>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut nft = NftContract::new(&contract, Some(client));
    let symbol = nft.get_symbol().await?;
    let owner = nft.owner_of(token_id).await?;
    println!("{symbol} owner {owner:#x}");
    Ok(())
}
```

For typed VM values use `nft.properties(token_id).await?`. For the node's
JSON representation with nullable fields, call
`client.get_nep11_properties_bytes(contract, &token_id).await?`.
The `transfer` method builds a transaction for signing and submission.

## Contract Management

Read deployed contracts by hash. To prepare a deployment, pass a parsed
NEF file and the manifest's JSON bytes. The returned transaction builder
still needs a signer and submission. To update a deployed contract, check
the update method and authorization rules in its own manifest and code.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, ContractManagement},
    neo_types::{NefFile, ScriptHash},
};

async fn inspect_and_prepare(
    client: &RpcClient<HttpProvider>,
    existing: ScriptHash,
    nef: &NefFile,
    manifest: &[u8],
) -> Result<(), ContractError> {
    let management = ContractManagement::new(Some(client));
    let state = management.get_contract(existing).await?;
    println!("{state:?}");
    let _deployment = management.deploy(nef, manifest, None).await?;
    Ok(())
}
```

## Neo Name Service

Use the resolver hash for your network. `resolve_address` checks the N3
address in the resolved TXT record. See the [name service tutorial](../src/tutorials/nns.md)
for record types and registration.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::NeoNameService,
    neo_types::ScriptHash,
};

async fn resolve_name(
    url: &str,
    resolver: ScriptHash,
    domain: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let client = RpcClient::new(HttpProvider::new(url)?).with_nns_resolver(resolver);
    let nns = NeoNameService::new(Some(&client))?;
    let address = nns.resolve_address(domain).await?;
    println!("{address:?}");
    Ok(())
}
```

## Raw Contract Invocation

Build the call script and run it with diagnostics. Check the VM outcome
before reading the stack. These examples leave the chain unchanged.

```rust,no_run
use neo3::{
    builder::{ScriptBuilder, ScriptBuilderExt},
    neo_clients::{HttpProvider, RpcClient},
    neo_types::{ContractParameter, ContractParameterExt, ScriptHash},
};

async fn simulate_balance(
    client: &RpcClient<HttpProvider>,
    contract: ScriptHash,
    owner: ScriptHash,
) -> Result<(), Box<dyn std::error::Error>> {
    let args = [ContractParameter::h160(&owner)];
    let script = ScriptBuilder::new()
        .contract_call(&contract, "balanceOf", &args, None)?
        .to_bytes();
    let result = client.invoke_script_diagnostics_bytes(&script, &[]).await?;
    if result.has_state_fault() {
        return Err(result.exception.as_deref().unwrap_or("VM fault").to_owned().into());
    }
    println!("{:?}", result.stack);
    Ok(())
}
```

## Test Invocation

For a single call you can pass the method and arguments to the node
directly. This example includes the public sender with `CalledByEntry`
scope so that a contract can check the witness during simulation.

```rust,no_run
use neo3::{
    builder::{AccountSigner, Signer},
    neo_clients::{APITrait, HttpProvider, RpcClient},
    neo_types::{ContractParameter, ScriptHash},
};

async fn simulate_call(
    client: &RpcClient<HttpProvider>,
    contract: ScriptHash,
    sender: ScriptHash,
    method: String,
    args: Vec<ContractParameter>,
) -> Result<(), Box<dyn std::error::Error>> {
    let signer = Signer::from(AccountSigner::called_by_entry_hash160(sender)?);
    let result = client.invoke_function(&contract, method, args, Some(vec![signer])).await?;
    if result.has_state_fault() {
        return Err(result.exception.as_deref().unwrap_or("VM fault").to_owned().into());
    }
    println!("{:?}", result.stack);
    Ok(())
}
```

A successful VM halt can still return a negative result. For a standard
transfer, require a single Boolean true before proceeding.

## Contract Events

For a bounded historical query, filter by contract, block range and event
name. `successful_only` excludes faulted executions. Use a cursor for
multiple pages and [WebSocket feeds](../guides/websocket.md) for live events.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, ContractEventQuery},
    neo_types::ScriptHash,
};

async fn recent_transfers(
    client: &RpcClient<HttpProvider>,
    contract: ScriptHash,
    height: u32,
) -> Result<(), ContractError> {
    let records = ContractEventQuery::new(contract)
        .event_name("Transfer")
        .successful_only()
        .block_range(height, height)
        .limit(25)
        .execute_records(client)
        .await?;
    for record in records {
        println!("{:?}", record.position());
    }
    Ok(())
}
```

## Related Documentation

- [Token Standards](token-standards.md): Detailed guide to NEP-17 and NEP-11 token standards
- [Contract Deployment](contract-deployment.md): Step-by-step guide to deploying smart contracts
- [Contract Invocation](contract-invocation.md): Guide to invoking contract methods
- [System Contracts](system-contracts.md): Documentation for Neo N3 system contracts