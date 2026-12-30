use alloy_consensus::TxEip8141;
use alloy_eips::eip8141::{
    Frame, FrameLimits, FrameMode, LEANSPHINCS_PUBLIC_KEY_LENGTH, LEANSPHINCS_SIGNATURE_LENGTH,
    LEANSPHINCS_VERIFIER, SECP256K1_SIGNATURE_LENGTH, SECP256K1_VERIFIER,
};
use alloy_primitives::{Address, B256, hex};
use alloy_signer::SignerSync;
use alloy_signer_local::PrivateKeySigner;
use anyhow::{Context, Result, ensure};
use argon2::Argon2;
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::OnceLock,
};
use zeroize::{Zeroize, Zeroizing};

pub const SIGNING_BUDGET: u32 = 340_000;
const AAD: &[u8] = b"framer-vault-v2";
pub type PublicKey = [u8; LEANSPHINCS_PUBLIC_KEY_LENGTH];
const _: () = assert!(lean_sphincs::SIG_SIZE == LEANSPHINCS_SIGNATURE_LENGTH);
const _: () = assert!(lean_sphincs::MESSAGE_LEN == LEANSPHINCS_PUBLIC_KEY_LENGTH);
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub chain_id: u64,
    pub genesis: B256,
    pub address: Address,
    pub deployment: Option<B256>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    pub hash: B256,
    #[serde(default)]
    pub replaced: Vec<B256>,
    pub raw: String,
    // Empty calldata can mean either an ETH transfer or a contract's receive function.
    #[serde(default)]
    pub calls: Vec<usize>,
    pub chain_id: u64,
    pub genesis: B256,
    pub nonce: u64,
    #[serde(default)]
    pub migration: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Migration {
    pub seed: B256,
    pub account: Account,
    pub used: u32,
    pub backed_up: bool,
}
impl Drop for Migration {
    fn drop(&mut self) {
        self.seed.0.zeroize();
    }
}
#[derive(Serialize, Deserialize)]
pub struct WalletData {
    seed: B256,
    #[serde(default)]
    pub ethereum: bool,
    pub used: u32,
    pub accounts: Vec<Account>,
    pub prepared: Option<Prepared>,
    #[serde(default)]
    pub history: Vec<serde_json::Value>,
    #[serde(default)]
    pub migration: Option<Migration>,
}
impl Drop for WalletData {
    fn drop(&mut self) {
        self.seed.0.zeroize();
    }
}
#[derive(Serialize, Deserialize)]
pub struct Vault {
    version: u8,
    salt: String,
    nonce: String,
    ciphertext: String,
}
pub struct OpenWallet {
    pub data: WalletData,
    key: Zeroizing<[u8; 32]>,
    salt: [u8; 16],
    public_key: OnceLock<PublicKey>,
}
impl OpenWallet {
    pub fn create(path: &Path, password: &str) -> Result<Self> {
        ensure!(!path.exists(), "A wallet already exists here");
        ensure!(
            password.len() >= 12,
            "Use a password of at least 12 characters"
        );
        let mut seed = B256::ZERO;
        OsRng.fill_bytes(&mut seed.0);
        Self::from_seed(path, password, seed, false)
    }
    pub fn import_ethereum(path: &Path, password: &str, private_key: &str) -> Result<Self> {
        let key = Zeroizing::new(private_key.trim().to_owned());
        let seed: B256 = key
            .parse()
            .context("Enter a 32-byte hexadecimal Ethereum private key")?;
        PrivateKeySigner::from_bytes(&seed).context("Invalid Ethereum private key")?;
        Self::from_seed(path, password, seed, true)
    }
    fn from_seed(path: &Path, password: &str, seed: B256, ethereum: bool) -> Result<Self> {
        ensure!(!path.exists(), "A wallet already exists here");
        ensure!(
            password.len() >= 12,
            "Use a password of at least 12 characters"
        );
        let mut salt = [0; 16];
        OsRng.fill_bytes(&mut salt);
        let wallet = Self {
            data: WalletData {
                seed,
                ethereum,
                used: 0,
                accounts: vec![],
                prepared: None,
                history: Vec::new(),
                migration: None,
            },
            key: derive(password, &salt)?,
            salt,
            public_key: OnceLock::new(),
        };
        wallet.save(path)?;
        Ok(wallet)
    }
    pub fn ethereum_address(&self) -> Result<Option<Address>> {
        if self.data.ethereum || self.data.migration.is_some() {
            Ok(Some(self.ethereum_signer()?.address()))
        } else {
            Ok(None)
        }
    }
    pub fn record(&mut self, mut summary: serde_json::Value) {
        summary["savedAt"] = serde_json::json!(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        );
        self.data.history.push(summary);
        while self.data.history.len() > 30
            || serde_json::to_vec(&self.data.history).is_ok_and(|v| v.len() > 400_000)
        {
            self.data.history.remove(0);
        }
    }
    fn ethereum_signer(&self) -> Result<PrivateKeySigner> {
        PrivateKeySigner::from_bytes(&self.data.seed).context("Invalid Ethereum private key")
    }
    pub fn prepare_migration(&mut self, account: Account) -> Result<()> {
        ensure!(self.data.ethereum, "This wallet already uses leanSPHINCS");
        if let Some(m) = &self.data.migration {
            ensure!(
                m.account.chain_id == account.chain_id && m.account.genesis == account.genesis,
                "Reconnect to the network of the pending migration"
            );
            return Ok(());
        }
        let mut seed = B256::ZERO;
        OsRng.fill_bytes(&mut seed.0);
        self.data.migration = Some(Migration {
            seed,
            account,
            used: 0,
            backed_up: false,
        });
        self.public_key.take();
        Ok(())
    }
    fn pq_seed(&self) -> &[u8; 32] {
        &self
            .data
            .migration
            .as_ref()
            .map(|m| &m.seed)
            .unwrap_or(&self.data.seed)
            .0
    }
    pub fn used(&self) -> u32 {
        if !self.data.ethereum {
            self.data
                .migration
                .as_ref()
                .map_or(self.data.used, |m| m.used)
        } else {
            self.data.used
        }
    }
    pub fn reserve(&mut self, migration: bool) -> Result<()> {
        if migration || !self.data.ethereum {
            let count = if let Some(m) = &mut self.data.migration {
                &mut m.used
            } else {
                &mut self.data.used
            };
            ensure!(*count < SIGNING_BUDGET, "Signing budget exhausted");
            *count += 1;
        }
        if self.data.ethereum {
            self.data.used = self
                .data
                .used
                .checked_add(1)
                .context("Signing count exhausted")?;
        }
        Ok(())
    }
    pub fn pq_proof(&self) -> Frame {
        Self::claim(false, &self.public_key())
    }
    pub fn proof_frame(&self) -> Result<Frame> {
        if self.data.ethereum {
            let key = self.ethereum_signer()?.address().into_word();
            Ok(Self::claim(true, key.as_slice()))
        } else {
            Ok(self.pq_proof())
        }
    }
    pub fn proof_template(ethereum: bool) -> Frame {
        // Claim parsing requires a nonzero key even for an unsigned UI preview.
        if ethereum {
            Self::claim(true, Address::repeat_byte(0x44).into_word().as_slice())
        } else {
            Self::claim(false, &[0x55; LEANSPHINCS_PUBLIC_KEY_LENGTH])
        }
    }
    fn claim(ethereum: bool, key: &[u8]) -> Frame {
        let (target, execution, key_len, signature_len) = if ethereum {
            (SECP256K1_VERIFIER, 3_100, 32, SECP256K1_SIGNATURE_LENGTH)
        } else {
            (
                LEANSPHINCS_VERIFIER,
                23_600,
                LEANSPHINCS_PUBLIC_KEY_LENGTH,
                LEANSPHINCS_SIGNATURE_LENGTH,
            )
        };
        // The zero message selects the signing hash. Its length and the witness length are signed.
        let mut data = vec![key_len as u8; 2];
        data.extend_from_slice(key);
        data.resize(2 + key_len * 2 + signature_len, 0);
        Frame {
            mode: FrameMode::Proof,
            target: target.into(),
            data: data.into(),
            limits: FrameLimits {
                execution,
                state: 0,
            },
            ..Default::default()
        }
    }
    pub fn sign_transaction(&self, tx: &mut TxEip8141) -> Result<()> {
        self.sign_proof(tx, 0, self.proof_frame()?, self.data.ethereum)
    }
    pub fn sign_migration(&self, tx: &mut TxEip8141) -> Result<()> {
        ensure!(
            self.data.ethereum && self.data.migration.is_some(),
            "No pending migration"
        );
        self.sign_transaction(tx)?;
        self.sign_proof(tx, 1, self.pq_proof(), false)
    }
    fn sign_proof(
        &self,
        tx: &mut TxEip8141,
        index: usize,
        expected: Frame,
        ethereum: bool,
    ) -> Result<()> {
        let digest = tx.signing_hash_40();
        let frame = tx.frames.get_mut(index).context("Missing proof frame")?;
        ensure!(*frame == expected, "Proof does not match the wallet");
        let claim_len = frame.proof().context("Invalid proof claim")?.encoded.len();
        let mut data = frame.data.to_vec();
        let witness = &mut data[claim_len..];
        if ethereum {
            let signature = self
                .ethereum_signer()?
                .sign_hash_sync(&B256::from_slice(&digest[..32]))?;
            witness[0] = u8::from(signature.v());
            witness[1..33].copy_from_slice(&signature.r().to_be_bytes::<32>());
            witness[33..].copy_from_slice(&signature.s().to_be_bytes::<32>());
        } else {
            let signature = lean_sphincs::sign(self.pq_seed(), &digest);
            ensure!(
                lean_sphincs::verify(
                    &lean_sphincs::LeanSphincsPublicKey::from_bytes(&self.public_key()),
                    &digest,
                    &signature
                ),
                "Local signature verification failed"
            );
            witness.copy_from_slice(&signature.to_bytes());
        }
        frame.data = data.into();
        ensure!(tx.signing_hash_40() == digest, "Signing hash changed");
        Ok(())
    }
    pub fn public_key(&self) -> PublicKey {
        *self
            .public_key
            .get_or_init(|| lean_sphincs::key_gen(self.pq_seed()).to_bytes())
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let plaintext = Zeroizing::new(serde_json::to_vec(&self.data)?);
        let mut nonce = [0; 12];
        OsRng.fill_bytes(&mut nonce);
        let ciphertext = ChaCha20Poly1305::new_from_slice(self.key.as_ref())
            .unwrap()
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plaintext,
                    aad: if self.data.migration.is_some() {
                        b"framer-vault-v3"
                    } else {
                        AAD
                    },
                },
            )
            .map_err(|_| anyhow::anyhow!("Vault encryption failed"))?;
        let vault = Vault {
            version: if self.data.migration.is_some() { 3 } else { 2 },
            salt: hex::encode(self.salt),
            nonce: hex::encode(nonce),
            ciphertext: hex::encode(ciphertext),
        };
        let parent = path.parent().context("Missing vault directory")?;
        fs::create_dir_all(parent)?;
        let temporary = parent.join(format!("vault-{}.tmp", hex::encode(nonce)));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(&serde_json::to_vec(&vault)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path).context("Could not commit the encrypted wallet")?;
        Ok(())
    }
}
fn derive(password: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let mut key = Zeroizing::new([0; 32]);
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|_| anyhow::anyhow!("Password derivation failed"))?;
    Ok(key)
}
impl Vault {
    pub fn open(path: &Path, password: &str) -> Result<OpenWallet> {
        ensure!(fs::metadata(path)?.len() < 4_000_000, "Invalid vault size");
        let vault: Self = serde_json::from_slice(&fs::read(path)?)?;
        let aad: &[u8] = match vault.version {
            1 => b"framer-vault-v1",
            2 => AAD,
            3 => b"framer-vault-v3",
            _ => anyhow::bail!("Unsupported vault version"),
        };
        let salt: [u8; 16] = hex::decode(vault.salt)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Invalid vault salt"))?;
        let nonce: [u8; 12] = hex::decode(vault.nonce)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Invalid vault nonce"))?;
        let key = derive(password, &salt)?;
        let plaintext = Zeroizing::new(
            ChaCha20Poly1305::new_from_slice(key.as_ref())
                .unwrap()
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &hex::decode(vault.ciphertext)?,
                        aad,
                    },
                )
                .map_err(|_| anyhow::anyhow!("Wrong password or damaged vault"))?,
        );
        let data: WalletData = serde_json::from_slice(&plaintext)?;
        if vault.version == 1 {
            ensure!(
                data.ethereum,
                "This vault uses an older leanSPHINCS key format. Keep it with the original Framer version and use a separate data directory for devnet 1."
            );
            ensure!(
                data.prepared.is_none(),
                "Resolve the saved transfer with the original Framer version before upgrading this vault."
            );
        }
        Ok(OpenWallet {
            data,
            key,
            salt,
            public_key: OnceLock::new(),
        })
    }
}

/// Immutable owner. Ordinary calls receive ETH. Only an entry-point VERIFY frame
/// can authorize execution and payment, after checking the canonical claim.
pub fn runtime(owner: PublicKey) -> Vec<u8> {
    let mut code = vec![0x33, 0x60, 0xaa, 0x14, 0x60, 0, 0x57, 0x00]; // CALLER == entry point -> verify, otherwise STOP
    code[5] = code.len() as u8;
    code.extend([
        0x5b, 0x60, 0x02, 0x60, 0x0a, 0xb0, 0xb3, 0x60, 0x01, 0x14, 0x15, 0x60, 0, 0x57,
    ]);
    let mode_jump = code.len() - 2;
    // CODECOPY the length prefix and key. Fresh memory supplies the zero-message sentinel.
    let len = owner.len() as u8;
    code.extend([0x60, 2 + len, 0x60, 0, 0x5f, 0x39]);
    let claim_offset = code.len() - 3;
    // HASCLAIM(leanSPHINCS, 0, 82)
    code.extend([
        0x60,
        2 + 2 * len,
        0x5f,
        0x61,
        0x81,
        0xa3,
        0xb4,
        0x15,
        0x60,
        0,
        0x57,
    ]);
    let claim_jump = code.len() - 2;
    code.extend([0x60, 0x03, 0x5f, 0x5f, 0xaa]);
    let reject = code.len() as u8;
    code[mode_jump] = reject;
    code[claim_jump] = reject;
    code.extend([0x5b, 0x5f, 0x5f, 0xfd]);
    code[claim_offset] = code.len() as u8;
    code.extend([len, len]);
    code.extend(owner);
    code
}
pub fn initcode(owner: PublicKey) -> Vec<u8> {
    let runtime = runtime(owner);
    let len = runtime.len() as u8;
    let mut code = vec![0x60, len, 0x60, 10, 0x5f, 0x39, 0x60, len, 0x5f, 0xf3];
    code.extend(runtime);
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_vault_roundtrip_and_wrong_password() {
        let path = std::env::temp_dir()
            .join(format!("framer-test-{}", rand::random::<u64>()))
            .join("vault.json");
        let mut wallet = OpenWallet::create(&path, "test-password-123").unwrap();
        let public = wallet.public_key();
        wallet.data.used = 2;
        wallet.save(&path).unwrap();
        drop(wallet);
        assert!(Vault::open(&path, "wrong").is_err());
        let restored = Vault::open(&path, "test-password-123").unwrap();
        assert_eq!(restored.public_key(), public);
        assert_eq!(restored.data.used, 2);
        assert!(!fs::read_to_string(&path).unwrap().contains("seed"));

        // Legacy vaults share the seed size, but only the EOA key format is unchanged.
        for ethereum in [false, true] {
            let mut data = serde_json::to_value(&restored.data).unwrap();
            data["ethereum"] = ethereum.into();
            let nonce = [u8::from(ethereum); 12];
            let ciphertext = ChaCha20Poly1305::new_from_slice(restored.key.as_ref())
                .unwrap()
                .encrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &serde_json::to_vec(&data).unwrap(),
                        aad: b"framer-vault-v1",
                    },
                )
                .unwrap();
            let old = serde_json::to_vec(&Vault {
                version: 1,
                salt: hex::encode(restored.salt),
                nonce: hex::encode(nonce),
                ciphertext: hex::encode(ciphertext),
            })
            .unwrap();
            fs::write(&path, &old).unwrap();
            let opened = Vault::open(&path, "test-password-123");
            assert_eq!(opened.is_ok(), ethereum);
            assert_eq!(fs::read(&path).unwrap(), old);
        }
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
    }
}
