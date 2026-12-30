# Framer

Framer is a local wallet for Hegota devnet 1. It batches ETH transfers and contract calls in EIP-8141 transactions using an imported Ethereum key or a leanSPHINCS smart account.

## Workbench

The frame editor supports dragging actions, keyboard reorder buttons, ERC-20 transfers and approvals, and dependencies through atomic groups. Choose **Run after frame succeeds** to join the intervening actions into one atomic group. Removing the atomic link removes the dependency. Verify token decimals before building token calls.

**Export JSON** saves an unsigned draft. **Open JSON** rebuilds its actions and expiry. **Save template** stores a named draft in browser storage. **Tools → Saved** searches templates and the unlocked wallet’s history, inspects transactions and rebuilds their actions with a fresh nonce. Rebuilding history clears the old expiry. The encrypted vault retains up to 30 signed transactions within a size limit, including replacements. Test history lasts until the page reloads.

Set **Expires at** under **Transaction conditions** to insert the canonical expiry verification frame. The verifier must already be deployed on the selected devnet. Expiry reserves one of the 64 frame slots. Custom conditions can use verifier frames in the envelope editor.

**Simulate batch** runs the reviewed draft through the node’s `debug_traceCall` with a mux tracer at a fixed block hash. Native proof placeholders allow unsigned simulation without consuming a signature. This executes the whole batch and reports call outcomes and account/storage changes. It does not validate the eventual signatures. Network state can change before mining. The node must support frame calls, native proof placeholders, `callTracer`, `prestateTracer` and `muxTracer`.

The review reports encoded size and proof witness bytes. Receipts show per-frame execution and state gas, including failed and rolled-back frames. If the transaction hash matches the last simulation, the receipt compares expected and actual frame execution.

**Tools → ABI** accepts a JSON ABI for calldata, return values, event logs and revert decoding. It also encodes arguments for a full function signature. ERC-20 definitions are included. Enter numeric arguments as decimal strings to preserve precision. Contract ABIs are supplied by the user.

## External verification and payment policies

**Tools → Envelope** inspects a full EIP-8141 transaction JSON or signed raw envelope. Every proof, verifier, payer and action frame is preserved. This supports envelopes prepared by sponsored accounts, multisignature accounts or custom verification contracts. Their account-specific signers must supply the final proof bytes. Framer’s built-in wallets keep their existing single-key verification policy and pay their own fees.

You can export the reviewed wallet transaction into this editor, edit its frames, pass it to the appropriate signer, then import the signed envelope. Editing signed fields requires new proofs. **Validate and simulate** uses `eth_simulateFrameTransaction` and a full-proof call trace. Sending rechecks the chain, confirms the inspected hash and validates the envelope before submission. The node’s admission policy determines which account and payer configurations it accepts.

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

Use **Step into**, **Step over** and **Step out** on opcode traces. **Run to breakpoint** accepts a decimal PC or an opcode name and advances to its next occurrence. Memory supports byte offsets, and storage supports slot/value filtering. Call entries show their parents and gas usage. Select a call to collapse or expand its children, or send its input, output, revert or logs to the ABI decoder.

## Tests

Use `cargo +1.100 test --locked` to run the integration tests against the pinned Bogota EVM. They use an in-memory chain and a mock RPC.

## Set up a wallet

- **Import key** uses an existing undelegated Ethereum address. Enter its 32-byte hexadecimal devnet private key and choose a vault password. Framer signs with secp256k1. No deployment is needed.
- **New leanSPHINCS** generates a key locally. Choose a vault password and download an encrypted backup. Use a funded, unlocked RPC account to deploy the wallet contract with `eth_sendTransaction`. The selected deployer pays the gas. Alternatively, copy the creation bytecode, deploy it through another signer, then attach the resulting address. Framer checks the deployed runtime against your public key. Refresh after mining, then fund the wallet with devnet ETH.

Under **RPC connection**, enter a Hegota devnet 1 endpoint. The default is `http://127.0.0.1:8545`. Use devnet funds only. Framer identifies networks by chain ID and genesis hash.

## Migrate an Ethereum address to PQ

Unlock an imported Ethereum wallet, connect to its devnet and choose **Migrate to PQ** under account details. The address must have no delegation or contract code, and any outstanding signed transaction must be resolved first.

Framer generates a leanSPHINCS key, saves it in the encrypted vault and shows the migration transaction. Download the new PQ backup and confirm that it is saved before signing. This backup contains the new secret key. Backups made before preparation contain only the Ethereum key.

The migration includes the current EOA proof, the new leanSPHINCS proof, sender verification and the native set-key operation. Both keys sign the same transaction. The native account delegate at `0x0000000000000000000000000000000000008141` installs the new verifier and public key, retaining the original address and its balance, tokens, storage and allowances. The EIP-7851 delegation permanently disables protocol ECDSA authentication on this network.

Choose **Send transaction**, then refresh after mining. Framer checks the delegation indicator and both stored key words before switching to PQ signing. A failed migration leaves the original signing method active. Signed migrations can be resent or replaced with higher fees. An original or replacement transaction can mine first.

Preparation, signatures and the PQ counter are saved before submission. Restarting or unlocking resumes the flow. A restored migration backup can recognize an already-migrated address. Download a fresh backup after signing to preserve the latest signing count. The original EOA key remains encrypted in the vault but cannot authorize protocol transactions on the migrated account. Framer currently binds this migrated wallet to the selected chain ID and genesis hash.

Migration vaults use version 3 so older Framer builds reject them rather than overwriting their PQ key data. Ordinary wallets continue to use version 2.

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
