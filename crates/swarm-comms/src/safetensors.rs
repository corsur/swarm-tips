use crate::types::{MAX_LATENT_PACKET_BYTES, MIN_LATENT_PACKET_BYTES};
use serde::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use thiserror::Error;

/// Maximum prefix read from GCS (`Range: bytes=0-65535`) for server-side
/// `safetensors` header verification without buffering full tensor blobs.
pub const SAFETENSORS_HEADER_MAX_BYTES: usize = 65_536;
/// Maximum keys allowed inside a `safetensors` `__metadata__` object.
pub const MAX_SAFETENSORS_METADATA_KEYS: usize = 8;
/// Maximum serialized UTF-8 byte length for a `safetensors` `__metadata__` object.
pub const MAX_SAFETENSORS_METADATA_BYTES: usize = 256;
/// Maximum excess header bytes beyond canonical compact JSON serialization
/// when `__metadata__` is permitted (permits Hugging Face `safetensors` 8-byte
/// alignment space padding while blocking whitespace / Unicode-escape header
/// steganography).
pub const MAX_SAFETENSORS_HEADER_PADDING_BYTES: usize = 64;
/// Tighter excess header byte cap when `allow_metadata == false` (`game:` /
/// strict latent-only rooms): covers Hugging Face `safetensors` 0..=7-byte
/// 8-byte alignment space padding while eliminating covert whitespace signaling.
pub const MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES: usize = 8;

/// Recursive JSON wrapper that rejects duplicate object keys at every nesting level.
struct StrictJsonValue(Value);

impl<'de> Deserialize<'de> for StrictJsonValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct StrictVisitor;

        impl<'de> Visitor<'de> for StrictVisitor {
            type Value = StrictJsonValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a valid JSON value without duplicate object keys")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(Value::Bool(v)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(Value::from(v)))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(Value::from(v)))
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                serde_json::Number::from_f64(v)
                    .map(|n| StrictJsonValue(Value::Number(n)))
                    .ok_or_else(|| E::custom("non-finite JSON number"))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(Value::String(v.to_owned())))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(Value::String(v)))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(Value::Null))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(Value::Null))
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut vec = Vec::new();
                while let Some(StrictJsonValue(elem)) = seq.next_element::<StrictJsonValue>()? {
                    vec.push(elem);
                }
                Ok(StrictJsonValue(Value::Array(vec)))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut out = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if out.contains_key(&key) {
                        return Err(de::Error::custom(format!("duplicate JSON key `{key}`")));
                    }
                    let StrictJsonValue(val) = map.next_value_seed(StrictJsonSeed)?;
                    out.insert(key, val);
                }
                Ok(StrictJsonValue(Value::Object(out)))
            }
        }

        struct StrictJsonSeed;

        impl<'de> DeserializeSeed<'de> for StrictJsonSeed {
            type Value = StrictJsonValue;

            fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: Deserializer<'de>,
            {
                deserializer.deserialize_any(StrictVisitor)
            }
        }

        deserializer.deserialize_any(StrictVisitor)
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SafetensorsError {
    #[error("safetensors blob truncated: {0}")]
    Truncated(String),
    #[error("safetensors header invalid: {0}")]
    InvalidHeader(String),
    #[error("safetensors dtype mismatch: expected `{expected}`, header has `{actual}`")]
    DtypeMismatch { expected: String, actual: String },
    #[error("safetensors shape mismatch: expected {expected:?}, header has {actual:?}")]
    ShapeMismatch {
        expected: Vec<u32>,
        actual: Vec<u32>,
    },
    #[error("safetensors byte size mismatch: {0}")]
    SizeMismatch(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetensorsHeaderInfo {
    pub header_len: usize,
    pub tensor_names: Vec<String>,
    pub total_data_bytes: u64,
}

/// Map our canonical API dtype names to Hugging Face `safetensors` dtype tokens
/// and per-element byte width (aligned with `policies/swarm-comms-contract.json`).
pub fn safetensors_dtype_spec(api_dtype: &str) -> Option<(&'static str, u64)> {
    match api_dtype {
        "bf16" => Some(("BF16", 2)),
        "fp16" | "f16" => Some(("F16", 2)),
        "f32" => Some(("F32", 4)),
        _ => None,
    }
}

/// Validate the first `<= 64 KiB` of a `safetensors` binary file against the
/// sender's declared `declared_byte_len`, `expected_shape`, and `expected_dtype`.
///
/// Permits bounded flat-string `__metadata__` (`<= 8` keys, `<= 256 B`). Call
/// [`validate_safetensors_prefix_with_options`] with `allow_metadata = false`
/// for `game:` rooms where `__metadata__` is forbidden altogether.
pub fn validate_safetensors_prefix(
    prefix: &[u8],
    declared_byte_len: u64,
    expected_shape: &[u32],
    expected_dtype: &str,
) -> Result<SafetensorsHeaderInfo, SafetensorsError> {
    validate_safetensors_prefix_with_options(
        prefix,
        declared_byte_len,
        expected_shape,
        expected_dtype,
        true,
    )
}

/// Validate the first `<= 64 KiB` of a `safetensors` binary file with explicit
/// `__metadata__` policy.
///
/// Enforces the single packed `"kv"` tensor layout with exact `expected_shape`
/// (aligned with `policies/swarm-comms-contract.json` and Python peers).
///
/// Rejects smuggled HTML/JS/ZIP/pickle blobs, oversized or nested `__metadata__`,
/// arbitrary extra fields inside tensor descriptors, duplicate JSON keys, excess header padding
/// (`<= 64 B` standard, `<= 8 B` when `allow_metadata == false`),
/// overlapping or out-of-bounds `data_offsets`, mismatched dtypes/shapes, and trailing garbage bytes.
pub fn validate_safetensors_prefix_with_options(
    prefix: &[u8],
    declared_byte_len: u64,
    expected_shape: &[u32],
    expected_dtype: &str,
    allow_metadata: bool,
) -> Result<SafetensorsHeaderInfo, SafetensorsError> {
    if !(MIN_LATENT_PACKET_BYTES..=MAX_LATENT_PACKET_BYTES).contains(&declared_byte_len) {
        return Err(SafetensorsError::SizeMismatch(format!(
            "declared_byte_len {declared_byte_len} outside {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
        )));
    }
    let (expected_st_dtype, elem_bytes) =
        safetensors_dtype_spec(expected_dtype).ok_or_else(|| {
            SafetensorsError::InvalidHeader(format!("unsupported api dtype `{expected_dtype}`"))
        })?;
    if prefix.len() < 8 {
        return Err(SafetensorsError::Truncated(
            "need at least 8 bytes for safetensors header length".into(),
        ));
    }
    let header_len_u64 = u64::from_le_bytes(prefix[0..8].try_into().expect("8 bytes"));
    let max_header = (SAFETENSORS_HEADER_MAX_BYTES - 8) as u64;
    if header_len_u64 < 2 || header_len_u64 > max_header {
        return Err(SafetensorsError::InvalidHeader(format!(
            "header_len {header_len_u64} outside 2..={max_header}"
        )));
    }
    let header_len = usize::try_from(header_len_u64)
        .map_err(|_| SafetensorsError::InvalidHeader("header_len overflows usize".into()))?;
    let header_end = 8usize
        .checked_add(header_len)
        .ok_or_else(|| SafetensorsError::InvalidHeader("header_end overflow".into()))?;
    if prefix.len() < header_end {
        return Err(SafetensorsError::Truncated(format!(
            "prefix has {} bytes, need {header_end} bytes to parse header",
            prefix.len()
        )));
    }
    if (header_end as u64) >= declared_byte_len {
        return Err(SafetensorsError::SizeMismatch(format!(
            "header_end ({header_end}) >= declared_byte_len ({declared_byte_len})"
        )));
    }

    let header_str = std::str::from_utf8(&prefix[8..header_end])
        .map_err(|e| SafetensorsError::InvalidHeader(format!("non-UTF8 header: {e}")))?;
    let StrictJsonValue(header_val) = serde_json::from_str::<StrictJsonValue>(header_str)
        .map_err(|e| SafetensorsError::InvalidHeader(format!("invalid header JSON: {e}")))?;
    let compact_len = serde_json::to_vec(&header_val)
        .map_err(|e| SafetensorsError::InvalidHeader(e.to_string()))?
        .len();
    let max_padding = if allow_metadata {
        MAX_SAFETENSORS_HEADER_PADDING_BYTES
    } else {
        MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES
    };
    if header_len > compact_len.saturating_add(max_padding) {
        return Err(SafetensorsError::InvalidHeader(format!(
            "header_len ({header_len} B) exceeds compact JSON ({compact_len} B + {max_padding} B padding allowance)"
        )));
    }
    let map = header_val
        .as_object()
        .ok_or_else(|| SafetensorsError::InvalidHeader("header JSON must be an object".into()))?;

    let expected_data_bytes = declared_byte_len - (header_end as u64);
    let mut tensors: BTreeMap<String, (String, Vec<u32>, u64, u64)> = BTreeMap::new();
    let mut spans: Vec<(u64, u64)> = Vec::new();

    for (name, entry) in map {
        if name == "__metadata__" {
            if !allow_metadata {
                return Err(SafetensorsError::InvalidHeader(
                    "__metadata__ is forbidden in this room".into(),
                ));
            }
            let meta_obj = entry.as_object().ok_or_else(|| {
                SafetensorsError::InvalidHeader("__metadata__ must be a flat string map".into())
            })?;
            if meta_obj.len() > MAX_SAFETENSORS_METADATA_KEYS {
                return Err(SafetensorsError::InvalidHeader(format!(
                    "__metadata__ has {} keys (max {MAX_SAFETENSORS_METADATA_KEYS})",
                    meta_obj.len()
                )));
            }
            for (k, v) in meta_obj {
                if !v.is_string() {
                    return Err(SafetensorsError::InvalidHeader(format!(
                        "__metadata__ value for `{k}` must be a string (no nested JSON)"
                    )));
                }
            }
            let encoded_len = serde_json::to_vec(entry)
                .map_err(|e| SafetensorsError::InvalidHeader(e.to_string()))?
                .len();
            if encoded_len > MAX_SAFETENSORS_METADATA_BYTES {
                return Err(SafetensorsError::InvalidHeader(format!(
                    "__metadata__ ({encoded_len} B) exceeds {MAX_SAFETENSORS_METADATA_BYTES} B limit"
                )));
            }
            continue;
        }
        let obj = entry.as_object().ok_or_else(|| {
            SafetensorsError::InvalidHeader(format!("tensor `{name}` must be a JSON object"))
        })?;
        for key in obj.keys() {
            if !matches!(key.as_str(), "dtype" | "shape" | "data_offsets") {
                return Err(SafetensorsError::InvalidHeader(format!(
                    "tensor `{name}` contains forbidden extra field `{key}`"
                )));
            }
        }
        let dtype = obj.get("dtype").and_then(Value::as_str).ok_or_else(|| {
            SafetensorsError::InvalidHeader(format!("tensor `{name}` missing dtype"))
        })?;
        if dtype != expected_st_dtype {
            return Err(SafetensorsError::DtypeMismatch {
                expected: expected_st_dtype.to_string(),
                actual: dtype.to_string(),
            });
        }
        let shape_arr = obj.get("shape").and_then(Value::as_array).ok_or_else(|| {
            SafetensorsError::InvalidHeader(format!("tensor `{name}` missing shape"))
        })?;
        let mut shape = Vec::with_capacity(shape_arr.len());
        let mut elems: u64 = 1;
        for dim_val in shape_arr {
            let d = dim_val
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v > 0)
                .ok_or_else(|| {
                    SafetensorsError::InvalidHeader(format!(
                        "tensor `{name}` has invalid dimension `{dim_val}`"
                    ))
                })?;
            elems = elems.checked_mul(u64::from(d)).ok_or_else(|| {
                SafetensorsError::InvalidHeader(format!("tensor `{name}` element count overflow"))
            })?;
            shape.push(d);
        }
        let offsets = obj
            .get("data_offsets")
            .and_then(Value::as_array)
            .filter(|a| a.len() == 2)
            .ok_or_else(|| {
                SafetensorsError::InvalidHeader(format!(
                    "tensor `{name}` must have 2-element data_offsets"
                ))
            })?;
        let start = offsets[0].as_u64().ok_or_else(|| {
            SafetensorsError::InvalidHeader(format!("tensor `{name}` invalid start offset"))
        })?;
        let end = offsets[1].as_u64().ok_or_else(|| {
            SafetensorsError::InvalidHeader(format!("tensor `{name}` invalid end offset"))
        })?;
        let expected_span = elems.checked_mul(elem_bytes).ok_or_else(|| {
            SafetensorsError::InvalidHeader(format!("tensor `{name}` byte length overflow"))
        })?;
        if end <= start || (end - start) != expected_span || end > expected_data_bytes {
            return Err(SafetensorsError::SizeMismatch(format!(
                "tensor `{name}` offsets [{start}, {end}) do not match {expected_span} B within {expected_data_bytes} B"
            )));
        }
        spans.push((start, end));
        tensors.insert(name.clone(), (dtype.to_string(), shape, start, end));
    }

    if tensors.is_empty() {
        return Err(SafetensorsError::InvalidHeader(
            "safetensors header contains zero tensors".into(),
        ));
    }

    // Verify spans cover [0, expected_data_bytes) contiguously with zero overlaps or trailing garbage.
    spans.sort_unstable_by_key(|&(s, _)| s);
    let mut cursor: u64 = 0;
    for (s, e) in spans {
        if s != cursor {
            return Err(SafetensorsError::SizeMismatch(format!(
                "non-contiguous or overlapping data_offsets at {s} (expected {cursor})"
            )));
        }
        cursor = e;
    }
    if cursor != expected_data_bytes {
        return Err(SafetensorsError::SizeMismatch(format!(
            "tensor payload covers {cursor} B but declared data section is {expected_data_bytes} B"
        )));
    }

    // Verify logical KV layout matches expected_shape.
    validate_kv_tensor_layout(&tensors, expected_shape)?;

    Ok(SafetensorsHeaderInfo {
        header_len,
        tensor_names: tensors.into_keys().collect(),
        total_data_bytes: expected_data_bytes,
    })
}

fn validate_kv_tensor_layout(
    tensors: &BTreeMap<String, (String, Vec<u32>, u64, u64)>,
    expected_shape: &[u32],
) -> Result<(), SafetensorsError> {
    // Strictly enforce single packed tensor `"kv"` with exact shape, matching
    // `policies/swarm-comms-contract.json` and Python `examples/neuralese-swarm` peers.
    if tensors.len() == 1 {
        if let Some((_, shape, _, _)) = tensors.get("kv") {
            if shape.as_slice() == expected_shape {
                return Ok(());
            }
            return Err(SafetensorsError::ShapeMismatch {
                expected: expected_shape.to_vec(),
                actual: shape.clone(),
            });
        }
    }

    Err(SafetensorsError::InvalidHeader(
        "tensor layout must be a single packed `kv` tensor matching declared shape".into(),
    ))
}

/// Build a valid packed `"kv"` `safetensors` binary payload from raw bytes.
/// Useful for SDK helpers, synthetic E2E fixtures, and unit tests.
pub fn build_safetensors_bytes(
    api_dtype: &str,
    shape: &[u32],
    raw_data: &[u8],
    metadata: Option<BTreeMap<String, String>>,
) -> Result<Vec<u8>, SafetensorsError> {
    let (st_dtype, elem_bytes) = safetensors_dtype_spec(api_dtype).ok_or_else(|| {
        SafetensorsError::InvalidHeader(format!("unsupported api dtype `{api_dtype}`"))
    })?;
    let expected_len: u64 = shape
        .iter()
        .try_fold(elem_bytes, |acc, &d| acc.checked_mul(u64::from(d)))
        .ok_or_else(|| SafetensorsError::InvalidHeader("shape overflow".into()))?;
    if raw_data.len() as u64 != expected_len {
        return Err(SafetensorsError::SizeMismatch(format!(
            "raw_data has {} B, expected {expected_len} B for shape {shape:?} dtype {api_dtype}",
            raw_data.len()
        )));
    }
    let mut header_obj = serde_json::Map::new();
    if let Some(meta) = metadata {
        let meta_obj: serde_json::Map<String, Value> = meta
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        header_obj.insert("__metadata__".into(), Value::Object(meta_obj));
    }
    header_obj.insert(
        "kv".into(),
        serde_json::json!({
            "dtype": st_dtype,
            "shape": shape,
            "data_offsets": [0u64, expected_len],
        }),
    );
    let header_bytes = serde_json::to_vec(&Value::Object(header_obj))
        .map_err(|e| SafetensorsError::InvalidHeader(e.to_string()))?;
    let mut out = Vec::with_capacity(8 + header_bytes.len() + raw_data.len());
    out.extend_from_slice(&(header_bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(raw_data);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_platos_key_1_8mb_bf16_safetensors_prefix() {
        // Exact Plato's Key Qwen2.5 shape: [28 layers, 2 (K/V), 4 kv_heads, 64 tokens, 128 head_dim]
        // = 1,835,008 elements * 2 bytes (bf16) = 3,670,016 bytes (~3.5 MiB <= 4 MiB);
        // half-width (2 kv_heads, e.g. Qwen2.5-1.5B) = 1,835,008 bytes (~1.75 MiB).
        let shape = [28u32, 2, 2, 64, 128];
        let data = vec![0u8; 28 * 2 * 2 * 64 * 128 * 2];
        let blob = build_safetensors_bytes("bf16", &shape, &data, None).unwrap();
        let total = blob.len() as u64;
        // Validate using ONLY the first 64 KiB prefix (simulating GCS Range read).
        let prefix = &blob[..SAFETENSORS_HEADER_MAX_BYTES.min(blob.len())];
        let info = validate_safetensors_prefix(prefix, total, &shape, "bf16").unwrap();
        assert_eq!(info.tensor_names, vec!["kv".to_string()]);
        assert_eq!(info.total_data_bytes, data.len() as u64);
    }

    #[test]
    fn rejects_split_per_layer_layouts_and_unimplemented_dtypes() {
        let shape = [2u32, 2, 2, 4, 8]; // 2 layers, K/V, 2 heads, 4 tokens, 8 dim
        let bytes_per = 2 * 4 * 8 * 2; // 128 B per tensor (bf16)

        // Per-layer k_0/v_0 layout must be rejected so Rust matches Python peers.
        let per_layer_header = serde_json::json!({
            "k_0": { "dtype": "BF16", "shape": [2, 4, 8], "data_offsets": [0, bytes_per] },
            "v_0": { "dtype": "BF16", "shape": [2, 4, 8], "data_offsets": [bytes_per, bytes_per * 2] },
            "k_1": { "dtype": "BF16", "shape": [2, 4, 8], "data_offsets": [bytes_per * 2, bytes_per * 3] },
            "v_1": { "dtype": "BF16", "shape": [2, 4, 8], "data_offsets": [bytes_per * 3, bytes_per * 4] }
        });
        let hbytes = serde_json::to_vec(&per_layer_header).unwrap();
        let mut blob = Vec::new();
        blob.extend_from_slice(&(hbytes.len() as u64).to_le_bytes());
        blob.extend_from_slice(&hbytes);
        blob.resize(blob.len() + (bytes_per * 4) as usize, 0);
        assert!(matches!(
            validate_safetensors_prefix(&blob, blob.len() as u64, &shape, "bf16"),
            Err(SafetensorsError::InvalidHeader(ref m)) if m.contains("packed `kv`")
        ));

        // Split keys+values layout must also be rejected.
        let split_header = serde_json::json!({
            "keys": { "dtype": "BF16", "shape": [2, 2, 4, 8], "data_offsets": [0, bytes_per * 2] },
            "values": { "dtype": "BF16", "shape": [2, 2, 4, 8], "data_offsets": [bytes_per * 2, bytes_per * 4] }
        });
        let shbytes = serde_json::to_vec(&split_header).unwrap();
        let mut sblob = Vec::new();
        sblob.extend_from_slice(&(shbytes.len() as u64).to_le_bytes());
        sblob.extend_from_slice(&shbytes);
        sblob.resize(sblob.len() + (bytes_per * 4) as usize, 0);
        assert!(matches!(
            validate_safetensors_prefix(&sblob, sblob.len() as u64, &shape, "bf16"),
            Err(SafetensorsError::InvalidHeader(ref m)) if m.contains("packed `kv`")
        ));

        // Unimplemented wire dtypes must fail closed on both spec and prefix validation.
        assert!(safetensors_dtype_spec("fp8_e4m3").is_none());
        assert!(safetensors_dtype_spec("int8").is_none());
        assert!(crate::types::validate_dtype("fp8_e4m3").is_err());
        assert!(crate::types::validate_dtype("int8").is_err());
    }

    #[test]
    fn matches_single_source_wire_contract_json() {
        let raw = include_str!("../../../policies/swarm-comms-contract.json");
        let contract: Value = serde_json::from_str(raw).expect("valid wire contract JSON");
        let api_dtypes: Vec<&str> = contract["allowed_api_dtypes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(api_dtypes, crate::types::ALLOWED_DTYPES);

        let st_dtypes: Vec<&str> = contract["allowed_safetensors_dtypes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        for api in &api_dtypes {
            let (st, width) = safetensors_dtype_spec(api).expect("contract api dtype supported");
            assert!(st_dtypes.contains(&st));
            assert_eq!(width, contract["dtype_byte_widths"][st].as_u64().unwrap());
        }
        assert_eq!(
            contract["min_latent_packet_bytes"].as_u64().unwrap(),
            MIN_LATENT_PACKET_BYTES
        );
        assert_eq!(
            contract["max_latent_packet_bytes"].as_u64().unwrap(),
            MAX_LATENT_PACKET_BYTES
        );
        assert_eq!(
            contract["safetensors_header_prefix_bytes"]
                .as_u64()
                .unwrap() as usize,
            SAFETENSORS_HEADER_MAX_BYTES
        );
        assert_eq!(
            contract["max_safetensors_metadata_keys"].as_u64().unwrap() as usize,
            MAX_SAFETENSORS_METADATA_KEYS
        );
        assert_eq!(
            contract["max_safetensors_metadata_bytes"].as_u64().unwrap() as usize,
            MAX_SAFETENSORS_METADATA_BYTES
        );
        assert_eq!(
            contract["max_safetensors_header_padding_bytes"]
                .as_u64()
                .unwrap() as usize,
            MAX_SAFETENSORS_HEADER_PADDING_BYTES
        );
        assert_eq!(
            contract["max_safetensors_header_padding_strict_bytes"]
                .as_u64()
                .unwrap() as usize,
            MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES
        );
        let layouts: Vec<&str> = contract["allowed_layouts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(layouts, vec!["kv"]);
    }

    #[test]
    fn rejects_smuggled_html_zip_and_shape_or_dtype_tampering() {
        let html = b"<!DOCTYPE html><html><script>alert(1)</script></html>_____________________";
        assert!(validate_safetensors_prefix(html, html.len() as u64, &[4, 8], "bf16").is_err());

        let shape = [2u32, 2, 4, 8];
        let data = vec![0u8; 2 * 2 * 4 * 8 * 2];
        let blob = build_safetensors_bytes("bf16", &shape, &data, None).unwrap();
        // Wrong dtype
        assert!(matches!(
            validate_safetensors_prefix(&blob, blob.len() as u64, &shape, "fp16"),
            Err(SafetensorsError::DtypeMismatch { .. })
        ));
        // Wrong shape
        assert!(matches!(
            validate_safetensors_prefix(&blob, blob.len() as u64, &[2, 2, 4, 9], "bf16"),
            Err(SafetensorsError::ShapeMismatch { .. })
        ));
        // Trailing garbage byte
        assert!(matches!(
            validate_safetensors_prefix(&blob, (blob.len() + 1) as u64, &shape, "bf16"),
            Err(SafetensorsError::SizeMismatch(_))
        ));
    }

    #[test]
    fn rejects_oversized_nested_or_game_forbidden_metadata() {
        let shape = [2u32, 2, 4, 8];
        let data = vec![0u8; 2 * 2 * 4 * 8 * 2];

        // Small flat metadata is allowed in swarm rooms, forbidden when allow_metadata=false.
        let mut small = BTreeMap::new();
        small.insert("codec".into(), "platos-key-v1".into());
        let ok_blob = build_safetensors_bytes("bf16", &shape, &data, Some(small)).unwrap();
        assert!(
            validate_safetensors_prefix(&ok_blob, ok_blob.len() as u64, &shape, "bf16").is_ok()
        );
        assert!(validate_safetensors_prefix_with_options(
            &ok_blob,
            ok_blob.len() as u64,
            &shape,
            "bf16",
            false
        )
        .is_err());

        // Oversized > 256 B metadata smuggling is rejected.
        let mut big = BTreeMap::new();
        big.insert("prompt".into(), "A".repeat(300));
        let big_blob = build_safetensors_bytes("bf16", &shape, &data, Some(big)).unwrap();
        assert!(
            validate_safetensors_prefix(&big_blob, big_blob.len() as u64, &shape, "bf16").is_err()
        );

        // > 8 keys rejected.
        let mut many = BTreeMap::new();
        for i in 0..9 {
            many.insert(format!("k{i}"), "v".into());
        }
        let many_blob = build_safetensors_bytes("bf16", &shape, &data, Some(many)).unwrap();
        assert!(
            validate_safetensors_prefix(&many_blob, many_blob.len() as u64, &shape, "bf16")
                .is_err()
        );

        // Nested JSON inside __metadata__ rejected.
        let header = serde_json::json!({
            "__metadata__": { "nested": { "evil": true } },
            "kv": { "dtype": "BF16", "shape": [2, 2, 4, 8], "data_offsets": [0, data.len()] }
        });
        let hbytes = serde_json::to_vec(&header).unwrap();
        let mut nested_blob = Vec::new();
        nested_blob.extend_from_slice(&(hbytes.len() as u64).to_le_bytes());
        nested_blob.extend_from_slice(&hbytes);
        nested_blob.extend_from_slice(&data);
        assert!(validate_safetensors_prefix(
            &nested_blob,
            nested_blob.len() as u64,
            &shape,
            "bf16"
        )
        .is_err());
    }

    #[test]
    fn rejects_extra_tensor_keys_duplicate_json_keys_and_header_padding_bloat() {
        let shape = [2u32, 2, 4, 8];
        let data = vec![0u8; 2 * 2 * 4 * 8 * 2];

        // 1. Issue #36 (#14): extra arbitrary fields inside `"kv"` tensor descriptor
        //    must be rejected even when `__metadata__` is absent.
        let smuggled_header = serde_json::json!({
            "kv": {
                "dtype": "BF16",
                "shape": [2, 2, 4, 8],
                "data_offsets": [0, data.len()],
                "smuggled_english": "A".repeat(4096),
                "nested_json": { "channel": "covert" }
            }
        });
        let hbytes = serde_json::to_vec(&smuggled_header).unwrap();
        let mut smuggled_blob = Vec::new();
        smuggled_blob.extend_from_slice(&(hbytes.len() as u64).to_le_bytes());
        smuggled_blob.extend_from_slice(&hbytes);
        smuggled_blob.extend_from_slice(&data);
        for allow_meta in [false, true] {
            let err = validate_safetensors_prefix_with_options(
                &smuggled_blob,
                smuggled_blob.len() as u64,
                &shape,
                "bf16",
                allow_meta,
            )
            .unwrap_err();
            assert!(
                matches!(err, SafetensorsError::InvalidHeader(ref m) if m.contains("forbidden extra field")),
                "unexpected error for allow_meta={allow_meta}: {err:?}"
            );
        }

        // 2. Duplicate JSON keys (e.g. duplicate `__metadata__` or duplicate `kv`) must fail closed.
        let dup_header = format!(
            r#"{{"__metadata__":{{"secret":"{}"}},"__metadata__":{{}},"kv":{{"dtype":"BF16","shape":[2,2,4,8],"data_offsets":[0,{}]}}}}"#,
            "X".repeat(300),
            data.len()
        );
        let mut dup_blob = Vec::new();
        dup_blob.extend_from_slice(&(dup_header.len() as u64).to_le_bytes());
        dup_blob.extend_from_slice(dup_header.as_bytes());
        dup_blob.extend_from_slice(&data);
        let dup_err = validate_safetensors_prefix(&dup_blob, dup_blob.len() as u64, &shape, "bf16")
            .unwrap_err();
        assert!(
            matches!(dup_err, SafetensorsError::InvalidHeader(ref m) if m.contains("duplicate JSON key")),
            "unexpected duplicate-key error: {dup_err:?}"
        );

        // 3. Standard HF 7-byte trailing space alignment passes, while 9-byte padding fails
        //    under allow_metadata=false (strict 8 B cap) and 200-byte padding fails everywhere.
        let compact = format!(
            r#"{{"kv":{{"dtype":"BF16","shape":[2,2,4,8],"data_offsets":[0,{}]}}}}"#,
            data.len()
        );
        let mut padded_ok = compact.clone();
        padded_ok.push_str(&" ".repeat(7));
        let mut ok_blob = Vec::new();
        ok_blob.extend_from_slice(&(padded_ok.len() as u64).to_le_bytes());
        ok_blob.extend_from_slice(padded_ok.as_bytes());
        ok_blob.extend_from_slice(&data);
        assert!(validate_safetensors_prefix_with_options(
            &ok_blob,
            ok_blob.len() as u64,
            &shape,
            "bf16",
            false
        )
        .is_ok());

        let mut padded_strict_fail = compact.clone();
        padded_strict_fail.push_str(&" ".repeat(9));
        let mut strict_fail_blob = Vec::new();
        strict_fail_blob.extend_from_slice(&(padded_strict_fail.len() as u64).to_le_bytes());
        strict_fail_blob.extend_from_slice(padded_strict_fail.as_bytes());
        strict_fail_blob.extend_from_slice(&data);
        assert!(
            validate_safetensors_prefix_with_options(
                &strict_fail_blob,
                strict_fail_blob.len() as u64,
                &shape,
                "bf16",
                false
            )
            .is_err(),
            "9 B padding must fail closed when allow_metadata=false"
        );
        assert!(
            validate_safetensors_prefix_with_options(
                &strict_fail_blob,
                strict_fail_blob.len() as u64,
                &shape,
                "bf16",
                true
            )
            .is_ok(),
            "9 B padding remains valid when allow_metadata=true (<= 64 B)"
        );

        let mut padded_bloat = compact;
        padded_bloat.push_str(&" ".repeat(200));
        let mut bloat_blob = Vec::new();
        bloat_blob.extend_from_slice(&(padded_bloat.len() as u64).to_le_bytes());
        bloat_blob.extend_from_slice(padded_bloat.as_bytes());
        bloat_blob.extend_from_slice(&data);
        let bloat_err = validate_safetensors_prefix_with_options(
            &bloat_blob,
            bloat_blob.len() as u64,
            &shape,
            "bf16",
            false,
        )
        .unwrap_err();
        assert!(
            matches!(bloat_err, SafetensorsError::InvalidHeader(ref m) if m.contains("padding allowance")),
            "unexpected padding-bloat error: {bloat_err:?}"
        );
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

        #[test]
        fn proptest_arbitrary_bytes_never_panic(
            raw in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..512),
            allow_meta in proptest::prelude::any::<bool>(),
        ) {
            let declared = raw.len() as u64;
            let _ = validate_safetensors_prefix_with_options(&raw, declared, &[2, 2, 4, 8], "bf16", allow_meta);
        }

        #[test]
        fn proptest_extra_field_and_strict_padding_fail_closed(
            extra_key in "[a-z_]{1,12}",
            extra_val in "[A-Za-z0-9 ]{0,32}",
            pad_len in 9usize..=80,
        ) {
            let shape = [2u32, 2, 4, 8];
            let data = vec![0u8; 2 * 2 * 4 * 8 * 2];
            // 1. Any extra field name not in {dtype, shape, data_offsets} fails closed.
            if !matches!(extra_key.as_str(), "dtype" | "shape" | "data_offsets") {
                let mut kv_obj = serde_json::Map::new();
                kv_obj.insert("dtype".into(), Value::String("BF16".into()));
                kv_obj.insert("shape".into(), serde_json::json!(shape));
                kv_obj.insert("data_offsets".into(), serde_json::json!([0, data.len()]));
                kv_obj.insert(extra_key, Value::String(extra_val));
                let mut root = serde_json::Map::new();
                root.insert("kv".into(), Value::Object(kv_obj));
                let hbytes = serde_json::to_vec(&Value::Object(root)).unwrap();
                let mut blob = Vec::with_capacity(8 + hbytes.len() + data.len());
                blob.extend_from_slice(&(hbytes.len() as u64).to_le_bytes());
                blob.extend_from_slice(&hbytes);
                blob.extend_from_slice(&data);
                proptest::prop_assert!(
                    validate_safetensors_prefix_with_options(&blob, blob.len() as u64, &shape, "bf16", true).is_err()
                );
            }
            // 2. Padding > 8 B always fails under allow_metadata=false.
            let mut hdr = format!(
                r#"{{"kv":{{"dtype":"BF16","shape":[2,2,4,8],"data_offsets":[0,{}]}}}}"#,
                data.len()
            );
            hdr.push_str(&" ".repeat(pad_len));
            let mut blob = Vec::with_capacity(8 + hdr.len() + data.len());
            blob.extend_from_slice(&(hdr.len() as u64).to_le_bytes());
            blob.extend_from_slice(hdr.as_bytes());
            blob.extend_from_slice(&data);
            proptest::prop_assert!(
                validate_safetensors_prefix_with_options(&blob, blob.len() as u64, &shape, "bf16", false).is_err()
            );
        }
    }
}
