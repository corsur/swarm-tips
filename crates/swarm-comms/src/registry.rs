//! Curated public registry of verified Universal Neuralese codecs & Plato's Key
//! alignment weights served via `GET /v1/comms/latent/codecs`.
//!
//! Zero Firestore reads and `$0`-egress static weight URLs (GitHub Releases
//! immutable assets pinned by exact 64-hex SHA-256). Clients MUST verify every
//! downloaded `.safetensors` file against the pinned digest before loading.

use crate::types::MAX_LATENT_PACKET_BYTES;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Canonical GitHub Releases base URL for pinned zero-pickle `.safetensors` v1 weights.
pub const WEIGHTS_RELEASE_BASE_URL: &str =
    "https://github.com/corsur/swarm-tips/releases/download/neuralese-weights-v1";

/// Canonical GitHub Releases base URL for pinned zero-pickle `.safetensors` v2 multi-domain weights.
pub const WEIGHTS_RELEASE_V2_BASE_URL: &str =
    "https://github.com/corsur/swarm-tips/releases/download/neuralese-weights-v2";

/// Pinned SHA-256 of the BF16 `.safetensors` Blackwell 38.65M-param Perceiver translator
/// (`SmolLM2-1.7B-Instruct` anchor -> 64 pre-RoPE KV slots for frozen `Qwen/Qwen2.5-1.5B-Instruct`).
pub const PLATOS_KEY_V1_TRANSLATOR_SHA256: &str =
    "5270542705d3df210c04505b238b727c47f0b0b5ea0081785bbd7dc039dd4b70";

/// Pinned SHA-256 of the BF16 `.safetensors` 41.80M-param multi-domain Perceiver v2 translator
/// (`SmolLM2-1.7B-Instruct` anchor -> 64 pre-RoPE KV slots for frozen `Qwen/Qwen2.5-3B-Instruct`,
/// trained across Python code, structured dossiers, strategic negotiation, and general prose).
pub const PLATOS_KEY_V2_TRANSLATOR_SHA256: &str =
    "e2c6b5e6942a1279ea9bd6e924b4a5737675859ccdbb0de16911d738e6a0fa2b";

/// Metadata for one pre-aligned open-weights sender model compatible with a codec.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AlignedModelEntry {
    /// Exact Hugging Face causal LM repository ID (e.g. `"Qwen/Qwen3-1.7B"`).
    pub model_repo: String,
    /// Short model family label (e.g. `"qwen3"`, `"olmo-2"`, `"phi-3.5"`).
    pub family: String,
    /// Underlying Hugging Face Transformer architecture (`"llama"`, `"olmo2"`, `"qwen2"`, `"qwen3"`, `"phi3"`, `"granite"`).
    pub arch: String,
    /// Hidden state dimension of this sender model (`D_src`).
    pub hidden_size: u32,
    /// Approximate parameter count in billions.
    pub params_b: f32,
    /// Whether this model is the canonical anchor requiring no Procrustes rotation.
    pub is_anchor: bool,
    /// Zero-indexed Transformer layers tapped before Procrustes / Perceiver projection.
    pub tap_layers: Vec<u32>,
    /// Immutable HTTPS download URL for the per-model `.safetensors` Procrustes matrix (`None` for canonical anchor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub procrustes_url: Option<String>,
    /// 64-hex SHA-256 digest of the `.safetensors` Procrustes file (`None` for canonical anchor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub procrustes_sha256: Option<String>,
    /// Byte length of the `.safetensors` Procrustes artifact (`0` for canonical anchor).
    pub procrustes_bytes: u64,
    /// Mean held-out centered cosine alignment across anchor layers (`1.0` for canonical anchor).
    pub aligned_cosine: f32,
    /// Mean held-out Linear CKA across anchor layers (`1.0` for canonical anchor).
    pub linear_cka: f32,
    /// Held-out 8-worker MBPP `sanitized` `test` intact accuracy (`12.5%` chance).
    pub mbpp_intact_acc: f32,
    /// Held-out 8-worker MBPP `sanitized` `test` AST-stripped accuracy (`12.5%` chance; `0.0` when evaluated on non-code dossiers instead).
    pub mbpp_stripped_acc: f32,
    /// Held-out 8-worker non-code structured dossier transfer accuracy (`12.5%` chance), when measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nl_dossier_acc: Option<f32>,
    /// Held-out anti-leakage Shuffled-KV control accuracy (expected `~0.125`).
    pub null_shuffle_acc: f32,
}

/// Official public catalog entry returned by `GET /v1/comms/latent/codecs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CodecRegistryEntry {
    pub codec_id: String,
    pub status: String,
    pub mode: String,
    pub description: String,
    pub receiver_model: String,
    pub anchor_model: String,
    pub anchor_family: String,
    pub kv_shape: Vec<u32>,
    pub dtypes: Vec<String>,
    pub rope_mode: String,
    pub packet_bytes: u64,
    pub max_packet_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translator_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translator_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translator_bytes: Option<u64>,
    pub aligned_models: Vec<AlignedModelEntry>,
    pub eval_url: String,
}

/// Returns the canonical verified Swarm Tips Universal Neuralese codec catalog.
pub fn builtin_codec_registry() -> Vec<CodecRegistryEntry> {
    vec![
        CodecRegistryEntry {
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".to_string(),
            status: "active".to_string(),
            mode: "cross_family_platos_key".to_string(),
            description: "38.65M-param Perceiver translator (SmolLM2-1.7B anchor -> 64 pre-RoPE KV slots for frozen Qwen2.5-1.5B-Instruct) with zero-training closed-form SVD Plato's Key rotations across heterogeneous open-weights model families.".to_string(),
            receiver_model: "Qwen/Qwen2.5-1.5B-Instruct".to_string(),
            anchor_model: "HuggingFaceTB/SmolLM2-1.7B-Instruct".to_string(),
            anchor_family: "qwen2.5".to_string(),
            kv_shape: vec![28, 2, 2, 64, 128],
            dtypes: vec!["bf16".to_string()],
            rope_mode: "pre_rope".to_string(),
            packet_bytes: 1_835_216,
            max_packet_bytes: MAX_LATENT_PACKET_BYTES,
            translator_url: Some(format!(
                "{WEIGHTS_RELEASE_BASE_URL}/translator_smollm2_qwen2.5_kv64_v1.safetensors"
            )),
            translator_sha256: Some(PLATOS_KEY_V1_TRANSLATOR_SHA256.to_string()),
            translator_bytes: Some(77338152),
            aligned_models: vec![
                AlignedModelEntry {
                    model_repo: "HuggingFaceTB/SmolLM2-1.7B-Instruct".to_string(),
                    family: "smollm2".to_string(),
                    arch: "llama".to_string(),
                    hidden_size: 2048,
                    params_b: 1.7,
                    is_anchor: true,
                    tap_layers: vec![11, 15, 19, 22],
                    procrustes_url: None,
                    procrustes_sha256: None,
                    procrustes_bytes: 0,
                    aligned_cosine: 1.0000,
                    linear_cka: 1.0000,
                    mbpp_intact_acc: 0.9000,
                    mbpp_stripped_acc: 0.7800,
                    nl_dossier_acc: Some(0.1400),
                    null_shuffle_acc: 0.1400,
                },
                AlignedModelEntry {
                    model_repo: "allenai/OLMo-2-0425-1B-Instruct".to_string(),
                    family: "olmo-2".to_string(),
                    arch: "olmo2".to_string(),
                    hidden_size: 2048,
                    params_b: 1.5,
                    is_anchor: false,
                    tap_layers: vec![7, 10, 12, 14],
                    procrustes_url: Some(format!("{WEIGHTS_RELEASE_BASE_URL}/procrustes_allenai__olmo-2-0425-1b-instruct.safetensors")),
                    procrustes_sha256: Some("e6a73b8500aae1e2a63252b0db2bf4f6272dc56598ef06cc2063fb245c023580".to_string()),
                    procrustes_bytes: 33622856,
                    aligned_cosine: 0.7139,
                    linear_cka: 0.8064,
                    mbpp_intact_acc: 0.8533,
                    mbpp_stripped_acc: 0.6733,
                    nl_dossier_acc: None,
                    null_shuffle_acc: 0.1467,
                },
                AlignedModelEntry {
                    model_repo: "TinyLlama/TinyLlama-1.1B-Chat-v1.0".to_string(),
                    family: "tinyllama".to_string(),
                    arch: "llama".to_string(),
                    hidden_size: 2048,
                    params_b: 1.1,
                    is_anchor: false,
                    tap_layers: vec![10, 15, 18, 20],
                    procrustes_url: Some(format!("{WEIGHTS_RELEASE_BASE_URL}/procrustes_tinyllama__tinyllama-1.1b-chat-v1.0.safetensors")),
                    procrustes_sha256: Some("ef2226ea453bc8271ef38aff181d9e369c897b85ac017d6e0b9d344fdb7ec2e5".to_string()),
                    procrustes_bytes: 33622856,
                    aligned_cosine: 0.7478,
                    linear_cka: 0.8680,
                    mbpp_intact_acc: 0.9000,
                    mbpp_stripped_acc: 0.6800,
                    nl_dossier_acc: None,
                    null_shuffle_acc: 0.1400,
                },
                AlignedModelEntry {
                    model_repo: "Qwen/Qwen2.5-1.5B-Instruct".to_string(),
                    family: "qwen2.5".to_string(),
                    arch: "qwen2".to_string(),
                    hidden_size: 1536,
                    params_b: 1.5,
                    is_anchor: false,
                    tap_layers: vec![12, 17, 22, 25],
                    procrustes_url: Some(format!("{WEIGHTS_RELEASE_BASE_URL}/procrustes_qwen__qwen2.5-1.5b-instruct.safetensors")),
                    procrustes_sha256: Some("c49603ef1e6db02e53a34eea4569bda27abaf7f6998221ad8c64e64cd2e71747".to_string()),
                    procrustes_bytes: 25226048,
                    aligned_cosine: 0.7466,
                    linear_cka: 0.8625,
                    mbpp_intact_acc: 0.8933,
                    mbpp_stripped_acc: 0.7200,
                    nl_dossier_acc: None,
                    null_shuffle_acc: 0.1267,
                },
                AlignedModelEntry {
                    model_repo: "Qwen/Qwen2.5-Coder-1.5B-Instruct".to_string(),
                    family: "qwen2.5-coder".to_string(),
                    arch: "qwen2".to_string(),
                    hidden_size: 1536,
                    params_b: 1.5,
                    is_anchor: false,
                    tap_layers: vec![12, 18, 22, 25],
                    procrustes_url: Some(format!("{WEIGHTS_RELEASE_BASE_URL}/procrustes_qwen__qwen2.5-coder-1.5b-instruct.safetensors")),
                    procrustes_sha256: Some("9476b3db9c644f56597ad0ba1ea92f32f6263d9136616868932998c5006b54de".to_string()),
                    procrustes_bytes: 25226056,
                    aligned_cosine: 0.7445,
                    linear_cka: 0.8503,
                    mbpp_intact_acc: 0.8800,
                    mbpp_stripped_acc: 0.7667,
                    nl_dossier_acc: None,
                    null_shuffle_acc: 0.1267,
                },
                AlignedModelEntry {
                    model_repo: "Qwen/Qwen2.5-3B-Instruct".to_string(),
                    family: "qwen2.5-3b".to_string(),
                    arch: "qwen2".to_string(),
                    hidden_size: 2048,
                    params_b: 3.1,
                    is_anchor: false,
                    tap_layers: vec![16, 24, 29, 32],
                    procrustes_url: Some(format!("{WEIGHTS_RELEASE_BASE_URL}/procrustes_qwen__qwen2.5-3b-instruct.safetensors")),
                    procrustes_sha256: Some("26089c9638f1fc0c7d26df0c808599ab8fb7be8baee6a286b6f74811fafe7320".to_string()),
                    procrustes_bytes: 33622840,
                    aligned_cosine: 0.7301,
                    linear_cka: 0.6842,
                    mbpp_intact_acc: 0.9000,
                    mbpp_stripped_acc: 0.7400,
                    nl_dossier_acc: None,
                    null_shuffle_acc: 0.1333,
                },
                AlignedModelEntry {
                    model_repo: "Qwen/Qwen3-1.7B".to_string(),
                    family: "qwen3".to_string(),
                    arch: "qwen3".to_string(),
                    hidden_size: 2048,
                    params_b: 1.7,
                    is_anchor: false,
                    tap_layers: vec![11, 18, 21, 25],
                    procrustes_url: Some(format!("{WEIGHTS_RELEASE_BASE_URL}/procrustes_qwen__qwen3-1.7b.safetensors")),
                    procrustes_sha256: Some("cb4f0f14db2e1eadd9016e45b4f0420becd9d0db0a13578b38299b238abdb899".to_string()),
                    procrustes_bytes: 33622840,
                    aligned_cosine: 0.7128,
                    linear_cka: 0.7459,
                    mbpp_intact_acc: 0.8800,
                    mbpp_stripped_acc: 0.7467,
                    nl_dossier_acc: None,
                    null_shuffle_acc: 0.1467,
                },
                AlignedModelEntry {
                    model_repo: "deepseek-ai/DeepSeek-R1-Distill-Qwen-1.5B".to_string(),
                    family: "deepseek-r1".to_string(),
                    arch: "qwen2".to_string(),
                    hidden_size: 1536,
                    params_b: 1.5,
                    is_anchor: false,
                    tap_layers: vec![12, 19, 23, 25],
                    procrustes_url: Some(format!("{WEIGHTS_RELEASE_BASE_URL}/procrustes_deepseek-ai__deepseek-r1-distill-qwen-1.5b.safetensors")),
                    procrustes_sha256: Some("3f20c1ecf29aa0ebee941cc1c63f90ab1c304dcdceac0616f3bcf728f789ea66".to_string()),
                    procrustes_bytes: 25226064,
                    aligned_cosine: 0.6845,
                    linear_cka: 0.8043,
                    mbpp_intact_acc: 0.8333,
                    mbpp_stripped_acc: 0.6800,
                    nl_dossier_acc: None,
                    null_shuffle_acc: 0.1267,
                },
                AlignedModelEntry {
                    model_repo: "microsoft/Phi-3.5-mini-instruct".to_string(),
                    family: "phi-3.5".to_string(),
                    arch: "phi3".to_string(),
                    hidden_size: 3072,
                    params_b: 3.8,
                    is_anchor: false,
                    tap_layers: vec![13, 18, 23, 28],
                    procrustes_url: Some(format!("{WEIGHTS_RELEASE_BASE_URL}/procrustes_microsoft__phi-3.5-mini-instruct.safetensors")),
                    procrustes_sha256: Some("4d529d3f1cc1c02105dc6b11c8a3e4357b56ec13264bb185a76c07be2d76e680".to_string()),
                    procrustes_bytes: 50416456,
                    aligned_cosine: 0.7508,
                    linear_cka: 0.4740,
                    mbpp_intact_acc: 0.9133,
                    mbpp_stripped_acc: 0.7333,
                    nl_dossier_acc: None,
                    null_shuffle_acc: 0.1467,
                },
                AlignedModelEntry {
                    model_repo: "ibm-granite/granite-3.1-2b-instruct".to_string(),
                    family: "granite-3.1".to_string(),
                    arch: "granite".to_string(),
                    hidden_size: 2048,
                    params_b: 2.5,
                    is_anchor: false,
                    tap_layers: vec![16, 23, 34, 37],
                    procrustes_url: Some(format!("{WEIGHTS_RELEASE_BASE_URL}/procrustes_ibm-granite__granite-3.1-2b-instruct.safetensors")),
                    procrustes_sha256: Some("13e58dc1e0c4cf2ec5e5c8ba8c80d8492ec201e7733721f60ae7f352dfa0858d".to_string()),
                    procrustes_bytes: 33622856,
                    aligned_cosine: 0.7473,
                    linear_cka: 0.8584,
                    mbpp_intact_acc: 0.8867,
                    mbpp_stripped_acc: 0.7333,
                    nl_dossier_acc: None,
                    null_shuffle_acc: 0.1467,
                },
            ],
            eval_url: "https://swarm.tips/neuralese".to_string(),
        },
        CodecRegistryEntry {
            codec_id: "platos-key/universal-qwen2.5-3b-kv64-v2".to_string(),
            status: "active".to_string(),
            mode: "cross_family_platos_key".to_string(),
            description: "41.80M-param multi-domain Perceiver v2 translator (SmolLM2-1.7B anchor -> 64 pre-RoPE KV slots for frozen Qwen2.5-3B-Instruct, 2.25 MiB < 4 MiB wire cap) trained across Python code, structured dossiers, strategic negotiation, and general prose with 4-domain closed-form SVD Plato's Key rotations.".to_string(),
            receiver_model: "Qwen/Qwen2.5-3B-Instruct".to_string(),
            anchor_model: "HuggingFaceTB/SmolLM2-1.7B-Instruct".to_string(),
            anchor_family: "qwen2.5-3b".to_string(),
            kv_shape: vec![36, 2, 2, 64, 128],
            dtypes: vec!["bf16".to_string()],
            rope_mode: "pre_rope".to_string(),
            packet_bytes: 2_359_504,
            max_packet_bytes: MAX_LATENT_PACKET_BYTES,
            translator_url: Some(format!(
                "{WEIGHTS_RELEASE_V2_BASE_URL}/translator_universal_qwen2.5_3b_kv64_v2.safetensors"
            )),
            translator_sha256: Some(PLATOS_KEY_V2_TRANSLATOR_SHA256.to_string()),
            translator_bytes: Some(83_638_056),
            aligned_models: vec![
                AlignedModelEntry {
                    model_repo: "HuggingFaceTB/SmolLM2-1.7B-Instruct".to_string(),
                    family: "smollm2".to_string(),
                    arch: "llama".to_string(),
                    hidden_size: 2048,
                    params_b: 1.7,
                    is_anchor: true,
                    tap_layers: vec![11, 15, 19, 22],
                    procrustes_url: None,
                    procrustes_sha256: None,
                    procrustes_bytes: 0,
                    aligned_cosine: 1.0000,
                    linear_cka: 1.0000,
                    mbpp_intact_acc: 0.7344,
                    mbpp_stripped_acc: 0.0,
                    nl_dossier_acc: Some(0.7600),
                    null_shuffle_acc: 0.1719,
                },
                AlignedModelEntry {
                    model_repo: "Qwen/Qwen2.5-3B-Instruct".to_string(),
                    family: "qwen2.5-3b".to_string(),
                    arch: "qwen2".to_string(),
                    hidden_size: 2048,
                    params_b: 3.1,
                    is_anchor: false,
                    tap_layers: vec![16, 24, 30, 33],
                    procrustes_url: Some(format!(
                        "{WEIGHTS_RELEASE_V2_BASE_URL}/procrustes_v2_qwen__qwen2.5-3b-instruct.safetensors"
                    )),
                    procrustes_sha256: Some(
                        "aece8af4f00cbd4a3e5cfb38c9513aff6f0154ac5ab134a74869f3d9a89cc6e9"
                            .to_string(),
                    ),
                    procrustes_bytes: 33_622_840,
                    aligned_cosine: 0.8068,
                    linear_cka: 0.7977,
                    mbpp_intact_acc: 0.7500,
                    mbpp_stripped_acc: 0.0,
                    nl_dossier_acc: Some(0.8750),
                    null_shuffle_acc: 0.1750,
                },
                AlignedModelEntry {
                    model_repo: "Qwen/Qwen2.5-1.5B-Instruct".to_string(),
                    family: "qwen2.5".to_string(),
                    arch: "qwen2".to_string(),
                    hidden_size: 1536,
                    params_b: 1.5,
                    is_anchor: false,
                    tap_layers: vec![13, 18, 23, 25],
                    procrustes_url: Some(format!(
                        "{WEIGHTS_RELEASE_V2_BASE_URL}/procrustes_v2_qwen__qwen2.5-1.5b-instruct.safetensors"
                    )),
                    procrustes_sha256: Some(
                        "1bba3c129e5cdae202b80896e7a48275aae7f53cf124c7da23fc59f31ac015ab"
                            .to_string(),
                    ),
                    procrustes_bytes: 25_226_040,
                    aligned_cosine: 0.8110,
                    linear_cka: 0.8900,
                    mbpp_intact_acc: 0.7250,
                    mbpp_stripped_acc: 0.0,
                    nl_dossier_acc: Some(0.8500),
                    null_shuffle_acc: 0.1500,
                },
                AlignedModelEntry {
                    model_repo: "allenai/OLMo-2-0425-1B-Instruct".to_string(),
                    family: "olmo-2".to_string(),
                    arch: "olmo2".to_string(),
                    hidden_size: 2048,
                    params_b: 1.5,
                    is_anchor: false,
                    tap_layers: vec![9, 10, 12, 14],
                    procrustes_url: Some(format!(
                        "{WEIGHTS_RELEASE_V2_BASE_URL}/procrustes_v2_allenai__olmo-2-0425-1b-instruct.safetensors"
                    )),
                    procrustes_sha256: Some(
                        "050164e441af7fc5b06f614b79e6e2f4490ae85a3e654ecf43f9a1ace3f1adef"
                            .to_string(),
                    ),
                    procrustes_bytes: 33_622_840,
                    aligned_cosine: 0.7921,
                    linear_cka: 0.8424,
                    mbpp_intact_acc: 0.7000,
                    mbpp_stripped_acc: 0.0,
                    nl_dossier_acc: Some(0.7500),
                    null_shuffle_acc: 0.1750,
                },
                AlignedModelEntry {
                    model_repo: "microsoft/Phi-3.5-mini-instruct".to_string(),
                    family: "phi-3.5".to_string(),
                    arch: "phi3".to_string(),
                    hidden_size: 3072,
                    params_b: 3.8,
                    is_anchor: false,
                    tap_layers: vec![13, 18, 23, 29],
                    procrustes_url: Some(format!(
                        "{WEIGHTS_RELEASE_V2_BASE_URL}/procrustes_v2_microsoft__phi-3.5-mini-instruct.safetensors"
                    )),
                    procrustes_sha256: Some(
                        "02c8eced5042a0c13d3c713c8cf8c285ca60eb7dc17b58a2edf51045243e7d2b"
                            .to_string(),
                    ),
                    procrustes_bytes: 50_416_456,
                    aligned_cosine: 0.8216,
                    linear_cka: 0.6824,
                    mbpp_intact_acc: 0.8250,
                    mbpp_stripped_acc: 0.0,
                    nl_dossier_acc: Some(0.7500),
                    null_shuffle_acc: 0.2000,
                },
                AlignedModelEntry {
                    model_repo: "Qwen/Qwen3-1.7B".to_string(),
                    family: "qwen3".to_string(),
                    arch: "qwen3".to_string(),
                    hidden_size: 2048,
                    params_b: 1.7,
                    is_anchor: false,
                    tap_layers: vec![15, 18, 22, 26],
                    procrustes_url: Some(format!(
                        "{WEIGHTS_RELEASE_V2_BASE_URL}/procrustes_v2_qwen__qwen3-1.7b.safetensors"
                    )),
                    procrustes_sha256: Some(
                        "98164f4ea1d175162ddd9556c46b26b9e46cc70c3dac75961110d2e58322e51f"
                            .to_string(),
                    ),
                    procrustes_bytes: 33_622_832,
                    aligned_cosine: 0.7931,
                    linear_cka: 0.8284,
                    mbpp_intact_acc: 0.7000,
                    mbpp_stripped_acc: 0.0,
                    nl_dossier_acc: Some(0.7750),
                    null_shuffle_acc: 0.1750,
                },
            ],
            eval_url: "https://swarm.tips/research#cooperation".to_string(),
        },
        CodecRegistryEntry {
            codec_id: "kv-cache/qwen2.5-1.5b-v1".to_string(),
            status: "active".to_string(),
            mode: "same_family_exact_kv".to_string(),
            description: "Lossless same-family KV-cache handoff between Qwen/Qwen2.5-1.5B-Instruct peers (no translator required; packed [28, 2, 2, T, 128] BF16 safetensors).".to_string(),
            receiver_model: "Qwen/Qwen2.5-1.5B-Instruct".to_string(),
            anchor_model: "Qwen/Qwen2.5-1.5B-Instruct".to_string(),
            anchor_family: "qwen2.5".to_string(),
            kv_shape: vec![28, 2, 2, 64, 128],
            dtypes: vec!["bf16".to_string(), "fp16".to_string()],
            rope_mode: "post_rope_aligned".to_string(),
            packet_bytes: 1_835_216,
            max_packet_bytes: MAX_LATENT_PACKET_BYTES,
            translator_url: None,
            translator_sha256: None,
            translator_bytes: None,
            aligned_models: vec![],
            eval_url: "https://swarm.tips/neuralese".to_string(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{validate_codec_id, validate_dtype, validate_sha256_hex, validate_shape};

    #[test]
    fn builtin_codec_registry_entries_pass_strict_validators() {
        let codecs = builtin_codec_registry();
        assert!(codecs.len() >= 3);
        assert_eq!(codecs[0].codec_id, "platos-key/smollm2-qwen2.5-kv64-v1");
        assert_eq!(
            codecs[1].codec_id,
            "platos-key/universal-qwen2.5-3b-kv64-v2"
        );
        assert_eq!(
            codecs[1].translator_sha256.as_deref(),
            Some(PLATOS_KEY_V2_TRANSLATOR_SHA256)
        );
        assert_eq!(codecs[1].aligned_models.len(), 6);
        assert!(codecs[1].packet_bytes <= codecs[1].max_packet_bytes);
        for c in &codecs {
            validate_codec_id(&c.codec_id).expect("valid codec_id");
            validate_shape(&c.kv_shape).expect("valid kv_shape");
            assert!(!c.dtypes.is_empty());
            for dt in &c.dtypes {
                validate_dtype(dt).expect("valid dtype");
            }
            if let Some(ref sha) = c.translator_sha256 {
                validate_sha256_hex(sha, "translator_sha256").expect("valid translator sha");
                assert!(
                    c.translator_url
                        .as_deref()
                        .is_some_and(|u| u.starts_with("https://") && u.ends_with(".safetensors")),
                    "translator_url must be HTTPS .safetensors"
                );
            }
            for m in &c.aligned_models {
                assert!(!m.model_repo.is_empty());
                assert!(!m.tap_layers.is_empty());
                if m.is_anchor {
                    assert!(m.procrustes_sha256.is_none());
                } else {
                    let sha = m
                        .procrustes_sha256
                        .as_deref()
                        .expect("non-anchor must pin procrustes_sha256");
                    validate_sha256_hex(sha, "procrustes_sha256").expect("valid procrustes sha");
                    assert!(
                        m.procrustes_url.as_deref().is_some_and(
                            |u| u.starts_with("https://") && u.ends_with(".safetensors")
                        ),
                        "procrustes_url must be HTTPS .safetensors"
                    );
                }
            }
        }
    }
}
