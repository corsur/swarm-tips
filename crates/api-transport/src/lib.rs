//! Selectable request transport for independently deployable application modules.
//! Request construction, credentials and response decoding stay with the typed
//! client. There is no fallback or replay after a transport has been selected.
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

/// Trusted caller context installed by an ingress boundary. It is carried in
/// request extensions across spawned MCP handlers, never accepted from JSON or
/// from a caller-selected forwarding header.
#[derive(Clone)]
pub struct Caller {
    pub peer: std::net::SocketAddr,
    pub user_agent: Option<reqwest::header::HeaderValue>,
}

tokio::task_local! {
    static CALLER: Caller;
}

pub async fn with_caller<F: Future>(caller: Caller, future: F) -> F::Output {
    CALLER.scope(caller, future).await
}

pub fn current_caller() -> Option<Caller> {
    CALLER.try_with(Clone::clone).ok()
}

pub type TransportFuture =
    Pin<Box<dyn Future<Output = Result<reqwest::Response, TransportError>> + Send>>;

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("HTTP request failed: {0}")]
    Http(reqwest::Error),
    #[error("module request timed out; completion is unknown")]
    Timeout,
    #[error("module transport unavailable: {0}")]
    Unavailable(String),
}

impl From<reqwest::Error> for TransportError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else {
            Self::Http(error)
        }
    }
}

pub trait RequestTransport: Send + Sync {
    fn execute(&self, request: reqwest::Request) -> TransportFuture;
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    transport: Option<Arc<dyn RequestTransport>>,
    timeout: Duration,
}

impl Client {
    pub fn new(http: reqwest::Client, timeout: Duration) -> Self {
        Self {
            http,
            transport: None,
            timeout,
        }
    }

    pub fn with_transport(mut self, transport: Arc<dyn RequestTransport>) -> Self {
        self.transport = Some(transport);
        self
    }

    pub fn get(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.wrap(self.http.get(url))
    }

    pub fn post(&self, url: impl reqwest::IntoUrl) -> RequestBuilder {
        self.wrap(self.http.post(url))
    }

    fn wrap(&self, request: reqwest::RequestBuilder) -> RequestBuilder {
        RequestBuilder {
            request,
            client: self.clone(),
        }
    }
}

pub struct RequestBuilder {
    request: reqwest::RequestBuilder,
    client: Client,
}

impl RequestBuilder {
    pub fn json<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Self {
        self.request = self.request.json(value);
        self
    }

    pub fn query<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Self {
        self.request = self.request.query(value);
        self
    }

    pub fn bearer_auth(mut self, token: impl std::fmt::Display) -> Self {
        self.request = self.request.bearer_auth(token);
        self
    }

    pub fn header(mut self, name: impl AsRef<str>, value: impl ToString) -> Self {
        self.request = self.request.header(name.as_ref(), value.to_string());
        self
    }

    pub fn sensitive_header(mut self, name: impl AsRef<str>, value: impl AsRef<str>) -> Self {
        match reqwest::header::HeaderValue::from_str(value.as_ref()) {
            Ok(mut hv) => {
                hv.set_sensitive(true);
                self.request = self.request.header(name.as_ref(), hv);
            }
            Err(_) => {
                self.request = self.request.header(name.as_ref(), value.as_ref());
            }
        }
        self
    }

    /// Override the per-request timeout instead of using the client's default deadline.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.request = self.request.timeout(timeout);
        self
    }

    pub async fn send(self) -> Result<reqwest::Response, TransportError> {
        let mut request = self.request.build()?;
        // Google Frontend (Cloud Load Balancer) rejects body-less POST/PUT/PATCH
        // requests without an explicit Content-Length: 0 header with HTTP 411.
        if matches!(
            *request.method(),
            reqwest::Method::POST | reqwest::Method::PUT | reqwest::Method::PATCH
        ) && request.body().is_none()
            && !request
                .headers()
                .contains_key(reqwest::header::CONTENT_LENGTH)
        {
            request.headers_mut().insert(
                reqwest::header::CONTENT_LENGTH,
                reqwest::header::HeaderValue::from_static("0"),
            );
        }
        let timeout = request.timeout().copied().unwrap_or(self.client.timeout);
        // Preserve the bound even if the caller's HTTP client was constructed
        // without a timeout; embedded and HTTP requests share this policy.
        *request.timeout_mut() = Some(timeout);
        match self.client.transport {
            Some(transport) => tokio::time::timeout(timeout, transport.execute(request))
                .await
                .map_err(|_| TransportError::Timeout)?,
            None => Ok(self.client.http.execute(request).await?),
        }
    }
}

/// Read up to `max_bytes` from a `reqwest::Response` body as lossy UTF-8 so an
/// untrusted or misbehaving upstream cannot OOM a caller on error diagnostics.
pub async fn read_bounded_text(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<String, reqwest::Error> {
    let mut buf = Vec::with_capacity(max_bytes.min(4096));
    while let Some(chunk) = response.chunk().await? {
        let remaining = max_bytes.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        buf.extend_from_slice(&chunk[..take]);
        if buf.len() >= max_bytes {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn http_deadline_reports_the_same_timeout_without_replaying() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
            observed.fetch_add(1, Ordering::SeqCst);
            std::future::pending::<()>().await;
        });
        let client = Client::new(reqwest::Client::new(), Duration::from_millis(100));
        assert!(matches!(
            client.post(url).send().await,
            Err(TransportError::Timeout)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        server.abort();
    }

    struct Capture {
        calls: Arc<AtomicUsize>,
        fail: bool,
    }
    impl RequestTransport for Capture {
        fn execute(&self, request: reqwest::Request) -> TransportFuture {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let fail = self.fail;
            Box::pin(async move {
                assert_eq!(request.method(), reqwest::Method::POST);
                assert_eq!(request.url().query(), Some("network=devnet"));
                assert_eq!(request.headers()["authorization"], "Bearer test-credential");
                assert_eq!(request.headers()["content-type"], "application/json");
                assert_eq!(
                    request.body().and_then(reqwest::Body::as_bytes),
                    Some(br#"{"value":7}"#.as_slice())
                );
                if fail {
                    return Err(TransportError::Unavailable("fixture failure".into()));
                }
                let response = http::Response::builder()
                    .status(409)
                    .body(Vec::from(b"{\"error\":\"conflict\"}".as_slice()))
                    .expect("valid fixture response");
                Ok(reqwest::Response::from(response))
            })
        }
    }

    async fn request(fail: bool) -> (Result<reqwest::Response, TransportError>, usize) {
        let calls = Arc::new(AtomicUsize::new(0));
        let client = Client::new(reqwest::Client::new(), Duration::from_secs(1)).with_transport(
            Arc::new(Capture {
                calls: calls.clone(),
                fail,
            }),
        );
        let result = client
            .post("https://unreachable.invalid/test")
            .query(&[("network", "devnet")])
            .bearer_auth("test-credential")
            .json(&serde_json::json!({"value": 7}))
            .send()
            .await;
        (result, calls.load(Ordering::SeqCst))
    }

    #[tokio::test]
    async fn preserves_request_credentials_payload_and_failure_status() {
        let (result, calls) = request(false).await;
        let response = result.expect("transport response");
        assert_eq!(calls, 1);
        assert_eq!(response.status(), reqwest::StatusCode::CONFLICT);
        assert_eq!(
            response.json::<serde_json::Value>().await.unwrap()["error"],
            "conflict"
        );
    }

    #[tokio::test]
    async fn per_request_timeout_overrides_client_default_deadline() {
        struct CaptureTimeout(Arc<std::sync::Mutex<Option<Duration>>>);
        impl RequestTransport for CaptureTimeout {
            fn execute(&self, request: reqwest::Request) -> TransportFuture {
                *self.0.lock().unwrap() = request.timeout().copied();
                Box::pin(async move {
                    let response = http::Response::builder()
                        .status(200)
                        .body(Vec::from(b"{}".as_slice()))
                        .expect("valid fixture response");
                    Ok(reqwest::Response::from(response))
                })
            }
        }

        let observed = Arc::new(std::sync::Mutex::new(None));
        let client = Client::new(reqwest::Client::new(), Duration::from_secs(60))
            .with_transport(Arc::new(CaptureTimeout(Arc::clone(&observed))));

        client
            .post("https://unreachable.invalid/slow")
            .timeout(Duration::from_secs(245))
            .send()
            .await
            .expect("transport ok");
        assert_eq!(*observed.lock().unwrap(), Some(Duration::from_secs(245)));

        client
            .get("https://unreachable.invalid/fast")
            .send()
            .await
            .expect("transport ok");
        assert_eq!(*observed.lock().unwrap(), Some(Duration::from_secs(60)));
    }

    #[tokio::test]
    async fn a_failed_selected_transport_is_never_retried_or_sent_over_http() {
        let (result, calls) = request(true).await;
        assert!(matches!(result, Err(TransportError::Unavailable(_))));
        assert_eq!(calls, 1);
    }
    struct PendingWrite {
        calls: Arc<AtomicUsize>,
        cancelled: Arc<AtomicUsize>,
    }
    struct ObserveCancellation(Arc<AtomicUsize>);
    impl Drop for ObserveCancellation {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    impl RequestTransport for PendingWrite {
        fn execute(&self, _: reqwest::Request) -> TransportFuture {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let cancellation = ObserveCancellation(Arc::clone(&self.cancelled));
            Box::pin(async move {
                let _cancellation = cancellation;
                std::future::pending().await
            })
        }
    }

    #[tokio::test]
    async fn uncertain_write_timeout_cancels_waiting_and_does_not_replay() {
        let calls = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicUsize::new(0));
        let client = Client::new(reqwest::Client::new(), Duration::from_millis(10)).with_transport(
            Arc::new(PendingWrite {
                calls: Arc::clone(&calls),
                cancelled: Arc::clone(&cancelled),
            }),
        );
        let outcome = client
            .post("https://unreachable.invalid/write")
            .send()
            .await;
        assert!(matches!(outcome, Err(TransportError::Timeout)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn http_adapter_retains_credentials_query_payload_and_error_status() {
        use wiremock::matchers::{body_json, header, method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/test"))
            .and(header("authorization", "Bearer test-credential"))
            .and(query_param("network", "devnet"))
            .and(body_json(serde_json::json!({"value": 7})))
            .respond_with(
                ResponseTemplate::new(409).set_body_json(serde_json::json!({"error": "conflict"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let client = Client::new(reqwest::Client::new(), Duration::from_secs(1));
        let response = client
            .post(format!("{}/test", server.uri()))
            .bearer_auth("test-credential")
            .query(&[("network", "devnet")])
            .json(&serde_json::json!({"value": 7}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::CONFLICT);
        assert_eq!(
            response.json::<serde_json::Value>().await.unwrap()["error"],
            "conflict"
        );
    }

    #[tokio::test]
    async fn bodyless_post_put_patch_inject_content_length_zero_regression_893490e3() {
        type CapturedHeaders = Arc<std::sync::Mutex<Vec<(reqwest::Method, Option<String>)>>>;
        struct InspectHeaders {
            seen: CapturedHeaders,
        }
        impl RequestTransport for InspectHeaders {
            fn execute(&self, request: reqwest::Request) -> TransportFuture {
                let cl = request
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                self.seen
                    .lock()
                    .unwrap()
                    .push((request.method().clone(), cl));
                Box::pin(async {
                    let response = http::Response::builder()
                        .status(200)
                        .body(Vec::<u8>::new())
                        .unwrap();
                    Ok(reqwest::Response::from(response))
                })
            }
        }

        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let client = Client::new(reqwest::Client::new(), Duration::from_secs(1)).with_transport(
            Arc::new(InspectHeaders {
                seen: Arc::clone(&seen),
            }),
        );

        client
            .post("https://unreachable.invalid/empty")
            .send()
            .await
            .unwrap();
        client
            .wrap(client.http.put("https://unreachable.invalid/empty"))
            .send()
            .await
            .unwrap();
        client
            .wrap(client.http.patch("https://unreachable.invalid/empty"))
            .send()
            .await
            .unwrap();
        client
            .get("https://unreachable.invalid/empty")
            .send()
            .await
            .unwrap();

        let recorded = seen.lock().unwrap();
        assert_eq!(
            *recorded,
            vec![
                (reqwest::Method::POST, Some("0".to_string())),
                (reqwest::Method::PUT, Some("0".to_string())),
                (reqwest::Method::PATCH, Some("0".to_string())),
                (reqwest::Method::GET, None),
            ]
        );
    }
}
