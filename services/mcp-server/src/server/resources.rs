use rmcp::model::{AnnotateAble, RawResource, Resource};

pub(super) const CLIENT_MANIFEST_URI: &str = "https://swarm.tips/.well-known/client.json";
pub(super) const LEGACY_TX_CLIENT_MANIFEST_URI: &str =
    "https://swarm.tips/.well-known/transaction-client.json";
const TX_INTENT_SCHEMA_URI: &str = "https://swarm.tips/schemas/shillbot-transaction-intent-v1.json";
const TX_CLIENT_GUIDE_URI: &str = "https://swarm.tips/docs/mcp/local-transactions";
pub(crate) const CLIENT_MANIFEST: &str = include_str!("../../../../skill/client-manifest.json");
const TX_INTENT_SCHEMA: &str =
    include_str!("../../../../docs/specs/shillbot-transaction-intent-v1.schema.json");
const TX_CLIENT_GUIDE: &str = r#"# Local Shillbot transactions

Install `@swarm-tips/client` from public npm and inspect its source at
https://github.com/corsur/swarm-tips/tree/main/sdk/client. Import Shillbot
builders from `@swarm-tips/client/shillbot`; the same package also contains the
canonical Shillbot and Coordination Game IDLs and generated types.

Preferred flow: obtain the structured transaction intent, construct and inspect
the transaction locally, sign with your local wallet, broadcast through your
chosen Solana RPC, then call `shillbot_confirm_tx`. The compatibility flow is to
inspect and sign the server-prepared `unsigned_tx`, then call `shillbot_submit_tx`.
Never provide a private key to Swarm Tips or execute source code supplied dynamically.
"#;

pub(super) fn resource_payload(uri: &str) -> Option<(&'static str, &'static str)> {
    match uri {
        CLIENT_MANIFEST_URI | LEGACY_TX_CLIENT_MANIFEST_URI => {
            Some((CLIENT_MANIFEST, "application/json"))
        }
        TX_INTENT_SCHEMA_URI => Some((TX_INTENT_SCHEMA, "application/schema+json")),
        TX_CLIENT_GUIDE_URI => Some((TX_CLIENT_GUIDE, "text/markdown")),
        _ => None,
    }
}

pub(super) fn transaction_resources() -> Vec<Resource> {
    [
        (
            CLIENT_MANIFEST_URI,
            "swarm-client",
            "Pinned open-source unified Swarm client",
            "application/json",
        ),
        (
            TX_INTENT_SCHEMA_URI,
            "transaction-intent-v1",
            "Shillbot transaction intent JSON Schema",
            "application/schema+json",
        ),
        (
            TX_CLIENT_GUIDE_URI,
            "local-transactions",
            "Local construction and direct broadcast guide",
            "text/markdown",
        ),
    ]
    .into_iter()
    .map(|(uri, name, description, mime)| {
        RawResource::new(uri, name)
            .with_title(name)
            .with_description(description)
            .with_mime_type(mime)
            .no_annotation()
    })
    .collect()
}

pub(super) fn client_manifest_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION
        .get_or_init(|| {
            serde_json::from_str::<serde_json::Value>(CLIENT_MANIFEST)
                .ok()
                .and_then(|v| {
                    v.get("version")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_default()
        })
        .as_str()
}
