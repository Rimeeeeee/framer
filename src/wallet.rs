use alloy_consensus::TxEip8141;
use alloy_eips::eip8141::{
    Frame, FrameLimits, FrameMode, LEANSPHINCS_VERIFIER, SECP256K1_VERIFIER,
};
use alloy_primitives::{Address, B256, hex, keccak256};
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
};
use zeroize::{Zeroize, Zeroizing};

pub const SIGNING_BUDGET: u32 = 340_000;
const AAD: &[u8] = b"framer-vault-v1";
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
    pub raw: String,
    pub to: Address,
    pub amount: String,
    pub max_fee: String,
    pub chain_id: u64,
    pub genesis: B256,
    pub nonce: u64,
    pub gas: u64,
}
#[derive(Serialize, Deserialize)]
pub struct WalletData {
    seed: B256,
    #[serde(default)]
    pub ethereum: bool,
    pub used: u32,
    pub accounts: Vec<Account>,
    pub prepared: Option<Prepared>,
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
            },
            key: derive(password, &salt)?,
            salt,
        };
        wallet.save(path)?;
        Ok(wallet)
    }
    pub fn ethereum_address(&self) -> Result<Option<Address>> {
        if self.data.ethereum {
            Ok(Some(self.ethereum_signer()?.address()))
        } else {
            Ok(None)
        }
    }
    fn ethereum_signer(&self) -> Result<PrivateKeySigner> {
        PrivateKeySigner::from_bytes(&self.data.seed).context("Invalid Ethereum private key")
    }
    pub fn proof_frame(&self) -> Result<Frame> {
        let mut data;
        let (target, execution) = if self.data.ethereum {
            data = self.ethereum_signer()?.address().into_word().to_vec();
            data.resize(129, 0);
            (SECP256K1_VERIFIER, 3100)
        } else {
            let pk = self.public_key();
            data = keccak256(pk).to_vec();
            data.extend_from_slice(&[0; 32]);
            data.extend_from_slice(pk.as_slice());
            data.resize(5746, 0);
            (LEANSPHINCS_VERIFIER, 21300)
        };
        Ok(Frame {
            mode: FrameMode::Proof,
            target: target.into(),
            data: data.into(),
            limits: FrameLimits {
                execution,
                state: 0,
            },
            ..Default::default()
        })
    }
    pub fn sign_transaction(&self, tx: &mut TxEip8141) -> Result<()> {
        let hash = tx.signature_hash();
        let mut data = tx.frames[0].data.to_vec();
        if self.data.ethereum {
            let signature = self.ethereum_signer()?.sign_hash_sync(&hash)?;
            data[64] = u8::from(signature.v());
            data[65..97].copy_from_slice(&signature.r().to_be_bytes::<32>());
            data[97..129].copy_from_slice(&signature.s().to_be_bytes::<32>());
        } else {
            let mut message = lean_sphincs::Message::ZERO;
            message[..32].copy_from_slice(hash.as_slice());
            let signature =
                lean_sphincs::sign(self.seed(), &message).context("leanSPHINCS signing failed")?;
            ensure!(
                lean_sphincs::verify(&self.public_key(), &message, signature.as_slice()),
                "Local signature verification failed"
            );
            data[100..].copy_from_slice(signature.as_slice());
        }
        tx.frames[0].data = data.into();
        ensure!(tx.signature_hash() == hash, "Signing hash changed");
        Ok(())
    }
    pub fn seed(&self) -> &B256 {
        &self.data.seed
    }
    pub fn public_key(&self) -> lean_sphincs::PublicKey {
        lean_sphincs::key_gen(&self.data.seed)
    }
    pub fn owner(&self) -> B256 {
        keccak256(self.public_key())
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
                    aad: AAD,
                },
            )
            .map_err(|_| anyhow::anyhow!("Vault encryption failed"))?;
        let vault = Vault {
            version: 1,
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
        ensure!(fs::metadata(path)?.len() < 1_000_000, "Invalid vault size");
        let vault: Self = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(vault.version == 1, "Unsupported vault version");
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
                        aad: AAD,
                    },
                )
                .map_err(|_| anyhow::anyhow!("Wrong password or damaged vault"))?,
        );
        let data: WalletData = serde_json::from_slice(&plaintext)?;
        Ok(OpenWallet { data, key, salt })
    }
}

/// Immutable owner. Ordinary calls receive ETH. Only an entry-point VERIFY frame
/// can authorize execution and payment, after checking the canonical claim.
pub fn runtime(owner: B256) -> Vec<u8> {
    let mut code = vec![0x33, 0x60, 0xaa, 0x14, 0x60, 0, 0x57, 0x00]; // CALLER == entry point -> verify, otherwise STOP
    code[5] = code.len() as u8;
    code.extend([
        0x5b, 0x60, 0x02, 0x60, 0x0a, 0xb0, 0xb3, 0x60, 0x01, 0x14, 0x15, 0x60, 0, 0x57,
    ]);
    let mode_jump = code.len() - 2;
    code.extend([0x60, 0x08, 0xb0, 0x7f]);
    code.extend(owner);
    code.extend([0x61, 0x81, 0xa3, 0xb4, 0x15, 0x60, 0, 0x57]);
    let claim_jump = code.len() - 2;
    code.extend([0x60, 0x03, 0x5f, 0x5f, 0xaa]);
    let reject = code.len() as u8;
    code[mode_jump] = reject;
    code[claim_jump] = reject;
    code.extend([0x5b, 0x5f, 0x5f, 0xfd]);
    code
}
pub fn initcode(owner: B256) -> Vec<u8> {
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
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
    }
}
