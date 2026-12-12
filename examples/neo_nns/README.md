# Read Neo Name Service records

Run this example from the workspace root with Rust 1.100 or newer.
It reads public chain data and requires no wallet.

```sh
cargo run --locked -p neo_nns_examples --example nns_operations -- http://seed1.neo.org:10332 neow3j.neo 0x50ac1c37690cc2cfc594472833cf57505d5f46de
```

The arguments are the RPC URL, a second-level domain and the NeoNS contract
hash. The command uses MainNet. For another network, supply its endpoint
and [NeoNS deployment](https://docs.neo.org/docs/n3/Advances/neons/index.html).

The example reads public availability and price in one VM call. It stops
if the price requires committee approval because availability alone cannot
tell whether that name has an owner. For public names it reads up to eight
roots. For a registered name it also prints the owner and expiration, resolves TXT, A, AAAA and CNAME separately, and reads up to 16
stored records. An alias target can fault independently of other lookups.
The example prints that fault and continues with the remaining record types.

For a local check using saved responses, run
`cargo test --locked -p neo3 --lib name_service::tests`.
See the [NeoNS tutorial](../../docs/src/tutorials/nns.md) for working with
aliases, iterator sessions, registration and renewal.
