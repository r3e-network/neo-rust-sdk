# Neo Name Service

Use `NeoNameService` to query a deployed NeoNS contract and prepare changes to
its records. Start with a trusted RPC endpoint and the resolver hash for that
network. Check the deployment against the [NeoNS documentation](https://docs.neo.org/docs/n3/Advances/neons/index.html).
The SDK does not discover a resolver by querying the network.

## Connect and read a registration

`RpcClient::with_nns_resolver` sets the resolver for a client and its clones.
It also applies to token transfers addressed to a domain. If omitted,
`NeoNameService::new` uses the SDK configuration, which defaults to MainNet.
`NeoNameService::with_script_hash` overrides the hash for a single contract wrapper.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, NeoNameService},
    neo_types::{NNSName, RecordType, ScriptHash},
};

async fn inspect(url: &str, resolver: ScriptHash, domain: &str)
    -> Result<(), Box<dyn std::error::Error>>
{
    NNSName::validate(domain, false)?;
    let client = RpcClient::new(HttpProvider::new(url)?).with_nns_resolver(resolver);
    let nns = NeoNameService::new(Some(&client))?;
    let quote = nns.get_registration_quote(domain).await?;
    if quote.requires_committee() {
        println!("{domain} requires committee approval. Ownership is unknown.");
        return Ok(());
    }
    println!("Annual price in GAS base units is {}", quote.price);
    if quote.available {
        println!("{domain} is available");
        return Ok(());
    }
    let registration = nns.get_registration(domain).await?;
    println!("Owner {:#x}, expiration {}", registration.owner, registration.state.expiration);

    let direct = nns.get_record(domain, RecordType::TXT).await?;
    let resolved = nns.resolve(domain, RecordType::TXT).await?;
    println!("Stored {direct:?}, resolved {resolved:?}");

    let records = match nns.get_all_records_up_to(domain, 32, 8).await {
        Err(ContractError::IteratorTruncated) => nns.get_all_records_unwrapped(domain, 32).await?,
        result => result?,
    };
    for record in records {
        println!("{} {} {:?}", record.name, record.record_type, record.data);
    }
    Ok(())
}
```

`get_registration_quote` reads the price and public availability together.
In [NeoNS](https://github.com/neo-project/non-native-contracts/blob/master/src/NameService/NameService.cs),
a negative price requires committee approval. Such names always return
`false` from `is_available`, even when unowned. To inspect an active name,
`get_registration` reads its owner and properties in a single VM execution.
A missing or expired name can fault. Never use a failed request as proof of
availability. Each call observes the chain at its own execution time.

`NameState::expiration` preserves the integer returned by the contract.
The current [NeoNS contract](https://github.com/neo-project/non-native-contracts/blob/master/src/NameService/NameService.cs)
uses Unix milliseconds. Older saved responses may contain seconds. Check the
contract version before converting an older timestamp.

## Choose a lookup

| Need | Method |
| --- | --- |
| Price for the five-byte label in `alice.neo` | `get_price(5)`, in GAS base units |
| Public availability and annual price | `get_registration_quote(domain)` |
| Owner, administrator and expiration | `get_registration(domain)` |
| Supported roots | `get_roots_up_to(limit, batch_size)` |
| Stored A, AAAA, CNAME or TXT value | `get_record(name, kind)` |
| Value after following aliases | `resolve(name, kind)` |
| Checked N3 address from a TXT record | `resolve_address(name)` |
| Records under a second-level domain, including subdomains | `get_all_records_up_to(domain, limit, batch_size)` |

Both `get_record` and `resolve` return `Ok(None)` when the VM returns null.
A missing or expired alias target can instead cause an invocation fault.
Treat that as an error for the requested record. Other record types may still resolve.
`resolve_address` rejects malformed addresses and reports an absent TXT record
as `ContractError::UnresolvableDomainName`.

The `_up_to` methods close any session and validate root labels and the
domain of each record. For a bare iterator with no session or rows, they
check the result with a bounded VM script. A failed traversal is never
replayed. A truncated inline prefix can be queried again explicitly as in
the example above. That second call can observe a different block.

For manual traversal use `get_roots` or `get_all_records`.
A node can return an iterator session or inline rows. `collect_up_to` and
`collect_all` attempt cleanup on success and error. The `_unwrapped` methods
run a bounded read in the VM, which is useful when a node has no iterator
sessions. A bounded read can return a prefix.

## Prepare a registration or update

Use lowercase ASCII labels. A second-level domain such as `alice.neo` can be
registered or renewed. Record methods also accept subdomains such as
`www.alice.neo`. Renewal takes one to ten years and the contract enforces its
total remaining lifetime limit.

```rust,no_run
use neo3::{
    neo_clients::HttpProvider,
    neo_contract::{ContractError, NeoNameService},
    neo_types::{RecordType, ScriptHash, ScriptHashExtension},
};

async fn prepare(nns: &NeoNameService<'_, HttpProvider>, owner: ScriptHash)
    -> Result<(), ContractError>
{
    let domain = "alice.neo";
    let quote = nns.get_registration_quote(domain).await?;
    if quote.available {
        let registration = nns.build_registration(domain, owner).await?;
        assert!(registration.script().is_some());
    } else if !quote.requires_committee() && nns.get_registration(domain).await?.owner == owner {
        // Prepare these operations only for a name you control.
        let record = nns.set_record(domain, RecordType::TXT, &owner.to_address()).await?;
        let renewal = nns.renew(domain, 1).await?;
        assert!(record.script().is_some() && renewal.script().is_some());
    }
    Ok(())
}
```

Each write method returns a transaction builder. Add the required authorized
signer, review the script and fees, then sign and submit separately.
`register` checks public availability first. `build_registration` validates
the name locally and works offline. A registration needs the owner's
witness and, for restricted names, committee approval. Check the boolean
registration result during simulation. A successful VM halt alone can
still mean the contract declined the registration.

`delete_record` removes a single record. `set_admin` requires both the owner
and the new administrator. `clear_admin` uses VM null and requires the owner.
A zero hash is a distinct value.
For ownership transfers use `NonFungibleTokenTrait::transfer` with the domain's
UTF-8 bytes as the token ID.

## Simulate changes before signing

`build_change` and `preview_change` share the same input validation.
The builder works offline. The preview calls `invokescript` once, using
the signer scopes you supply. It closes any returned session and checks
the value expected for the operation. A rejected registration returns
`ContractError::DomainNameNotAvailable` even if the VM halted successfully.

```rust,no_run
use neo3::{
    neo_builder::AccountSigner,
    neo_clients::HttpProvider,
    neo_contract::{NameServiceChange, NeoNameService},
    neo_types::ScriptHash,
};

async fn preview_renewal(
    nns: &NeoNameService<'_, HttpProvider>, payer: ScriptHash
) -> Result<(), Box<dyn std::error::Error>> {
    let change = NameServiceChange::Renew { name: "alice.neo", years: 2 };
    let signers = [AccountSigner::called_by_entry_hash160(payer)?.into()];
    let preview = nns.preview_change(change, &signers).await?;
    println!("Execution cost in base units {}", preview.gas_consumed);
    println!("Proposed expiration {:?}", preview.expiration);

    let unsigned = nns.build_change(change).await?;
    assert_eq!(unsigned.script().as_ref(), Some(&preview.script));
    Ok(())
}
```

The preview reports the script, execution cost in GAS base units and the
new expiration for a renewal. It excludes the network fee. It does not
verify signatures, reserve a name or guarantee the result at inclusion.
Recheck the intended resolver, signers, price and script before signing.

For a committee proposal, `NameServiceChange::SetPrice` replaces the whole
schedule. The first amount is the default. Later indices are label lengths
in bytes. For example, `&[200_000_000, -1, 0]` sets a default of 2 GAS,
requires committee approval for one-byte names and sets the price for
two-byte names to zero. The default cannot be restricted.

## Use a name as a recipient

NEP-17 and NEP-11 helpers resolve the name while building a transfer.
The transaction contains the resulting script hash. To inspect the recipient
first, call `resolve_address` once, verify that hash, then use it directly
when building the transfer. Resolving a second time may yield a different address.
