# Neo Rust SDK VSCode extension

VSCode extension that adds **Rust code snippets** for the `neo3` crate (the
[Neo Rust SDK](https://github.com/r3e-network/neo-rust-sdk)). It contributes
snippets only: Rust files keep their normal Rust tooling (rust-analyzer,
rustfmt, clippy).

## Installation

The extension is not published to the VSCode Marketplace. Package it from this
directory and install the archive:

```bash
npm install -g @vscode/vsce
vsce package
code --install-extension neo-rust-sdk-4.0.0.vsix
```

## Snippets

All snippets are available in Rust files (`*.rs`). Type the **prefix** and
press `Tab`. Every snippet compiles against the current crate API; the snippet
file is audited whenever the SDK surface changes.

| Prefix                | Description                                   | API used                                                                   |
|-----------------------|-----------------------------------------------|----------------------------------------------------------------------------|
| `neo-connect`         | Connect to testnet/mainnet                    | `Neo::testnet().await?`, `neo.get_block_height().await?`                  |
| `neo-connect-url`     | Connect to a custom RPC endpoint              | `Neo::connect(url).await?`                                                 |
| `neo-wallet-new`       | Create an in-memory wallet and an account     | `Wallet::new()`, `wallet.create_account()?`                               |
| `neo-wallet-load`      | Open an encrypted NEP-6 wallet file            | `Wallet::open_wallet(path, password)?`                                     |
| `neo-balance`         | Query NEO/GAS and NEP-17 balances            | `neo.get_balance(address).await?`                                          |
| `neo-send`            | Send a NEP-17 transfer                         | `neo.transfer(&wallet, to, amount, Token::GAS).await?`                     |
| `neo-deploy`          | Deploy a contract (NEF + manifest JSON)        | `neo.deploy_contract(&wallet, nef_bytes, manifest).await?`                 |
| `neo-invoke`          | Read-only and state-changing invocation       | `neo.invoke_read(..)`, `neo.invoke_write(..)`                             |
| `neo-nft`             | NEP-11 `ownerOf` and `transfer`               | `NftContract`, `NonFungibleTokenTrait`                                     |
| `neo-events-contract` | NEP-27 contract event query over a block range | `ContractEventQuery::new(hash).block_range(..).execute(&client)`          |
| `neo-events-account`  | NEP-91 account event query over a block range | `AccountEventQuery::new(account).contract(hash).execute(&client)`         |
| `neo-session`         | Session-key signer with an expiry and spend cap | `SessionKeyConfig::transfer_only(..)`, `SessionSigner::new(..)`          |
| `neo-gasless`         | Transfer whose fees are paid by a sponsor      | `GaslessConfig::new(sponsor)`, `Transfer::with_gasless_config(..)`        |
| `neo-fee`             | Priority-aware fee policy                      | `FeePolicy::dynamic(FeePriority::High)`, `neo.with_fee_policy(policy)`    |

`neo-gasless`: on Neo N3 the first signer of a transaction pays its fees. The
sponsor is placed first with no witness scope and must hold an unlocked private
key on the machine that signs.

## Contributing

Add or change snippets in `snippets/rust.json`. Use tabstops `$1`, `$2`,
`${3:default}` and `${4|a,b|}` choices. Check that the snippet body compiles
against the crate before committing it.

## License

MIT — same as the `neo3` crate.
