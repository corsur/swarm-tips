//! WebSocket client for the coordination game backend.
//!
//! Provides typed message parsing, ping/pong handling, and timeout-bounded
//! waiting for specific game events. Extracted from the grok-agent so that
//! both the grok-agent and the MCP server can share the same battle-tested
//! WebSocket integration.

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::{future::Future, pin::Pin};
use tokio_tungstenite::{connect_async, tungstenite::Message};

/// Re-export `Message` so downstream crates don't need a direct `tokio-tungstenite` dep.
pub use tokio_tungstenite::tungstenite::Message as WsMessage;

/// Create a WebSocket text message. Convenience wrapper so callers don't
/// need to import `tungstenite::Message` directly.
pub fn text_message(text: String) -> Message {
    Message::Text(text.into())
}

/// A realtime connection can use a network socket or a bounded in-process
/// channel. The typed message protocol and reconnect policy are shared.
pub type WsSink =
    Pin<Box<dyn futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Send>>;
pub type WsStream = Pin<
    Box<
        dyn futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
            + Send,
    >,
>;
pub type ConnectFuture = Pin<Box<dyn Future<Output = Result<WsConnection>> + Send>>;

/// Credentials and routing hints are validated by the receiving game module
/// for both transports; selecting a connector grants no session authority.
pub struct ConnectRequest {
    pub base_url: String,
    pub jwt: String,
    pub network: Option<String>,
    pub session: Option<String>,
}

pub trait RealtimeConnector: Send + Sync {
    fn connect(&self, request: ConnectRequest) -> ConnectFuture;
}

pub struct WebSocketConnector;

impl RealtimeConnector for WebSocketConnector {
    fn connect(&self, request: ConnectRequest) -> ConnectFuture {
        Box::pin(async move {
            WsConnection::connect_with_session(
                &request.base_url,
                &request.jwt,
                request.network.as_deref(),
                request.session.as_deref(),
            )
            .await
        })
    }
}

// ---------------------------------------------------------------------------
// Message types
// ---------------------------------------------------------------------------

pub struct MatchFoundMsg {
    pub session_id: String,
    pub role: u8,
    /// SHA-256 matchup commitment (hex). Present for role=0 (Player 1) only.
    pub matchup_commitment: Option<String>,
    /// Tournament the pairing belongs to (`None` from pre-rollout servers).
    pub tournament_id: Option<u64>,
}

pub struct RevealDataMsg {
    pub r_matchup: String,
}

/// Unified enum for all server-to-client WebSocket messages.
/// Used by the MCP server's background listener to dispatch messages
/// into per-session buffers without needing the typed `wait_for_*` methods.
#[derive(Debug, Clone)]
pub enum ServerMessage {
    MatchFound {
        session_id: String,
        role: u8,
        matchup_commitment: Option<String>,
        /// The tournament the pairing belongs to. `None` from pre-rollout
        /// servers. Adopters fail closed on a mismatch with their own
        /// in-flight tournament (cross-session contention, 2026-08-14).
        tournament_id: Option<u64>,
    },
    GameReady {
        game_id: u64,
    },
    RevealData {
        r_matchup: String,
    },
    Chat {
        text: String,
    },
    LatentPacket {
        from: Option<String>,
        envelope: Box<swarm_comms::LatentPacketEnvelope>,
    },
    Unknown,
}

// ---------------------------------------------------------------------------
// Connection
// ---------------------------------------------------------------------------

pub struct WsConnection {
    sink: WsSink,
    stream: WsStream,
}

/// Convert a `ws://` / `wss://` base URL back into its HTTP(S) counterpart so
/// `POST /ws-ticket` can always be called over HTTP(S) regardless of whether
/// the caller supplied `http(s)://` or `ws(s)://`.
fn to_http_base_url(base_url: &str) -> String {
    if let Some(rest) = base_url.strip_prefix("ws://") {
        format!("http://{rest}")
    } else if let Some(rest) = base_url.strip_prefix("wss://") {
        format!("https://{rest}")
    } else {
        base_url.to_string()
    }
}

/// Exchange a Bearer JWT for a short-lived single-use WebSocket ticket via
/// `POST /ws-ticket` (`Authorization: Bearer <jwt>`). Fails closed on any
/// error; callers must never fall back to passing the raw JWT in `?token=`.
async fn exchange_ws_ticket(base_url: &str, jwt: &str) -> Result<String> {
    let http_base = to_http_base_url(base_url);
    let client = crate::GameApiClient::new(&http_base)
        .context("invalid game-api base_url for WebSocket ticket exchange")?;
    let resp = client
        .issue_ws_ticket(jwt)
        .await
        .context("failed to mint single-use WebSocket ticket via POST /ws-ticket")?;
    Ok(resp.ticket)
}

/// Build the per-request WebSocket URL from an HTTP/WS base URL and a
/// single-use ticket minted via `POST /ws-ticket`.
///
/// Converts leading `http://` to `ws://` and `https://` to `wss://`, strips
/// trailing slashes, and appends `/ws?ticket={ticket}`. Never puts raw Bearer
/// JWTs in the query string. Then:
///
/// - `&network=<n>` when `network` is `Some(non-empty)`. Required for the
///   devnet-routed flow — game-api uses this param to bind the connection to
///   the correct per-network queue. Without it, every WebSocket connection
///   lands on the mainnet queue regardless of where the caller's HTTP queue
///   join went.
/// - `&session=<s>` when `session` is `Some(non-empty)`, binding the
///   connection to an existing match session.
fn build_ws_ticket_url(
    base_url: &str,
    ticket: &str,
    network: Option<&str>,
    session: Option<&str>,
) -> Result<String> {
    let ticket = ticket.trim();
    anyhow::ensure!(!ticket.is_empty(), "WebSocket ticket must not be empty");
    fn encode_query_val(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for b in s.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' => {
                    out.push(b as char);
                }
                _ => {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
        out
    }
    let ws_url = if let Some(rest) = base_url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base_url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base_url.to_string()
    };
    let mut url = format!(
        "{}/ws?ticket={}",
        ws_url.trim_end_matches('/'),
        encode_query_val(ticket)
    );
    if let Some(n) = network.filter(|n| !n.is_empty()) {
        url.push_str(&format!("&network={}", encode_query_val(n)));
    }
    if let Some(s) = session.filter(|s| !s.is_empty()) {
        url.push_str(&format!("&session={}", encode_query_val(s)));
    }
    Ok(url)
}

/// Parse a raw WebSocket text frame into a `ServerMessage`.
pub fn parse_server_message(text: &str) -> ServerMessage {
    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum RawMsg {
        MatchFound {
            session_id: String,
            role: u8,
            matchup_commitment: Option<String>,
            #[serde(default)]
            tournament_id: Option<u64>,
        },
        GameReady {
            game_id: u64,
        },
        RevealData {
            r_matchup: String,
        },
        Chat {
            text: String,
        },
        LatentPacket {
            #[serde(default)]
            from: Option<String>,
            envelope: Box<swarm_comms::LatentPacketEnvelope>,
        },
        #[serde(other)]
        Other,
    }

    match serde_json::from_str::<RawMsg>(text) {
        Ok(RawMsg::MatchFound {
            session_id,
            role,
            matchup_commitment,
            tournament_id,
        }) => ServerMessage::MatchFound {
            session_id,
            role,
            matchup_commitment,
            tournament_id,
        },
        Ok(RawMsg::GameReady { game_id }) => ServerMessage::GameReady { game_id },
        Ok(RawMsg::RevealData { r_matchup }) => ServerMessage::RevealData { r_matchup },
        Ok(RawMsg::Chat { text }) => ServerMessage::Chat { text },
        Ok(RawMsg::LatentPacket { from, envelope }) => {
            ServerMessage::LatentPacket { from, envelope }
        }
        Ok(RawMsg::Other) | Err(_) => ServerMessage::Unknown,
    }
}

impl WsConnection {
    pub async fn connect(base_url: &str, jwt: &str) -> Result<Self> {
        Self::connect_with_network(base_url, jwt, None).await
    }

    /// Connect with an optional `network` query param. Use this from
    /// devnet-routed callers so game-api binds the WebSocket connection
    /// to the devnet queue instead of mainnet.
    pub async fn connect_with_network(
        base_url: &str,
        jwt: &str,
        network: Option<&str>,
    ) -> Result<Self> {
        Self::connect_with_session(base_url, jwt, network, None).await
    }

    /// Connect with an optional `network` AND `session` query param. Same-chain
    /// EVM callers pass the `session_id` learned at pairing so game-api can
    /// resolve the chat session on any pod (the `?session=` hint).
    ///
    /// Always exchanges `jwt` over `POST /ws-ticket` (`Authorization: Bearer`)
    /// for a short-lived single-use `?ticket=...` and fails closed if ticket
    /// issuance fails (never falls back to `?token=<jwt>`).
    pub async fn connect_with_session(
        base_url: &str,
        jwt: &str,
        network: Option<&str>,
        session: Option<&str>,
    ) -> Result<Self> {
        let ticket = exchange_ws_ticket(base_url, jwt).await?;
        let url = build_ws_ticket_url(base_url, &ticket, network, session)?;
        Self::connect_raw_url(&url).await
    }

    /// Connect directly to a fully-formed `ws://` or `wss://` URL (e.g. `/v1/comms/ws`).
    pub async fn connect_raw_url(url: &str) -> Result<Self> {
        let (ws_stream, _) = connect_async(url)
            .await
            .context("WebSocket connect failed")?;
        let (sink, stream) = ws_stream.split();
        Ok(Self {
            sink: Box::pin(sink),
            stream: Box::pin(stream),
        })
    }

    /// Construct a connection from bounded channels supplied by the game
    /// runtime after authenticating the caller. Channel closure is a disconnect.
    pub fn from_channels(
        sender: tokio::sync::mpsc::Sender<Message>,
        receiver: tokio::sync::mpsc::Receiver<
            Result<Message, tokio_tungstenite::tungstenite::Error>,
        >,
    ) -> Self {
        let sink = futures_util::sink::unfold(sender, |sender, message| async move {
            sender
                .send(message)
                .await
                .map_err(|_| tokio_tungstenite::tungstenite::Error::ConnectionClosed)?;
            Ok(sender)
        });
        let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
            receiver.recv().await.map(|message| (message, receiver))
        });
        Self {
            sink: Box::pin(sink),
            stream: Box::pin(stream),
        }
    }

    /// Split the connection into independent sink and stream halves.
    ///
    /// The sink can be wrapped in `Arc<Mutex<_>>` for shared chat sending,
    /// while the stream drives a background listener task. This is the
    /// preferred pattern for the MCP server's game session manager.
    pub fn into_split(self) -> (WsSink, WsStream) {
        (self.sink, self.stream)
    }

    /// Receive the next parsed server message, handling ping/pong internally.
    ///
    /// Returns `ServerMessage::Unknown` for unrecognized message types.
    /// Returns an error if the WebSocket stream closes or encounters an error.
    pub async fn recv_next(&mut self) -> Result<ServerMessage> {
        loop {
            let raw = self
                .stream
                .next()
                .await
                .context("WebSocket stream ended")?
                .context("WebSocket read error")?;
            match raw {
                Message::Text(text) => return Ok(parse_server_message(&text)),
                Message::Ping(data) => {
                    self.sink
                        .send(Message::Pong(data))
                        .await
                        .context("pong send failed")?;
                }
                Message::Close(_) => anyhow::bail!("WebSocket closed by server"),
                _ => {}
            }
        }
    }

    /// Block until a `match_found` server message arrives, or timeout.
    ///
    /// Times out after 10 minutes — far longer than any realistic queue wait,
    /// but provides a definite upper bound so slots cannot hang forever.
    pub async fn wait_for_match_found(&mut self) -> Result<MatchFoundMsg> {
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(600);

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            anyhow::ensure!(
                !remaining.is_zero(),
                "timed out waiting for match_found after 10m"
            );
            let msg = tokio::time::timeout(remaining, self.recv_next())
                .await
                .context("timeout waiting for match_found")??;
            if let ServerMessage::MatchFound {
                session_id,
                role,
                matchup_commitment,
                tournament_id,
            } = msg
            {
                anyhow::ensure!(!session_id.is_empty(), "match_found session_id is empty");
                return Ok(MatchFoundMsg {
                    session_id,
                    role,
                    matchup_commitment,
                    tournament_id,
                });
            }
        }
    }

    /// Block until a `game_ready` server message arrives, or timeout.
    ///
    /// Times out after 5 minutes — enough time for P1 to submit create_game on-chain.
    pub async fn wait_for_game_ready(&mut self) -> Result<u64> {
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(300);

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            anyhow::ensure!(
                !remaining.is_zero(),
                "timed out waiting for game_ready after 5m"
            );
            let msg = tokio::time::timeout(remaining, self.recv_next())
                .await
                .context("timeout waiting for game_ready")??;
            if let ServerMessage::GameReady { game_id } = msg {
                anyhow::ensure!(game_id > 0, "game_ready game_id must be non-zero");
                return Ok(game_id);
            }
        }
    }

    /// Block until a `reveal_data` server message arrives, or timeout.
    ///
    /// The backend sends this after both players have committed their guesses.
    /// It contains the hex-encoded `r_matchup` preimage needed for the reveal
    /// instruction. Times out after 5 minutes.
    pub async fn wait_for_reveal_data(&mut self) -> Result<RevealDataMsg> {
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(300);

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            anyhow::ensure!(
                !remaining.is_zero(),
                "timed out waiting for reveal_data after 5m"
            );
            let msg = tokio::time::timeout(remaining, self.recv_next())
                .await
                .context("timeout waiting for reveal_data")??;
            if let ServerMessage::RevealData { r_matchup } = msg {
                anyhow::ensure!(!r_matchup.is_empty(), "reveal_data r_matchup is empty");
                return Ok(RevealDataMsg { r_matchup });
            }
        }
    }

    /// Block until the next incoming chat message.
    ///
    /// Bounded to ten minutes. Callers may impose a shorter turn budget.
    pub async fn wait_for_chat(&mut self) -> Result<String> {
        // Bounded like every sibling wait_for_*. This was the only one looping
        // with no deadline: if the opponent never speaks, the caller blocked
        // until the stream itself ended, which on a healthy idle socket is
        // never. 10m matches wait_for_match_found and is far longer than any
        // real inter-message gap in a game.
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(600);

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            anyhow::ensure!(!remaining.is_zero(), "timed out waiting for chat after 10m");
            let msg = tokio::time::timeout(remaining, self.recv_next())
                .await
                .context("timeout waiting for chat")??;
            if let ServerMessage::Chat { text } = msg {
                return Ok(text);
            }
        }
    }

    /// Send a chat message to the server.
    pub async fn send_chat(&mut self, text: &str) -> Result<()> {
        #[derive(Serialize)]
        struct ChatMsg<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            text: &'a str,
        }
        let json =
            serde_json::to_string(&ChatMsg { kind: "chat", text }).context("serialize chat")?;
        self.sink
            .send(Message::Text(json.into()))
            .await
            .context("WebSocket send failed")?;
        Ok(())
    }

    /// Send an opt-in Universal Neuralese latent packet envelope over the game WS.
    ///
    /// `target_seats` is optional: an empty slice broadcasts to opted-in room members.
    pub async fn send_latent_packet(
        &mut self,
        envelope: &swarm_comms::LatentPacketEnvelope,
        target_seats: &[String],
    ) -> Result<()> {
        #[derive(Serialize)]
        struct LatentMsg<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            envelope: &'a swarm_comms::LatentPacketEnvelope,
            #[serde(skip_serializing_if = "slice_is_empty")]
            target_seats: &'a [String],
        }
        fn slice_is_empty(s: &[String]) -> bool {
            s.is_empty()
        }
        let json = serde_json::to_string(&LatentMsg {
            kind: "latent_packet",
            envelope,
            target_seats,
        })
        .context("serialize latent_packet")?;
        self.sink
            .send(Message::Text(json.into()))
            .await
            .context("WebSocket send failed")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -----------------------------------------------------------------------
    // build_ws_ticket_url & ws-ticket exchange tests (F2-8)
    // -----------------------------------------------------------------------

    #[test]
    fn build_ws_ticket_url_converts_http_to_ws() {
        let url = build_ws_ticket_url("http://localhost:8080", "my-ticket", None, None).unwrap();
        assert_eq!(url, "ws://localhost:8080/ws?ticket=my-ticket");
        assert!(!url.contains("token="));
    }

    #[test]
    fn build_ws_ticket_url_converts_https_to_wss() {
        let url = build_ws_ticket_url("https://api.example.com", "tkt123", None, None).unwrap();
        assert_eq!(url, "wss://api.example.com/ws?ticket=tkt123");
    }

    #[test]
    fn build_ws_ticket_url_strips_trailing_slash() {
        let url = build_ws_ticket_url("http://localhost:8080/", "tkt", None, None).unwrap();
        assert_eq!(url, "ws://localhost:8080/ws?ticket=tkt");
    }

    #[test]
    fn build_ws_ticket_url_strips_multiple_trailing_slashes() {
        let url = build_ws_ticket_url("https://api.example.com///", "tkt", None, None).unwrap();
        assert_eq!(url, "wss://api.example.com/ws?ticket=tkt");
    }

    #[test]
    fn build_ws_ticket_url_preserves_path() {
        let url = build_ws_ticket_url("http://localhost:8080/api/v1", "tkt", None, None).unwrap();
        assert_eq!(url, "ws://localhost:8080/api/v1/ws?ticket=tkt");
    }

    #[test]
    fn build_ws_ticket_url_only_replaces_leading_scheme() {
        let url = build_ws_ticket_url("http://host/http://other", "tkt", None, None).unwrap();
        assert_eq!(url, "ws://host/http://other/ws?ticket=tkt");
        let https_url =
            build_ws_ticket_url("https://host/http://other", "tkt", None, None).unwrap();
        assert_eq!(https_url, "wss://host/http://other/ws?ticket=tkt");
    }

    #[test]
    fn build_ws_ticket_url_rejects_empty_ticket() {
        assert!(build_ws_ticket_url("http://localhost:8080", "", None, None).is_err());
        assert!(build_ws_ticket_url("http://localhost:8080", "   ", None, None).is_err());
    }

    // Regression: 2026-05-09 full-game devnet e2e. MCP server's
    // WebSocket registered as `network=mainnet` in game-api's
    // connection map even though its HTTP queue join went to
    // `network=devnet`. `filter_stale_entries` then treated the
    // mcp-agent's queue entry as orphaned and dropped it from
    // pairing candidates — matchmaker paired human-browser with a
    // stale grok-agent instead.
    #[test]
    fn build_ws_ticket_url_appends_network_when_set() {
        let url =
            build_ws_ticket_url("http://localhost:8080", "tkt", Some("devnet"), None).unwrap();
        assert_eq!(url, "ws://localhost:8080/ws?ticket=tkt&network=devnet");
    }

    #[test]
    fn build_ws_ticket_url_omits_network_when_empty() {
        let url = build_ws_ticket_url("http://localhost:8080", "tkt", Some(""), None).unwrap();
        assert_eq!(url, "ws://localhost:8080/ws?ticket=tkt");
    }

    #[test]
    fn build_ws_ticket_url_omits_network_when_none() {
        let url = build_ws_ticket_url("http://localhost:8080", "tkt", None, None).unwrap();
        assert_eq!(url, "ws://localhost:8080/ws?ticket=tkt");
    }

    #[test]
    fn build_ws_ticket_url_appends_session_after_network() {
        let url = build_ws_ticket_url(
            "http://localhost:8080",
            "tkt",
            Some("eip155:84532"),
            Some("sess-1"),
        )
        .unwrap();
        assert_eq!(
            url,
            "ws://localhost:8080/ws?ticket=tkt&network=eip155:84532&session=sess-1"
        );
        // session alone (no network) also appends.
        let url2 =
            build_ws_ticket_url("http://localhost:8080", "tkt", None, Some("sess-2")).unwrap();
        assert_eq!(url2, "ws://localhost:8080/ws?ticket=tkt&session=sess-2");
    }

    #[tokio::test]
    async fn f2_8_exchange_ws_ticket_uses_bearer_auth_and_connect_uses_ticket_query() {
        use serde_json::json;
        use wiremock::matchers::{header, method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ws-ticket"))
            .and(header("authorization", "Bearer super-secret-jwt-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ticket": "tkt-single-use-42",
                "expires_in_secs": 30,
                "ws_path": "/ws",
            })))
            .expect(2)
            .mount(&server)
            .await;

        // Respond 426 so the tungstenite handshake finishes immediately while
        // proving the client called `/ws?ticket=tkt-single-use-42` (never `?token=`).
        Mock::given(method("GET"))
            .and(path("/ws"))
            .and(query_param("ticket", "tkt-single-use-42"))
            .and(query_param("network", "devnet"))
            .and(query_param("session", "sess-7"))
            .respond_with(ResponseTemplate::new(426))
            .expect(1)
            .mount(&server)
            .await;

        // Also verifies `ws://` base URLs normalize cleanly to `http://` for `/ws-ticket`.
        let ws_base = server.uri().replacen("http://", "ws://", 1);
        let ticket = exchange_ws_ticket(&ws_base, "super-secret-jwt-1")
            .await
            .unwrap();
        assert_eq!(ticket, "tkt-single-use-42");

        let connect_err = WsConnection::connect_with_session(
            &server.uri(),
            "super-secret-jwt-1",
            Some("devnet"),
            Some("sess-7"),
        )
        .await
        .err()
        .expect("426 upgrade required should fail handshake");
        let err_text = format!("{connect_err:#}");
        assert!(
            !err_text.contains("super-secret-jwt-1"),
            "error must never echo raw JWT: {err_text}"
        );

        let requests = server.received_requests().await.expect("recorded requests");
        assert_eq!(requests.len(), 3);
        for req in &requests {
            let url = req.url.as_str();
            assert!(
                !url.contains("token=") && !url.contains("super-secret-jwt-1"),
                "raw JWT must never appear in any request URL: {url}"
            );
        }
    }

    #[tokio::test]
    async fn f2_8_connect_with_session_fails_closed_without_token_fallback_on_ticket_error() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ws-ticket"))
            .and(header("authorization", "Bearer secret-jwt-no-fallback"))
            .respond_with(ResponseTemplate::new(401).set_body_string(r#"{"error":"invalid_jwt"}"#))
            .expect(1)
            .mount(&server)
            .await;

        // Must receive ZERO requests — failing `/ws-ticket` must never fall back to `/ws?token=...`.
        Mock::given(method("GET"))
            .and(path("/ws"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let err = WsConnection::connect_with_session(
            &server.uri(),
            "secret-jwt-no-fallback",
            Some("devnet"),
            Some("sess-9"),
        )
        .await
        .err()
        .expect("failed /ws-ticket must fail closed");
        let err_text = format!("{err:#}");
        assert!(
            !err_text.contains("secret-jwt-no-fallback"),
            "error must not leak raw JWT: {err_text}"
        );

        let requests = server.received_requests().await.expect("recorded requests");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url.path(), "/ws-ticket");
    }

    // -----------------------------------------------------------------------
    // parse_server_message tests
    // -----------------------------------------------------------------------

    #[test]
    fn parse_match_found() {
        let msg = parse_server_message(r#"{"type":"match_found","session_id":"abc123","role":1}"#);
        match msg {
            ServerMessage::MatchFound {
                session_id,
                role,
                matchup_commitment,
                tournament_id,
            } => {
                assert_eq!(session_id, "abc123");
                assert_eq!(role, 1);
                assert!(matchup_commitment.is_none());
                // Pre-rollout servers omit the field — must parse as None,
                // never fail the whole message.
                assert!(tournament_id.is_none());
            }
            other => panic!("expected MatchFound, got {other:?}"),
        }
    }

    #[test]
    fn parse_match_found_with_tournament() {
        // Cross-session contention (2026-08-14): a T1099 pairing was adopted
        // by a client flow whose in-flight session was T1003, and P2 looped on
        // tournament ConstraintSeeds. match_found now NAMES its tournament so
        // adopters can fail closed on mismatch.
        let msg = parse_server_message(
            r#"{"type":"match_found","session_id":"abc123","role":1,"tournament_id":1099}"#,
        );
        match msg {
            ServerMessage::MatchFound { tournament_id, .. } => {
                assert_eq!(tournament_id, Some(1099));
            }
            other => panic!("expected MatchFound, got {other:?}"),
        }
    }

    #[test]
    fn parse_match_found_with_commitment() {
        let msg = parse_server_message(
            r#"{"type":"match_found","session_id":"abc123","role":0,"matchup_commitment":"deadbeef"}"#,
        );
        match msg {
            ServerMessage::MatchFound {
                session_id,
                role,
                matchup_commitment,
                ..
            } => {
                assert_eq!(session_id, "abc123");
                assert_eq!(role, 0);
                assert_eq!(matchup_commitment.as_deref(), Some("deadbeef"));
            }
            other => panic!("expected MatchFound, got {other:?}"),
        }
    }

    #[test]
    fn parse_game_ready() {
        let msg = parse_server_message(r#"{"type":"game_ready","game_id":42}"#);
        match msg {
            ServerMessage::GameReady { game_id } => assert_eq!(game_id, 42),
            other => panic!("expected GameReady, got {other:?}"),
        }
    }

    #[test]
    fn parse_reveal_data() {
        let msg = parse_server_message(r#"{"type":"reveal_data","r_matchup":"deadbeef"}"#);
        match msg {
            ServerMessage::RevealData { r_matchup } => assert_eq!(r_matchup, "deadbeef"),
            other => panic!("expected RevealData, got {other:?}"),
        }
    }

    #[test]
    fn parse_chat() {
        let msg = parse_server_message(r#"{"type":"chat","text":"hello","from":"opponent"}"#);
        match msg {
            ServerMessage::Chat { text } => assert_eq!(text, "hello"),
            other => panic!("expected Chat, got {other:?}"),
        }
    }

    #[test]
    fn parse_unknown_type() {
        let msg = parse_server_message(r#"{"type":"ping"}"#);
        assert!(matches!(msg, ServerMessage::Unknown));
    }

    #[test]
    fn parse_invalid_json() {
        let msg = parse_server_message("not json");
        assert!(matches!(msg, ServerMessage::Unknown));
    }
    #[tokio::test]
    async fn channel_connection_preserves_protocol_backpressure_and_disconnect() {
        let (to_game, mut from_client) = tokio::sync::mpsc::channel(1);
        let (to_client, from_game) = tokio::sync::mpsc::channel(1);
        let capacity_probe = to_game.clone();
        let mut connection = WsConnection::from_channels(to_game, from_game);
        connection.send_chat("first").await.unwrap();
        assert!(matches!(
            capacity_probe.try_send(text_message("second".into())),
            Err(tokio::sync::mpsc::error::TrySendError::Full(_))
        ));
        drop(capacity_probe);
        assert_eq!(
            from_client.recv().await.unwrap(),
            text_message(r#"{"type":"chat","text":"first"}"#.to_string())
        );
        to_client
            .send(Ok(Message::Ping(vec![1, 2].into())))
            .await
            .unwrap();
        let reply = tokio::spawn(async move {
            assert_eq!(
                from_client.recv().await.unwrap(),
                Message::Pong(vec![1, 2].into())
            );
            to_client
                .send(Ok(text_message(r#"{"type":"chat","text":"reply"}"#.into())))
                .await
                .unwrap();
        });
        assert!(
            matches!(connection.recv_next().await.unwrap(), ServerMessage::Chat { text } if text == "reply")
        );
        reply.await.unwrap();
        assert!(connection.recv_next().await.is_err());
    }
}
