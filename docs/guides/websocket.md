# WebSocket guide

Enable the `ws` feature to use `neo3::sdk::websocket`.

| Endpoint | Client | Behavior |
| --- | --- | --- |
| [NeoGo JSON-RPC subscriptions](https://github.com/nspcc-dev/neo-go/blob/master/docs/notifications.md) | `NeoGoStream` | Waits for a server ID for every feed. Reports gaps and disconnects to the caller. |
| Gateway using methods such as `subscribe_blocks` | `WebSocketClient` | Queues custom requests, tracks local handles and reconnects automatically. |

## Watch a native NeoGo feed

Set `NEO_WS_URL` to a WebSocket endpoint such as `ws://localhost:10332/ws`.
The server must accept WebSocket upgrades. An HTTP RPC URL alone does not
establish that subscriptions are available.

```toml
neo3 = { version = "6", features = ["ws"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread", "time"] }
```

```rust,no_run
use neo3::sdk::{Token, websocket::{NeoGoFeed, NeoGoStream}};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("NEO_WS_URL")?;
    let feeds = [
        NeoGoFeed::Blocks,
        NeoGoFeed::Notifications {
            contract: Some(Token::GAS.contract_hash()),
            name: Some("Transfer".into()),
        },
    ];
    let mut stream = NeoGoStream::connect(&url, feeds).await?;
    while let Ok(event) = tokio::time::timeout(Duration::from_secs(30), stream.next_event()).await {
        println!("{:?}", event?);
    }
    stream.close().await?;
    Ok(())
}
```

The timeout above ends the loop after 30 seconds without an event.
The [subscription example](../../examples/subscriptions/examples/subscribe_logs.rs)
uses a 30-second total window and stops after three blocks.

```bash
cargo run -p examples-subscriptions --example subscribe_logs -- "$NEO_WS_URL"
```

Select each feed at most once per connection. The optional notification
filter takes a contract display hash and an exact name of 1 to 32 UTF-8
bytes. `NeoGoFeed::Transactions` covers transactions in new blocks.
`NeoGoEvent::Block` contains the ordered IDs checked against the reported
Merkle root. A live notification's container may be a transaction or a
block. To see the VM outcome and payload together, subscribe to
`NeoGoFeed::Executions { state: None, container: None }`. This selects
`transaction_executed`, including block persistence hooks. Pass
`Some(VmState::Fault)` to see only faults, or a container hash to watch
one transaction or block. Both filters apply to the same execution.

`NeoGoEvent::Execution` includes the container, trigger, final state, gas
consumed, exception, stack and notifications. Check `execution.vm_state`
before using those notifications. An empty notification list is valid.

## Inspect recorded contract calls

When a node saves contract invocations, `execution.invocations` contains the
calls in node order. Read the same data from a transaction with
`RpcClient::get_application_trace` or from a block's persistence hooks with
`get_block_application_trace`. Both use `getapplicationlog`. The standard
`ApplicationLog` API skips the optional call records.

```rust,no_run
use neo3::{neo_clients::{HttpProvider, RpcClient}, prelude::*};

async fn calls(client: &RpcClient<HttpProvider>, tx: H256) -> Result<(), ProviderError> {
    let trace = client.get_application_trace(tx).await?;
    for (index, call) in trace.calls() {
        let outcome = trace.executions[index].vm_state;
        println!("{outcome:?} {:#x} {} ({})", call.hash, call.method, call.arguments_count);
    }
    Ok(())
}
```

A call can appear in a faulted execution. Check the VM outcome before
interpreting its effects. An absent or null `invocations` field becomes
`None`. An explicit empty list stays `Some(vec![])`. For each
[recorded call](https://github.com/nspcc-dev/neo-go/blob/v0.123.0/pkg/core/state/contract_invocation.go),
`arguments` can be unavailable. The original `arguments_count` and `truncated`
flag remain available. Check `client.get_node_info().await?.application`
for advertised settings. An unreported flag is unknown.

## Recover after a gap

Keep the last fully processed block index and hash. When the stream returns
`NeoGoError::MissedEvents` or the connection closes, reconnect and reconcile
the affected range against RPC. Validate the stored block hash before
continuing. If it changed, find a common ancestor first.

For every execution, including faults and executions without notifications,
call `client.get_block_executions(hash).await?`. Each `ExecutionRecord`
identifies its container and zero-based `execution_index` within that log.
The block's `OnPersist` and `PostPersist` use indexes 0 and 1 respectively.
Transaction indexes restart at 0 for each transaction. The method holds
the entire result until every log has been checked.

For large blocks, `visit_block_executions` delivers records incrementally.
It buffers up to four transaction logs. Earlier records may have reached
your callback when a later request fails. Store the checkpoint only after
the method succeeds. Both methods request the block, its persistence log
and one log per transaction.

For all notifications from halted executions in a block, request the block by
hash or height. `iter()` visits `OnPersist`, then `Application` in transaction
order, then `PostPersist`. The first and last groups use the block hash as
their container. The middle group uses transaction IDs.

```rust,no_run
use neo3::{neo_clients::{HttpProvider, RpcClient}, prelude::*};

async fn replay(client: &RpcClient<HttpProvider>, hash: H256) -> Result<(), ProviderError> {
    let events = client.get_block_notifications(hash).await?;
    for (trigger, item) in events.iter() {
        println!("{trigger:?} {:#x} {}", item.container, item.event_name);
    }
    Ok(())
}
```

Use `get_block_notifications_filtered` with `NotificationFilter` for a contract
or exact name. Both methods try [NeoGo's RPC extension](https://github.com/nspcc-dev/neo-go/blob/master/docs/rpc.md)
first. Only error `-32601` selects the application log path automatically.
The direct reply cannot prove completeness. To check transaction order
against the block and read each log, use `get_block_notifications_from_logs`.
This costs one block request, one block log request and one log request per
transaction. The client reads up to four transaction logs at once. Missing
executions fail the query. Replaying only halted notifications cannot recover
fault details. Read the corresponding application log to investigate a fault.

For transaction notifications, use `ContractEventQuery` or
`AccountEventQuery` and read `EventCursor::next_records`. Store
`EventRecord::position()` with the network identifier to distinguish repeated
notifications in different executions. Use `get_block_application_log` for
block-level notifications. Reconnecting alone does not replay past events.

## Limits and cleanup

- `NEO3_RPC_TIMEOUT_SECS` controls native connection setup and shutdown. The
  default for each phase is 30 seconds. An idle event read has no timeout.
- `NEO3_MAX_RPC_MESSAGE_SIZE` limits frames and messages. While subscriptions
  are being confirmed, the stream buffers up to 32 events within one message
  budget. A larger backlog fails setup explicitly.
- `close()` waits for unsubscribe confirmations and discards pending events.
  Dropping the stream releases the connection without waiting for replies.
- For gateway endpoints, keep the receiver returned by
  `WebSocketClient::take_event_receiver` draining. Treat
  `EventData::Disconnected` as the end of that session.

## Check compatibility with NeoGo

The optional test requires Python 3.9 or later and Go 1.26 or later. It
downloads NeoGo v0.123.0 and its pinned dependencies as needed. Three CLI
clients use a temporary in-memory test chain on loopback. The test checks
block, transaction and execution order, the filtered GAS transfers and the
first block's persistence hooks. It runs with default settings and with
`SaveInvocations` enabled. Each run compares live executions against block
replay, call arguments against the node's stored records and HALT notifications
against both history paths.

The Notary test simulates deposits, lock extensions and withdrawals through
the CLI. It checks that previews leave balances unchanged, then runs the
same script bytes with a test signer on the in-memory chain. It verifies
third-party lock rules, a payment of one GAS base unit, a changed fee,
the exact unlock height and the recipient's resulting balance.

The policy test compares snapshots before and after HF_Faun, including
a factor of 1,234 picoGAS that rounds down to zero whole datoshi. It checks
empty and populated policy lists, fixed fee units, hash order and session
cleanup in both paged and VM-expanded reads.

The governance test reads a funded NEO account by address and by hash,
checks an absent account and the Oracle request price, and verifies empty
candidate lists. On a second in-memory chain, the Go test registers two
candidates and votes with 1,234 NEO. It verifies the CLI voting key, both
vote totals, ordering across paged and expanded reads, and session cleanup
after a one-row limit.

The contract listing test checks paged and VM-expanded results against
the chain's contract index, including the hash byte order. It also verifies
that the node has no remaining sessions after a bounded read and checks
empty and populated chains with sessions disabled.

The contract argument test runs both read-only CLI commands against
`StdLib.serialize`. It compares the result with a separately assembled NeoGo
stack item to check map iteration order, hash bytes and integers above 64 bits.

A separate NFT test lists two collections on the same account, reads text
and binary token IDs, checks null properties and simulates transfers of
a whole token and a fractional share. It checks that a 5% share at two
decimals uses 5 units and leaves the stored balance unchanged. No public
node or wallet is needed.

```bash
cargo build --locked -p neo-cli
python scripts/test_neo_go_stream.py
```

To include NeoNS, choose one of these sources for the pinned contract state.

```bash
python scripts/test_neo_go_stream.py --nns-rpc http://seed1.neo.org:10332
python scripts/test_neo_go_stream.py --nns-state path/to/getcontractstate.json
```

The first command reads `getcontractstate` for the MainNet NeoNS contract
`0x50ac1c37690cc2cfc594472833cf57505d5f46de`. The second accepts a saved
JSON-RPC reply or its result object. Both check the SHA-256 of the canonical
JSON against the pinned deployment at update counter zero. A different
revision fails the check. Without either option the suite skips NeoNS.

The test deploys that bytecode and manifest to a fresh in-memory chain.
The CLI simulates changes, then the Go fixture signs and executes the
returned script bytes with local test accounts. It checks registration,
renewal, administrator changes, record updates and deletions, additional
roots and price tiers. It also checks rejected registrations, excessive
renewals and missing authorization. No transaction goes to the source node.

For a nondefault target directory, pass `--cli` with the path to the binary.
