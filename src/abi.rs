use alloy_dyn_abi::{DynSolValue, EventExt, FunctionExt, JsonAbiExt, Specifier};
use alloy_json_abi::{Function, JsonAbi};
use alloy_primitives::{B256, hex};
use anyhow::{Context, Result, bail, ensure};
use axum::Json;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct Request {
    abi: JsonAbi,
    kind: String,
    #[serde(default)]
    data: String,
    #[serde(default)]
    topics: Vec<B256>,
    function: Option<String>,
    args: Option<Vec<String>>,
}

fn values(v: Vec<DynSolValue>) -> Value {
    Value::Array(v.into_iter().map(value).collect())
}
fn value(v: DynSolValue) -> Value {
    match v {
        DynSolValue::Bool(v) => json!(v),
        DynSolValue::String(v) => json!(v),
        DynSolValue::Uint(v, _) => json!(v.to_string()),
        DynSolValue::Int(v, _) => json!(v.to_string()),
        DynSolValue::Array(v) | DynSolValue::FixedArray(v) | DynSolValue::Tuple(v) => values(v),
        DynSolValue::Address(v) => json!(v),
        DynSolValue::Bytes(v) => json!(hex::encode_prefixed(v)),
        DynSolValue::FixedBytes(v, len) => json!(hex::encode_prefixed(&v[..len])),
        other => json!(format!("{other:?}")),
    }
}

pub async fn handle(Json(req): Json<Request>) -> crate::ApiResult {
    Ok(Json(process(req)?))
}
fn process(req: Request) -> Result<Value> {
    let data = hex::decode(&req.data)?;
    let functions = || req.abi.functions.values().flatten();
    let function = || -> Result<&Function> {
        functions()
            .find(|f| Some(f.signature().as_str()) == req.function.as_deref())
            .context("Choose a full function signature from the ABI")
    };
    match req.kind.as_str() {
        "encode" => {
            let f = function()?;
            let args = req.args.context("Enter the function arguments")?;
            ensure!(
                args.len() == f.inputs.len(),
                "Incorrect number of arguments"
            );
            let args = f
                .inputs
                .iter()
                .zip(args)
                .map(|(p, s)| p.resolve()?.coerce_str(&s))
                .collect::<alloy_dyn_abi::Result<Vec<_>>>()?;
            Ok(
                json!({"signature":f.signature(),"data":hex::encode_prefixed(f.abi_encode_input(&args)?)}),
            )
        }
        "output" => Ok(
            json!({"signature":function()?.signature(),"values":values(function()?.abi_decode_output(&data)?)}),
        ),
        "event" => {
            let event = req
                .abi
                .events
                .values()
                .flatten()
                .find(|e| e.anonymous || Some(&e.selector()) == req.topics.first())
                .context("Event signature absent from the ABI")?;
            let event_data = event.decode_log_parts(req.topics, &data)?;
            Ok(
                json!({"signature":event.signature(),"indexed":values(event_data.indexed),"values":values(event_data.body)}),
            )
        }
        "error" => {
            let builtins = JsonAbi::parse(["error Error(string)", "error Panic(uint256)"])?;
            let error = req
                .abi
                .errors
                .values()
                .chain(builtins.errors.values())
                .flatten()
                .find(|f| data.starts_with(f.selector().as_slice()))
                .context("Error signature absent from the ABI")?;
            Ok(
                json!({"signature":error.signature(),"values":values(error.abi_decode_input(&data[4..])?)}),
            )
        }
        "input" => {
            let f = functions()
                .find(|f| data.starts_with(f.selector().as_slice()))
                .context("Function selector absent from the ABI")?;
            Ok(json!({"signature":f.signature(),"values":values(f.abi_decode_input(&data[4..])?)}))
        }
        _ => bail!("Choose input, output, event, error or encode"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn dynamic_abi_roundtrip_and_event_error_decoding() {
        let abi = JsonAbi::parse([
            "function transfer(address to,uint256 amount) returns(bool)",
            "event Transfer(address indexed from,address indexed to,uint256 value)",
        ])
        .unwrap();
        let make = |kind: &str, data: String| Request {
            abi: abi.clone(),
            kind: kind.into(),
            data,
            topics: vec![],
            function: Some("transfer(address,uint256)".into()),
            args: None,
        };
        let mut req = make("encode", String::new());
        req.args = Some(vec![
            "0x1111111111111111111111111111111111111111".into(),
            "123".into(),
        ]);
        let encoded = process(req).unwrap();
        let decoded = process(make("input", encoded["data"].as_str().unwrap().into())).unwrap();
        assert_eq!(decoded["values"][1], "123");
        assert_eq!(
            process(make("output", format!("{:064x}", 1))).unwrap()["values"][0],
            true
        );
        assert_eq!(
            process(make("error", format!("4e487b71{:064x}", 17))).unwrap()["values"][0],
            "17"
        );
        let mut req = make("event", format!("{:064x}", 42));
        req.topics = vec![
            abi.events["Transfer"][0].selector(),
            B256::ZERO,
            B256::repeat_byte(1),
        ];
        assert_eq!(process(req).unwrap()["values"][0], "42");
        assert!(process(make("input", "12345678".into())).is_err());
    }
}
