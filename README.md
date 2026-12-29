# Framer

Framer is a local wallet for Hegota devnet 1. It sends ETH using EIP-8141 frame transactions with either an imported Ethereum key or a new leanSPHINCS smart account.

## Run

Run `./run.sh` and open http://127.0.0.1:8141. The launcher runs `cargo run --locked` from the project directory. The Rust executable embeds the UI. Stop it with Ctrl+C.

Use `cargo +1.100 test --locked` to run the integration tests against the pinned Bogota EVM. They use an in-memory chain and a mock RPC.

## Set up a wallet

- **Import key** uses an existing undelegated Ethereum address. Enter its 32-byte hexadecimal devnet private key and choose a vault password. Framer signs with secp256k1. No deployment is needed.
- **New leanSPHINCS** generates a key locally. Choose a vault password and download an encrypted backup. Use a funded, unlocked RPC account to deploy the wallet contract with `eth_sendTransaction`. The selected deployer pays the gas. Alternatively, copy the creation bytecode, deploy it through another signer, then attach the resulting address. Framer checks the deployed runtime against your public key. Refresh after mining, then fund the wallet with devnet ETH.

Under **RPC connection**, enter a Hegota devnet 1 endpoint. The default is `http://127.0.0.1:8545`. Use devnet funds only. Framer identifies networks by chain ID and genesis hash.

## Send ETH

Enter an address without contract code and a positive ETH amount. **Review transfer** shows the recipient, amount, nonce and maximum fee. You can edit these inputs without signing.

**Sign transfer** checks the account and network again, reserves a signing count and saves the signed bytes locally. **Send transfer** submits those bytes using `eth_sendRawTransaction`. Retrying the same bytes uses no additional signature. Check the receipt for all three frame results.

One signed transfer can be outstanding at a time. **Update fee** previews a replacement for the same recipient, amount and nonce. It increases both fee caps by at least 12.5 percent. Signing the replacement uses another signature. Framer checks the original and replacement hashes because either can mine first.

## Keys and recovery

The vault lives at `.framer/vault.json` by default. Set `FRAMER_DATA_DIR` to use a different directory. The backend derives the encryption key with Argon2id and encrypts the payload with ChaCha20-Poly1305. It keeps the wallet unlocked until you lock it or stop the process. The loopback server checks the request host, origin and fetch context. Keep it local to one user.

Download a fresh encrypted backup after signing. Store the password separately. With Framer stopped, restore the backup to the vault path and unlock it with the original password. A forgotten password cannot be recovered. The leanSPHINCS contract has an immutable public key. Transfer funds to a new account before reaching Framer's local 340,000-signature cap. All copies share the same key. Older backups have older counts, and failed or unbroadcast signatures can consume the budget.

**Earlier vaults.** An imported EOA vault can be opened if it has no outstanding transfer. The next save writes version 2. Keep a backup before upgrading. Older leanSPHINCS keys and deployed contracts use a different protocol. Framer leaves those vaults untouched. Keep the previous version for access on the original network and use a separate data directory for devnet 1.

## Devnet 1 encoding

Each transfer has a native proof, self-targeted verification with flags 3 and a sender frame. The two leading bytes of a claim are the key and message lengths. An all-zero message selects the transaction signing digest.

| Proof target | Key | Digest | Witness | Total bytes | Execution gas |
| --- | ---: | ---: | ---: | ---: | ---: |
| secp256k1 (`0x81a1`) | 32 | 32 | 65 | 131 | 3,100 |
| leanSPHINCS (`0x81a3`) | 40 | 40 | 6,772 | 6,854 | 23,600 |

Alloy commits to the witness length before signing. The smart account copies the claim prefix and public key into memory, checks the 82-byte claim with `HASCLAIM`, and calls `APPROVE` for execution and payment. The verify frame reserves 10,000 execution gas. The sender frame reserves 30,000 execution and 500,000 state gas. The initial fee budget uses twice the base fee plus the priority fee, multiplied by the derived gas limit.

The exact revisions of Alloy, EIP types, leanVM and evm2 are in [Cargo.toml](Cargo.toml). Recheck both signing paths and the deployed runtime when changing a protocol dependency.
