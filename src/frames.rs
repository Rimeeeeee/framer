use crate::wallet::{OpenWallet, Prepared};
use alloy_consensus::TxEip8141;
use alloy_eips::{
    Decodable2718,
    eip8141::{ATOMIC_BATCH_FLAG, ENTRY_POINT, Frame, FrameLimits, FrameMode, MAX_FRAMES},
};
use alloy_primitives::{
    Address, U256, hex,
    utils::{format_ether, parse_ether},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionFrame {
    pub to: Address,
    pub amount: String,
    // An explicit "0x" calls a contract with empty input. Omission is a plain transfer.
    pub data: Option<String>,
    pub entry_point: bool,
    pub atomic: bool,
    pub execution: u64,
    pub state: u64,
}

fn verify() -> Frame {
    Frame {
        mode: FrameMode::Verify,
        flags: 3,
        limits: FrameLimits {
            execution: 10_000,
            state: 0,
        },
        ..Default::default()
    }
}
pub fn expiry_frame(deadline: u64) -> Frame {
    Frame {
        mode: FrameMode::Verify,
        target: alloy_eips::eip8141::EXPIRY_VERIFIER.into(),
        limits: FrameLimits {
            execution: 10_000,
            state: 0,
        },
        data: deadline.to_be_bytes().to_vec().into(),
        ..Default::default()
    }
}

pub fn build(proof: Frame, actions: Vec<ActionFrame>) -> Result<(Vec<Frame>, Vec<usize>)> {
    ensure!(
        (1..=MAX_FRAMES - 2).contains(&actions.len()),
        "Choose between 1 and {} actions",
        MAX_FRAMES - 2
    );
    ensure!(
        !actions.last().unwrap().atomic,
        "The last frame cannot link to another frame"
    );
    let mut frames = vec![proof, verify()];
    let mut calls = Vec::new();
    for action in actions {
        let index = frames.len();
        ensure!(
            !action.to.is_zero(),
            "Frame {index} needs a nonzero address"
        );
        let (whole, fraction) = action
            .amount
            .split_once('.')
            .unwrap_or((&action.amount, "0"));
        ensure!(
            (1..=78).contains(&whole.len())
                && (1..=18).contains(&fraction.len())
                && whole
                    .bytes()
                    .chain(fraction.bytes())
                    .all(|b| b.is_ascii_digit()),
            "Enter a decimal ETH amount with at most 18 decimal places for frame {index}"
        );
        let value = parse_ether(&action.amount)?;
        ensure!(
            !action.entry_point || value.is_zero(),
            "DEFAULT frames cannot send ETH"
        );
        let data = if let Some(data) = action.data {
            calls.push(index);
            hex::decode(
                data.strip_prefix("0x")
                    .context("Calldata must start with 0x")?,
            )
            .with_context(|| format!("Invalid hex calldata for frame {index}"))?
        } else {
            ensure!(
                !value.is_zero(),
                "Transfer amount must be greater than zero"
            );
            Vec::new()
        };
        frames.push(Frame {
            mode: if action.entry_point {
                FrameMode::Default
            } else {
                FrameMode::Sender
            },
            flags: if action.atomic { ATOMIC_BATCH_FLAG } else { 0 },
            target: action.to.into(),
            value,
            data: data.into(),
            limits: FrameLimits {
                execution: action.execution,
                state: action.state,
            },
        });
    }
    Ok((frames, calls))
}

pub fn total(tx: &TxEip8141) -> Result<U256> {
    tx.frames.iter().try_fold(U256::ZERO, |sum, f| {
        sum.checked_add(f.value).context("Total amount overflow")
    })
}

fn describe(f: &Frame, call: bool) -> Value {
    let mode = match f.mode {
        FrameMode::Proof => "Proof",
        FrameMode::Verify => "Verify",
        FrameMode::Sender => "Sender",
        FrameMode::Default => "Default",
    };
    json!({
        "mode": mode, "to": f.target_address(),
        "flags": f.flags, "atomic": f.is_atomic_batch(), "amount": format_ether(f.value),
        "execution": f.limits.execution, "state": f.limits.state,
        "data": (call || (!f.mode.is_proof() && !f.data.is_empty())).then_some(&f.data), "bytes": f.data.len(),
        "witness": f.proof().map(|claim| f.data.len() - claim.encoded.len())
    })
}

pub fn templates() -> Value {
    json!({
        "ethereum": describe(&OpenWallet::proof_template(true), false),
        "pq": describe(&OpenWallet::proof_template(false), false),
        "verify": describe(&verify(), false), "entryPoint": ENTRY_POINT, "max": MAX_FRAMES,
        "expiry":describe(&expiry_frame(0),true)
    })
}

pub fn describe_all(tx: &TxEip8141, calls: &[usize]) -> Vec<Value> {
    tx.frames
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let mut item = describe(f, calls.contains(&i));
            item["to"] = json!(f.resolved_target(tx.sender));
            item
        })
        .collect()
}

pub fn summary(tx: &TxEip8141, calls: &[usize]) -> Result<Value> {
    Ok(
        json!({"hash":tx.tx_hash(), "amount":format_ether(total(tx)?),
        "maxFee":format_ether(tx.fees.max_fee), "chainId":tx.chain_id, "nonce":tx.nonce.to_string(),
        "gas":tx.gas_limit(), "sender":tx.sender, "frames":describe_all(tx, calls),
        "encodedBytes":tx.eip2718_encoded_length(),
        "proofBytes":tx.frames.iter().filter_map(|f| f.proof()).map(|c| c.proof.len()).sum::<usize>(),
        "expiry":tx.frames.iter().find(|f| f.is_expiry_verifier()).map(|f| u64::from_be_bytes(f.data[..8].try_into().unwrap()))}),
    )
}

impl Prepared {
    pub fn transaction(&self) -> Result<TxEip8141> {
        let tx = TxEip8141::decode_2718_exact(&hex::decode(&self.raw)?)?;
        ensure!(tx.tx_hash() == self.hash, "Saved transaction hash mismatch");
        Ok(tx)
    }

    pub fn review(&self) -> Result<Value> {
        let mut info = summary(&self.transaction()?, &self.calls)?;
        info["genesis"] = json!(self.genesis);
        if self.migration {
            info["migration"] = json!(true);
        }
        Ok(info)
    }
}
