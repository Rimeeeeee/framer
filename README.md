# Framer

A local Hegotá devnet wallet built with Alloy and LeanCrypto. Import an Ethereum EOA private key to use its existing address and send ETH with EIP-8141 frame transactions. The imported key is encrypted locally. A separate creation option supports leanSPHINCS smart accounts.

## Run

From this folder, run `cargo run --locked`, then open http://127.0.0.1:8141.

Rust 1.95 or newer builds the app. The integration tests require a Rust 1.100 or newer nightly toolchain for the pinned devnet EVM. Run `cargo +nightly test --locked` for those tests.

On Windows, `./run.ps1` starts Framer and selects D:\cargo as the Cargo cache when that directory is available. The server binds only to 127.0.0.1. Stop it with Ctrl+C. The UI is embedded in the executable and needs no Node build or remote assets.

## Import an Ethereum wallet

Choose Import Ethereum private key, paste the 32-byte hexadecimal private key, and choose a local vault password. Framer derives the existing EOA address with Alloy. Connect to the devnet RPC and use the balance already at that address. Review and send signs a secp256k1 PROOF frame to 0x81a1, a self-targeted VERIFY frame and an ETH SENDER frame. The seed and private key stay local.

Ethereum import currently supports EOAs without delegated code. It requires no wallet deployment or unlocked RPC account. This signer uses ECDSA. The leanSPHINCS option remains available separately.

## Create a leanSPHINCS wallet

1. Create a wallet with a password of at least 12 characters.
2. Expand Connection & account and connect to a Hegotá devnet RPC.
3. Deploy through a funded unlocked RPC account. This uses `eth_sendTransaction` and spends the selected deployer's gas. Alternatively, copy the creation bytecode, deploy through your own signer, and attach the resulting address. Framer checks the deployed runtime against your key.
4. Refresh after deployment, then fund the displayed wallet address with devnet ETH.
5. Enter a recipient and ETH amount, review the signed transfer and maximum total fee, then send. Use Check receipt and inspect the sender frame's result. Refresh after mining to prepare the next transfer.
6. Download an encrypted backup after signing and store its password separately.

This version supports ETH transfers to addresses without code. Deployment requires a compatible active devnet. A regular Ethereum node will reject type 0x06.

## leanSPHINCS account and transaction

The public key has 36 bytes. The immutable account owner is `keccak256(public_key)`. Its VERIFY path requires a native leanSPHINCS claim for the transaction's canonical signing hash and calls APPROVE for execution and payment. Ordinary calls accept ETH. There is no admin, withdrawal shortcut or key rotation operation. Moving to a new key requires deploying a new account and transferring its funds before exhausting the current key's signing budget.

Each transfer contains PROOF to 0x81a3, self-targeted VERIFY with flags 3, and SENDER to the recipient. Proof data is `key[32] || zero_message[32] || pk[36] || signature[5646]`. The wallet signs `signature_hash[32] || zero[4]`, matching this devnet's verifier. Alloy supplies the signing hash, transaction hash, canonical RLP encoding, gas reservation and transaction types. Nonce keys are empty. Fees use a total `max_fee` budget.

Framer reserves 21,300 execution gas for the native proof, 10,000 for account verification, and 30,000 execution plus 500,000 state gas for the ETH transfer. Maximum fees use twice the current base fee plus the RPC priority fee. State reservation and the proof calldata floor can make the maximum fee higher than actual fees. The app persists a signed transaction before submission and permits resubmitting identical bytes. It allows one outstanding transfer at a time. Update fee signs a replacement for the same recipient, amount and nonce, raising both fee caps by at least 12.5 percent. Review and send it separately. The original can still mine first. Refresh clears the completed transfer.

## Keys and recovery

The vault is `.framer/vault.json` under the launch directory. `FRAMER_DATA_DIR` can select another directory. It contains an Argon2id-derived-key / ChaCha20-Poly1305 encrypted payload with the seed, signing count, network accounts and most recent signed transaction. Generated leanSPHINCS seeds stay in the backend. An imported Ethereum private key travels from the import form to the local backend. Secret keys never go to the chain RPC. The local backend holds the decrypted seed until Lock or process exit. The password travels only from the local UI to the loopback backend.

Restore with Framer stopped by placing the latest encrypted backup at that vault path, then unlock with the original password. Backups are snapshots. Restoring an older copy rolls back its recorded signing count. Copies of a leanSPHINCS vault must share a lifetime total below 340,000 distinct signed messages. Failed and unbroadcast signatures consume the budget. The count reservation is written before signing. Keep the vault and signing records together. A forgotten password has no recovery path.

The UI and API are intended for a single local user. Requests check the loopback Host, Origin and fetch context and require a custom header for mutations. Do not expose the server through a proxy. The RPC learns public transaction and account data. Use devnet funds while this implementation is being validated.

## Pins

- Alloy `281dba09cd029b893ef6929a0e842a3df2cc232a`.
- EIP types `2e741f0c8a9e78473ae01a1202a81015f1ccd118`.
- LeanCrypto `211475b8bf641e0f32775db592f7922aff4f9f07`, beta.3, 5,646-byte signatures.
- Integration-test EVM `53b89f1a705544c4143e4a91a91959cf59afaeae`.

The native verifier's message mapping and account runtime are tied to these devnet revisions. Compatibility must be checked when upgrading the chain image or any protocol dependency.
