//! Public reputation lookup: validate before I/O and distinguish absent records
//! from unavailable storage or chain reads.
use axum::{http::StatusCode, response::IntoResponse, Json};
use firestore::FirestoreDb;
use std::{collections::HashMap, sync::Arc};

pub(crate) fn wallet_address(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    let native = if raw.contains(':') {
        let account = chain_core::AccountId::parse(raw)
            .map_err(|_| "Enter a valid Solana or EVM wallet address")?;
        let evm = account.chain().namespace() == chain_core::Namespace::Eip155;
        let is_hex_prefixed =
            account.address().starts_with("0x") || account.address().starts_with("0X");
        if evm != is_hex_prefixed {
            return Err("Wallet address does not match its chain family");
        }
        account.address().to_owned()
    } else {
        raw.to_owned()
    };
    if native.starts_with("0x") || native.starts_with("0X") {
        let lower = native.to_ascii_lowercase();
        crate::xchain::evm_account_id(&lower).map_err(|_| "Enter a valid EVM wallet address")?;
        return Ok(lower);
    }
    native
        .parse::<solana_sdk::pubkey::Pubkey>()
        .map_err(|_| "Enter a valid Solana or EVM wallet address")?;
    Ok(native)
}

#[cfg(test)]
fn network(raw: Option<&String>) -> Result<&str, &'static str> {
    match raw.map(String::as_str) {
        None | Some("mainnet") => Ok("mainnet"),
        Some("devnet") => Ok("devnet"),
        _ => Err("network must be mainnet or devnet"),
    }
}

const CACHE_CONTROL_PUBLIC: &str = "public, max-age=30, stale-while-revalidate=120";

fn response(status: StatusCode, body: serde_json::Value) -> axum::response::Response {
    if status == StatusCode::OK {
        (
            status,
            [
                ("Access-Control-Allow-Origin", "*"),
                ("Cache-Control", CACHE_CONTROL_PUBLIC),
            ],
            Json(body),
        )
            .into_response()
    } else {
        (status, [("Access-Control-Allow-Origin", "*")], Json(body)).into_response()
    }
}

fn build_reputation_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(3))
        .timeout(std::time::Duration::from_secs(6))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

pub fn handler(
    db: Arc<FirestoreDb>,
    mainnet: Option<String>,
    devnet: String,
) -> axum::routing::MethodRouter {
    let client = build_reputation_http_client();
    axum::routing::get(
        move |axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| {
            let db = Arc::clone(&db);
            let client = client.clone();
            let mainnet = mainnet.clone();
            let devnet = devnet.clone();
            async move {
                let wallet =
                    match wallet_address(query.get("wallet").map(String::as_str).unwrap_or("")) {
                        Ok(wallet) => wallet,
                        Err(error) => {
                            return response(
                                StatusCode::BAD_REQUEST,
                                serde_json::json!({"error":error}),
                            )
                        }
                    };
                let rpc = match query.get("network").map(String::as_str) {
                    None | Some("") => match mainnet.as_deref() {
                        Some(url) if !url.is_empty() => url,
                        _ => &devnet,
                    },
                    Some("mainnet") => match mainnet.as_deref() {
                        Some(url) if !url.is_empty() => url,
                        _ => {
                            return response(
                                StatusCode::BAD_REQUEST,
                                serde_json::json!({
                                    "error": "INVALID_NETWORK",
                                    "message": "Mainnet RPC is disabled in staging",
                                    "retryable": false,
                                }),
                            )
                        }
                    },
                    Some("devnet") => &devnet,
                    Some(_) => {
                        return response(
                            StatusCode::BAD_REQUEST,
                            serde_json::json!({"error": "network must be mainnet or devnet"}),
                        )
                    }
                };
                let web_fut = async {
                    if wallet.starts_with("0x") {
                        Ok((None, 0))
                    } else {
                        crate::web_position::try_agent_web_position(&client, rpc, &wallet).await
                    }
                };
                let rep_fut = crate::reputation::try_get_agent_reputation(&db, &wallet);
                let (web_res, rep_res) = tokio::join!(web_fut, rep_fut);
                let result = (|| -> anyhow::Result<serde_json::Value> {
                    let (web_position, extensions_received) = web_res?;
                    let eigentrust = rep_res?;
                    Ok(serde_json::json!({
                        "wallet": wallet,
                        "web_position": web_position,
                        "extensions_received": extensions_received,
                        "has_standing": web_position.is_some_and(|p| p.is_finite() && p > 1e-12) && extensions_received >= 1,
                        "eigentrust": eigentrust,
                    }))
                })();
                match result {
                    Ok(body) => response(StatusCode::OK, body),
                    Err(error) => {
                        tracing::warn!(%error,"reputation lookup unavailable");
                        response(
                            StatusCode::SERVICE_UNAVAILABLE,
                            serde_json::json!({"error":"Reputation is temporarily unavailable. Please retry."}),
                        )
                    }
                }
            }
        },
    )
}

fn solana_pubkey_param(raw: Option<&String>, name: &str) -> Result<Option<String>, String> {
    let Some(val) = raw.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    val.parse::<solana_sdk::pubkey::Pubkey>()
        .map_err(|_| format!("{name} must be a valid Solana base58 pubkey"))?;
    Ok(Some(val.to_owned()))
}

#[derive(Debug, PartialEq, Eq)]
struct ExtensionsQuery {
    extender: Option<String>,
    recipient: Option<String>,
    network: &'static str,
}

fn parse_extensions_query(query: &HashMap<String, String>) -> Result<ExtensionsQuery, String> {
    const ACCEPTED: [&str; 3] = ["extender", "recipient", "network"];
    if let Some(bad) = query.keys().find(|k| !ACCEPTED.contains(&k.as_str())) {
        return Err(format!(
            "unknown parameter '{bad}' — accepted: {}",
            ACCEPTED.join(", ")
        ));
    }
    let extender = solana_pubkey_param(query.get("extender"), "extender")?;
    let recipient = solana_pubkey_param(query.get("recipient"), "recipient")?;
    let network = match query.get("network").map(String::as_str) {
        None | Some("") | Some("mainnet") => "mainnet",
        Some("devnet") => "devnet",
        Some(_) => return Err("network must be mainnet or devnet".to_owned()),
    };
    Ok(ExtensionsQuery {
        extender,
        recipient,
        network,
    })
}

/// Public read-only REST handler for `GET /v1/extensions`, reusing the exact
/// `web_position::read_cached_extensions` singleflight cache as `list_extensions`.
pub fn extensions_handler(mainnet: Option<String>, devnet: String) -> axum::routing::MethodRouter {
    let client = build_reputation_http_client();
    axum::routing::get(
        move |axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| {
            let client = client.clone();
            let mainnet = mainnet.clone();
            let devnet = devnet.clone();
            async move {
                let parsed = match parse_extensions_query(&query) {
                    Ok(q) => q,
                    Err(msg) => {
                        return response(
                            StatusCode::BAD_REQUEST,
                            serde_json::json!({
                                "error": "invalid_request",
                                "message": msg,
                                "retryable": false,
                            }),
                        );
                    }
                };
                let explicit_mainnet =
                    matches!(query.get("network").map(String::as_str), Some("mainnet"));
                let rpc = if parsed.network == "devnet" {
                    &devnet
                } else if let Some(url) = mainnet.as_deref().filter(|u| !u.is_empty()) {
                    url
                } else if explicit_mainnet {
                    return response(
                        StatusCode::BAD_REQUEST,
                        serde_json::json!({
                            "error": "INVALID_NETWORK",
                            "message": "Mainnet RPC is disabled in staging",
                            "retryable": false,
                        }),
                    );
                } else {
                    &devnet
                };
                match crate::web_position::read_cached_extensions(&client, rpc).await {
                    Ok(extensions) => {
                        let filtered: Vec<serde_json::Value> = extensions
                            .iter()
                            .filter(|e| parsed.extender.as_deref().is_none_or(|x| e.extender == x))
                            .filter(|e| {
                                parsed.recipient.as_deref().is_none_or(|x| e.recipient == x)
                            })
                            .map(|e| {
                                serde_json::json!({
                                    "extender": e.extender,
                                    "recipient": e.recipient,
                                    "bond_lamports": e.bond_lamports,
                                })
                            })
                            .collect();
                        let count = filtered.len();
                        response(
                            StatusCode::OK,
                            serde_json::json!({
                                "extensions": filtered,
                                "count": count,
                            }),
                        )
                    }
                    Err(error) => {
                        tracing::warn!(%error, "extensions lookup unavailable");
                        response(
                            StatusCode::SERVICE_UNAVAILABLE,
                            serde_json::json!({
                                "error": "extensions_unavailable",
                                "message": "Extensions are temporarily unavailable. Please retry.",
                                "retryable": true,
                            }),
                        )
                    }
                }
            }
        },
    )
    .options(|| async {
        axum::http::Response::builder()
            .header("Access-Control-Allow-Origin", "*")
            .header("Access-Control-Allow-Methods", "GET, OPTIONS")
            .header("Access-Control-Max-Age", "3600")
            .body(axum::body::Body::empty())
            .unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_wallets_and_unknown_networks_are_rejected_before_reads() {
        for raw in [
            "",
            "nonsense",
            "0x123",
            "eip155:84532:bad",
            "solana:mainnet:0x1234567890abcdef1234567890abcdef12345678",
            "<script>",
            "../wallet",
        ] {
            assert!(wallet_address(raw).is_err(), "{raw}");
        }
        assert!(network(Some(&"staging".into())).is_err());
        assert_eq!(network(None).unwrap(), "mainnet");
    }
    #[test]
    fn valid_wallets_are_normalized_without_conflating_chain_families() {
        let sol = "11111111111111111111111111111111";
        assert_eq!(wallet_address(sol).unwrap(), sol);
        let evm = "0x1234567890AbCdEf1234567890AbCdEf12345678";
        assert_eq!(wallet_address(evm).unwrap(), evm.to_lowercase());
        assert_eq!(
            wallet_address(&format!("eip155:84532:{evm}")).unwrap(),
            evm.to_lowercase()
        );
    }

    #[test]
    fn ok_responses_include_public_cache_control_and_errors_omit_it() {
        let ok = response(StatusCode::OK, serde_json::json!({"ok": true}));
        assert_eq!(
            ok.headers()
                .get("Cache-Control")
                .and_then(|v| v.to_str().ok()),
            Some(CACHE_CONTROL_PUBLIC)
        );
        let err = response(StatusCode::BAD_REQUEST, serde_json::json!({"error": "bad"}));
        assert!(err.headers().get("Cache-Control").is_none());
    }

    #[test]
    fn extensions_query_validation_rejects_unknown_params_and_malformed_pubkeys() {
        let ok = parse_extensions_query(&HashMap::new()).unwrap();
        assert_eq!(
            ok,
            ExtensionsQuery {
                extender: None,
                recipient: None,
                network: "mainnet",
            }
        );

        let sol = "11111111111111111111111111111111";
        let filtered = parse_extensions_query(&HashMap::from([
            ("extender".into(), sol.into()),
            ("recipient".into(), sol.into()),
            ("network".into(), "devnet".into()),
        ]))
        .unwrap();
        assert_eq!(filtered.extender.as_deref(), Some(sol));
        assert_eq!(filtered.recipient.as_deref(), Some(sol));
        assert_eq!(filtered.network, "devnet");

        for (k, v) in [
            ("extender", "not-a-pubkey"),
            ("recipient", "0x1234567890abcdef1234567890abcdef12345678"),
            ("network", "testnet"),
            ("unknown", "1"),
        ] {
            assert!(
                parse_extensions_query(&HashMap::from([(k.into(), v.into())])).is_err(),
                "expected error for {k}={v}"
            );
        }
    }

    #[tokio::test]
    async fn v1_extensions_handler_returns_filtered_cached_extensions() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // Construct two valid on-chain Extension accounts matching solana_reads::read_all_extensions.
        // Layout: 8-byte sha256("account:Extension")[0..8] + 32-byte extender + 32-byte recipient + 1-byte bump + u64 bond_lamports
        let ext1 = solana_sdk::pubkey::Pubkey::new_unique();
        let rec1 = solana_sdk::pubkey::Pubkey::new_unique();
        let ext2 = solana_sdk::pubkey::Pubkey::new_unique();
        let rec2 = solana_sdk::pubkey::Pubkey::new_unique();

        let make_account_b64 = |ext: solana_sdk::pubkey::Pubkey,
                                rec: solana_sdk::pubkey::Pubkey,
                                bond: u64|
         -> String {
            use base64::Engine;
            use sha2::{Digest, Sha256};
            let disc = Sha256::digest(b"account:Extension");
            let mut data = vec![0u8; 106];
            data[0..8].copy_from_slice(&disc[0..8]);
            data[8..40].copy_from_slice(&ext.to_bytes());
            data[40..72].copy_from_slice(&rec.to_bytes());
            data[73..81].copy_from_slice(&bond.to_le_bytes());
            base64::engine::general_purpose::STANDARD.encode(data)
        };

        let server = MockServer::start().await;
        let rpc_path = format!("/rpc-v1-extensions-{ext1}");
        let rpc_url = format!("{}{rpc_path}", server.uri());
        Mock::given(method("POST"))
            .and(path(rpc_path.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": [
                    {
                        "pubkey": solana_sdk::pubkey::Pubkey::new_unique().to_string(),
                        "account": {
                            "data": [make_account_b64(ext1, rec1, 50_000_000), "base64"]
                        }
                    },
                    {
                        "pubkey": solana_sdk::pubkey::Pubkey::new_unique().to_string(),
                        "account": {
                            "data": [make_account_b64(ext2, rec2, 75_000_000), "base64"]
                        }
                    }
                ]
            })))
            .mount(&server)
            .await;

        let app = axum::Router::new().route(
            "/v1/extensions",
            extensions_handler(Some(rpc_url.clone()), rpc_url),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let resp = client
            .get(format!("http://{addr}/v1/extensions"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(json["count"], 2);

        let resp_filtered = client
            .get(format!("http://{addr}/v1/extensions?extender={ext1}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_filtered.status(), StatusCode::OK);
        let json_filtered: serde_json::Value = resp_filtered.json().await.unwrap();
        assert_eq!(json_filtered["count"], 1);
        assert_eq!(json_filtered["extensions"][0]["extender"], ext1.to_string());
        assert_eq!(
            json_filtered["extensions"][0]["recipient"],
            rec1.to_string()
        );
        assert_eq!(json_filtered["extensions"][0]["bond_lamports"], 50_000_000);

        let resp_bad = client
            .get(format!("http://{addr}/v1/extensions?extender=invalid"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_bad.status(), StatusCode::BAD_REQUEST);
        handle.abort();
    }
}
