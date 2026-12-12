# NeoRust Examples

These examples use the Neo N3 Rust SDK. Start with the [basic examples](basic/README.md) to create a wallet offline, query balances or preview a transfer without broadcasting it.

## 🎯 **Quick Start**

Choose an example category based on what you want to accomplish:

- **New to Neo N3?** → Start with `neo_nodes` for basic connectivity
- **Building a wallet?** → Check `neo_wallets` for account management  
- **Working with tokens?** → Explore `neo_nep17_tokens` for token operations
- **Smart contracts?** → See `neo_smart_contracts` for contract interaction
- **Deploying contracts?** → Look at `neo_contracts` for deployment guide

## 📚 **Example Categories**

### Core Neo N3 examples

| Category | Description | Key Features |
|----------|-------------|--------------|
| **[neo_nodes](neo_nodes/README.md)** | Node connectivity and blockchain queries | Network health, block exploration, multi-endpoint testing |
| **[neo_wallets](neo_wallets/)** | Wallet and account management | Account creation, encryption, backup/recovery, multi-sig |
| **[neo_transactions](neo_transactions/)** | Transaction preparation | GAS and NEO transfer scripts, multi-call scripts and transaction expiry |
| **[neo_smart_contracts](neo_smart_contracts/)** | Smart contract interaction | Read-only calls, state changes, best practices |
| **[neo_contracts](neo_contracts/)** | TestNet deployment simulation | NEF files, manifests and predicted contract hashes |
| **[neo_nep17_tokens](neo_nep17_tokens/)** | NEP-17 token operations | Token info, balance queries, transfer scripts |

### **Advanced Examples** 

| Category | Description | Status |
|----------|-------------|---------|
| **[neo_famous_contracts](neo_famous_contracts/)** | Well-known Neo contracts | ✅ Production Ready |
| **[neo_nns](neo_nns/)** | NeoNS registration, resolution and record iteration | Read-only |
| **[neo_x](neo_x/)** | EVM compatibility layer | 🔄 Needs updating |

### **General Examples** (📝 Legacy)

| Category | Description | Status |
|----------|-------------|---------|
| **[wallets](wallets/)** | General wallet examples | 📝 Legacy |
| **[transactions](transactions/)** | General transaction examples | 📝 Legacy |
| **[providers](providers/)** | Provider examples | 📝 Legacy |
| **[contracts](contracts/)** | Contract examples | 📝 Legacy |

## Running examples

Use Rust 1.100 or later, as declared in the [workspace manifest](../Cargo.toml).
Run the commands from the workspace root. The `-p` flag selects the package that
contains each example.

```bash
# Check the examples across all workspace packages.
cargo check --locked --workspace --examples

# Verify TestNet, compare block and header counts and watch new blocks.
cargo run --locked -p neo_nodes_examples --example modern_node_interaction

# Locate an existing TestNet transaction without signing or sending anything.
cargo run --locked -p basic-examples --example 05_track_transaction -- "$TX_HASH"

# Read an existing MainNet transaction, including faults and any recorded calls.
NEO_RPC_URL=https://mainnet1.neo.coz.io:443 cargo run --locked -p examples-transactions --example trace_transaction -- 0xf4be5514ac7eaac55a2dcd9e4b588632cab0e7db7b4a7852b14be80c1b15cc82

# Create a fresh account locally without connecting to a node.
cargo run --locked -p basic-examples --example 02_create_wallet

# Query recent TestNet transfer events for the sample account.
cargo run --locked -p basic-examples --example nep91_basic

# Build transfer scripts and inspect the validity window without broadcasting.
cargo run --locked -p neo_transactions_examples --example create_and_send_transaction
```

### Simulate a deployment

The [deployment example](neo_contracts/examples/deploy_neo_contract.rs) loads
the bundled TestContract NEF and manifest. Set `NEO_DEPLOYER_ADDRESS` to a public
N3 address to predict the contract hash and simulate deployment on TestNet.
It sends an `invokescript` request with the deployer as signer. It never signs
or broadcasts a transaction. If the address is unset, the example reads `NEO_WIF`
for compatibility.

```bash
NEO_DEPLOYER_ADDRESS=NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP cargo run --locked -p neo_contracts_examples --example deploy_neo_contract
```

In PowerShell, set `$env:NEO_DEPLOYER_ADDRESS = "NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP"`
before running the same `cargo run` command.

To check the expected hash locally without an account or network connection,
run the fixture test.

```bash
cargo test --locked -p neo_contracts_examples --example deploy_neo_contract
```

### Troubleshooting

- For compilation errors, check `rustc --version` and the package name in the example's `Cargo.toml`.
- Check the network and endpoint in the selected source file. Some examples
  query both MainNet and TestNet. Only examples that read `NEO_RPC_URL` honor that setting.
- For event scans, use a node that serves `getapplicationlog` for the selected blocks.

### **Example-Specific Issues**

| Example | Common Issues | Solutions |
|---------|---------------|-----------|
| **neo_nodes** | Network connectivity | Try multiple endpoints |
| **neo_wallets** | Key management | Use proper secure storage |
| **neo_contracts** | Simulation failure | Check the VM exception and the deployer address |
| **neo_nep17_tokens** | Token queries | Verify contract addresses |

## 📖 **Learning Path**

### **Beginner Path**
1. **[connect_to_node](neo_nodes/examples/connect_to_node.rs)** - Basic connectivity
2. **[wallet_management](neo_wallets/examples/wallet_management.rs)** - Account creation
3. **[nep17_token_operations](neo_nep17_tokens/examples/nep17_token_operations.rs)** - Token basics

### **Intermediate Path**  
1. **[create_and_send_transaction](neo_transactions/examples/create_and_send_transaction.rs)** - Transaction creation
2. **[interact_with_contract](neo_smart_contracts/examples/interact_with_contract.rs)** - Contract interaction
3. **[deploy_neo_contract](neo_contracts/examples/deploy_neo_contract.rs)** - TestNet deployment simulation

### **Advanced Path**
1. **[famous_contracts](neo_famous_contracts/)** - Production contract interaction
2. **[neo_nns](neo_nns/)** - Name service integration
3. **[neo_x](neo_x/)** - EVM compatibility

## 💡 **Best Practices**

### **Development Workflow**
1. **Start with TestNet** - Always test on TestNet first
2. **Use proper error handling** - Implement comprehensive error management
3. **Validate inputs** - Check all user inputs and contract parameters
4. **Monitor transactions** - Track transaction status and confirmations
5. **Security first** - Never log private keys or sensitive data

### **Production Deployment**
1. **Audit thoroughly** - Review all code before MainNet deployment
2. **Use hardware wallets** - For signing valuable transactions
3. **Implement monitoring** - Track contract health and performance
4. **Plan for upgrades** - Design contracts with upgrade mechanisms
5. **Have recovery plans** - Prepare for emergency scenarios

## 🤝 **Contributing**

### **Adding New Examples**
1. Create example in appropriate category directory
2. Follow the established code structure and documentation style
3. Include comprehensive comments and error handling
4. Add example to category's `Cargo.toml`
5. Update this README with new example information
6. Test thoroughly on TestNet

### **Improving Existing Examples**
1. Ensure compatibility with latest NeoRust APIs
2. Add more comprehensive error handling
3. Improve documentation and comments
4. Add performance optimizations
5. Include additional security considerations

### **Documentation Standards**
- Start with clear overview and purpose
- Include step-by-step explanations
- Provide best practices and security tips
- Add troubleshooting information
- Include links to relevant resources

## 🔗 **Additional Resources**

### **Neo N3 Documentation**
- [Neo Developer Guide](https://docs.neo.org/)
- [Neo N3 RPC API](https://docs.neo.org/docs/en-us/reference/rpc/latest-version/api.html)
- [Smart Contract Development](https://docs.neo.org/docs/en-us/develop/write/basics.html)

### **NeoRust SDK**
- [SDK Documentation](https://docs.rs/neo3)
- [GitHub Repository](https://github.com/R3E-Network/NeoRust)
- [Release Notes](https://github.com/R3E-Network/NeoRust/releases)

### **Community Resources**  
- [Neo Discord](https://discord.gg/neo)
- [Neo Reddit](https://reddit.com/r/NEO)
- [Neo Developer Community](https://neo.org/dev)

---

**Happy coding with NeoRust! 🦀⚡**

> 💡 **Pro Tip**: Start with the `neo_nodes` examples to understand basic connectivity, then progress through the categories based on your specific use case. 
