# Framer

Framer is a local wallet for Hegota devnet 1. It batches ETH transfers and contract calls in EIP-8141 transactions using an imported Ethereum key or a leanSPHINCS smart account.

## Run

Run `./run.sh` and open http://127.0.0.1:8141. The launcher runs `cargo run --locked` from the project directory. The Rust executable embeds the UI. Stop it with Ctrl+C.

Open http://127.0.0.1:8141/#builder to draft frames without a key or RPC. The draft stays in the tab during wallet setup. Reloading clears unsigned edits. The header switches between light, system and dark mode. Only the theme preference is saved in browser storage.

## Test the UI

Open [Test mode](http://127.0.0.1:8141/test) for a sample wallet with 10 simulated ETH and a five-frame batch. Choose a signing method and an outcome. Select **Review transaction**, **Simulate signature**, **Simulate send**, then **Check receipt**. Try failing frame #3 with **Atomic batch** on and off to compare the results.

Test mode uses the local frame builder with placeholder proof bytes. It never opens a vault, contacts an RPC, signs, or broadcasts. Outcomes are scripted and contracts do not execute. The simulated balance deducts successful transfers and the maximum fee. **Reset test** restores the starting balance and sample frames. Reloading also clears the test session.

## Inspect a transaction

Open **Debugger** from the header. Enter a mined transaction hash and a trusted RPC URL that supports `debug_traceTransaction`. You can do this with the wallet locked. **Inspect transaction** on a receipt loads its hash and uses the wallet’s RPC. Framer requests each trace when you open its tab.

- **Calls** shows the call tree, the selected call’s parents, gas, input, output, logs and errors. Frame labels appear when the top-level calls match the receipt in order and target.
- **Opcodes** shows the program counter, depth, gas, stack, memory and storage reported by the node. Large traces may be truncated. Framer requests a logger limit of 1,000,000 and rejects RPC responses over 8 MiB.
- **State changes** compares accounts and storage slots from the node’s prestate tracer in diff mode.

**Save JSON** exports loaded traces. **Open JSON** reads a saved bundle or a single tracer result locally. In test mode, **Debugger** opens a scripted nested revert. Simulated receipts show only the frame outcomes because no contract bytecode ran.

## Tests

Use `cargo +1.100 test --locked` to run the integration tests against the pinned Bogota EVM. They use an in-memory chain and a mock RPC.

## Set up a wallet

- **Import key** uses an existing undelegated Ethereum address. Enter its 32-byte hexadecimal devnet private key and choose a vault password. Framer signs with secp256k1. No deployment is needed.
- **New leanSPHINCS** generates a key locally. Choose a vault password and download an encrypted backup. Use a funded, unlocked RPC account to deploy the wallet contract with `eth_sendTransaction`. The selected deployer pays the gas. Alternatively, copy the creation bytecode, deploy it through another signer, then attach the resulting address. Framer checks the deployed runtime against your public key. Refresh after mining, then fund the wallet with devnet ETH.

Under **RPC connection**, enter a Hegota devnet 1 endpoint. The default is `http://127.0.0.1:8545`. Use devnet funds only. Framer identifies networks by chain ID and genesis hash.

## Build a transaction

Framer generates the first two frames for your signer. Expand a row to inspect its target, flags and gas limits. Use **Add frame** to append actions, up to 64 frames including the two generated frames.

| Frame | Action |
| --- | --- |
| PROOF | The wallet signs the transaction digest with secp256k1 or leanSPHINCS. |
| VERIFY | The sender approves execution and payment. |
| SENDER | **Send ETH** transfers a positive amount to an address without code. **Contract call** calls a deployed contract as your wallet, optionally with ETH. |
| DEFAULT | **Entry point call** calls a deployed contract as the protocol entry point with zero ETH. |

Enter contract calldata as hex starting with `0x`. Empty input sends `0x`. Framer checks for deployed code but does not simulate calls or decode token approvals. Check the target, value, calldata and gas limits before signing.

**Atomic batch** links all actions by default. A failed action rolls back earlier actions in its group and skips the rest of that group. Gas fees still apply. Clear the checkbox to run actions independently, or change **Run atomically with next frame** on individual rows to define groups. Reordering keeps group boundaries in place.

**Review transaction** shows the ordered frames, total value, nonce, gas limit and maximum fee. **Sign transaction** checks the account, network, targets and balance again, reserves a signing count and saves the signed bytes locally. **Send transaction** submits them with `eth_sendRawTransaction`. Retrying the same bytes uses no additional signature. Check the receipt for each frame’s result.

One signed transaction can be outstanding at a time. **Update fee** keeps the same actions and nonce. It increases both fee caps by at least 12.5 percent. Signing the replacement uses another signature. Framer checks the original and replacement hashes because either can mine first.

## Keys and recovery

The vault lives at `.framer/vault.json` by default. Set `FRAMER_DATA_DIR` to use a different directory. The backend derives the encryption key with Argon2id and encrypts the payload with ChaCha20-Poly1305. It keeps the wallet unlocked until you lock it or stop the process. The loopback server checks the request host, origin and fetch context. Keep it local to one user.

Download a fresh encrypted backup after signing. Store the password separately. With Framer stopped, restore the backup to the vault path and unlock it with the original password. A forgotten password cannot be recovered. The leanSPHINCS contract has an immutable public key. Transfer funds to a new account before reaching Framer's local 340,000-signature cap. All copies share the same key. Older backups have older counts, and failed or unbroadcast signatures can consume the budget.

**Earlier vaults.** An imported EOA vault can be opened if it has no outstanding transfer. The next save writes version 2. Keep a backup before upgrading. Older leanSPHINCS keys and deployed contracts use a different protocol. Framer leaves those vaults untouched. Keep the previous version for access on the original network and use a separate data directory for devnet 1.

## Devnet 1 encoding

Each transaction starts with a native proof and self-targeted verification with flags 3. The two leading bytes of a claim are the key and message lengths. An all-zero message selects the transaction signing digest.

| Proof target | Key | Digest | Witness | Total bytes | Execution gas |
| --- | ---: | ---: | ---: | ---: | ---: |
| secp256k1 (`0x81a1`) | 32 | 32 | 65 | 131 | 3,100 |
| leanSPHINCS (`0x81a3`) | 40 | 40 | 6,772 | 6,854 | 23,600 |

Alloy commits to the witness length before signing. The smart account copies the claim prefix and public key into memory, checks the 82-byte claim with `HASCLAIM`, and calls `APPROVE` for execution and payment. The verify frame reserves 10,000 execution gas. Transfers default to 30,000 execution gas and calls to 150,000. Each action defaults to 500,000 state gas. The initial fee budget uses twice the base fee plus the priority fee, multiplied by the derived gas limit.

The exact revisions of Alloy, EIP types, leanVM and evm2 are in [Cargo.toml](Cargo.toml). Recheck both signing paths and the deployed runtime when changing a protocol dependency.
