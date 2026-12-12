# Reading Neo N3 nodes

Run these examples from the workspace root. They use public RPC endpoints
and require no account. Each example checks the TestNet network magic before
using a node. If the version query fails, takes more than five seconds or
identifies a different network, the example tries the next endpoint.

| Example | What it reads |
| --- | --- |
| [Block explorer](examples/block_explorer.rs) | The latest TestNet block and up to three transactions |
| [Node monitoring](examples/modern_node_interaction.rs) | Block and header counts, peer count, mempool size, RPC timings and new blocks over ten seconds |
| [Node connection](examples/connect_to_node.rs) | Protocol settings, block details, native contracts, validators and a separate MainNet height check |

```bash
cargo run --locked -p neo_nodes_examples --example block_explorer
cargo run --locked -p neo_nodes_examples --example modern_node_interaction
cargo run --locked -p neo_nodes_examples --example connect_to_node
```

`getblockcount` includes genesis. For example, a count of 101 means the latest
index is 100. `RpcClient::get_block_height()` returns that index and reports
an error when the count is zero.

Matching local block and header counts do not establish that a node has
caught up with the whole network. The two reads may also straddle a new block.
A short monitoring window can end without a new block.

For a custom RPC endpoint, use the [basic connection example](../basic/01_connect_to_network.rs)
with `NEO_RPC_URL`. To locate a specific transaction, see the
[transaction inclusion example](../basic/05_track_transaction.rs).
