use std::io;
use std::pin::Pin;
use std::sync::{Arc, Once};
use std::task::{Context, Poll};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use bytes::Bytes;
use http::header::{AUTHORIZATION, HOST};
use rustls::ClientConfig;
use rustls_pki_types::ServerName;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use url::Url;

static RUSTLS_PROVIDER_INIT: Once = Once::new();

fn ensure_rustls_crypto_provider() {
    RUSTLS_PROVIDER_INIT.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// A `TcpStream` paired with any leftover bytes read after the HTTP CONNECT response headers.
#[derive(Debug)]
pub struct PrefixedTcpStream {
    prefix: Vec<u8>,
    offset: usize,
    inner: TcpStream,
}

impl PrefixedTcpStream {
    pub fn new(inner: TcpStream, prefix: Vec<u8>) -> Self {
        Self {
            prefix,
            offset: 0,
            inner,
        }
    }
}

impl AsyncRead for PrefixedTcpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.offset < self.prefix.len() {
            let remaining = &self.prefix[self.offset..];
            let to_copy = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..to_copy]);
            self.offset += to_copy;
            if self.offset == self.prefix.len() {
                self.prefix.clear();
                self.offset = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for PrefixedTcpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Unified stream returned by [`connect_tunnel`], supporting both plaintext and rustls TLS.
#[derive(Debug)]
pub enum ProxyStream {
    Plain(PrefixedTcpStream),
    Tls(Box<TlsStream<PrefixedTcpStream>>),
}

impl AsyncRead for ProxyStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for ProxyStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Open a TCP stream to `(target_host, target_port)`, tunneling through an HTTP `CONNECT` proxy
/// whenever `proxy_url` is `Some(...)` — including for `127.0.0.1` / `localhost` targets so
/// `osbx` guests can cross the guest egress proxy (`127.0.0.1:3128`) to host-bound services.
///
/// When `use_tls` is true, upgrades the resulting tunnel stream with rustls (`webpki-roots`).
pub async fn connect_tunnel(
    target_host: &str,
    target_port: u16,
    use_tls: bool,
    proxy_url: Option<&str>,
) -> Result<ProxyStream> {
    let base_stream = match proxy_url {
        Some(proxy_raw) => connect_via_http_proxy(target_host, target_port, proxy_raw).await?,
        None => {
            let tcp = TcpStream::connect((target_host, target_port))
                .await
                .with_context(|| {
                    format!("failed to connect directly to {target_host}:{target_port}")
                })?;
            let _ = tcp.set_nodelay(true);
            PrefixedTcpStream::new(tcp, Vec::new())
        }
    };

    if use_tls {
        let tls_stream = wrap_tls(base_stream, target_host).await?;
        Ok(ProxyStream::Tls(Box::new(tls_stream)))
    } else {
        Ok(ProxyStream::Plain(base_stream))
    }
}

async fn connect_via_http_proxy(
    target_host: &str,
    target_port: u16,
    proxy_raw: &str,
) -> Result<PrefixedTcpStream> {
    let normalized = if proxy_raw.contains("://") {
        proxy_raw.to_owned()
    } else {
        format!("http://{proxy_raw}")
    };
    let parsed_proxy = Url::parse(&normalized)
        .with_context(|| format!("invalid HTTP CONNECT proxy URL: {proxy_raw}"))?;

    let proxy_host = parsed_proxy
        .host_str()
        .ok_or_else(|| anyhow!("proxy URL missing host: {proxy_raw}"))?;
    let proxy_port = parsed_proxy.port_or_known_default().unwrap_or(3128);

    let mut tcp = TcpStream::connect((proxy_host, proxy_port))
        .await
        .with_context(|| format!("failed to connect to HTTP proxy {proxy_host}:{proxy_port}"))?;
    let _ = tcp.set_nodelay(true);

    let authority = format_authority(target_host, target_port);
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");

    if !parsed_proxy.username().is_empty() || parsed_proxy.password().is_some() {
        let user = parsed_proxy.username();
        let pass = parsed_proxy.password().unwrap_or("");
        let encoded = BASE64_STANDARD.encode(format!("{user}:{pass}"));
        req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
    }
    req.push_str("\r\n");

    tcp.write_all(req.as_bytes())
        .await
        .context("failed to write HTTP CONNECT request to proxy")?;
    tcp.flush()
        .await
        .context("failed to flush HTTP CONNECT request to proxy")?;

    let (header_bytes, leftover) = read_http_headers(&mut tcp, 16 * 1024)
        .await
        .context("failed to read HTTP CONNECT response from proxy")?;

    let header_str = std::str::from_utf8(&header_bytes)
        .context("HTTP CONNECT proxy returned non-UTF-8 headers")?;
    let status_line = header_str
        .lines()
        .next()
        .ok_or_else(|| anyhow!("HTTP CONNECT proxy returned empty response"))?;

    let status_code = parse_http_status_code(status_line)?;
    if status_code != 200 {
        bail!("HTTP CONNECT proxy rejected tunnel to {authority}: {status_line}");
    }

    Ok(PrefixedTcpStream::new(tcp, leftover))
}

async fn wrap_tls(
    stream: PrefixedTcpStream,
    target_host: &str,
) -> Result<TlsStream<PrefixedTcpStream>> {
    ensure_rustls_crypto_provider();
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    let tls_config = ClientConfig::builder()
        .with_root_certificates(root_store)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(tls_config));

    let server_name = ServerName::try_from(target_host.to_owned())
        .map_err(|_| anyhow!("invalid TLS server name: {target_host}"))?;

    connector
        .connect(server_name, stream)
        .await
        .with_context(|| format!("TLS handshake failed for {target_host}"))
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Bytes,
}

/// Performs an HTTP/1.1 `POST` with a JSON body through [`connect_tunnel`].
/// Used for `POST /api/v1/agents/enroll` so enrollment goes cleanly through the CONNECT proxy.
pub async fn http_post_json<B: Serialize>(
    url_str: &str,
    body: &B,
    bearer_token: Option<&str>,
    proxy_url: Option<&str>,
) -> Result<HttpResponse> {
    let url = Url::parse(url_str).with_context(|| format!("invalid URL: {url_str}"))?;
    let use_tls = match url.scheme() {
        "http" => false,
        "https" => true,
        other => bail!("unsupported HTTP scheme: {other}"),
    };

    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("URL missing host: {url_str}"))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| anyhow!("URL missing port: {url_str}"))?;

    let mut path_and_query = url.path().to_owned();
    if path_and_query.is_empty() {
        path_and_query.push('/');
    }
    if let Some(q) = url.query() {
        path_and_query.push('?');
        path_and_query.push_str(q);
    }

    let body_bytes = serde_json::to_vec(body).context("failed to serialize JSON request body")?;
    let host_header = format_host_header(host, port, use_tls);

    let mut req = format!(
        "POST {path_and_query} HTTP/1.1\r\n\
         Host: {host_header}\r\n\
         Content-Type: application/json\r\n\
         Accept: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n",
        body_bytes.len()
    );
    if let Some(token) = bearer_token {
        req.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    req.push_str("\r\n");

    let mut stream = connect_tunnel(host, port, use_tls, proxy_url).await?;
    stream
        .write_all(req.as_bytes())
        .await
        .context("failed to write HTTP request headers")?;
    stream
        .write_all(&body_bytes)
        .await
        .context("failed to write HTTP request body")?;
    stream
        .flush()
        .await
        .context("failed to flush HTTP request")?;

    let (header_bytes, leftover) = read_http_headers(&mut stream, 64 * 1024)
        .await
        .context("failed to read HTTP response headers")?;
    let header_str =
        std::str::from_utf8(&header_bytes).context("HTTP response headers are not valid UTF-8")?;

    let mut lines = header_str.lines();
    let status_line = lines.next().ok_or_else(|| anyhow!("empty HTTP response"))?;
    let status = parse_http_status_code(status_line)?;

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name_lower = name.trim().to_ascii_lowercase();
            let val_trimmed = value.trim();
            if name_lower == "content-length" {
                content_length = val_trimmed.parse::<usize>().ok();
            } else if name_lower == "transfer-encoding"
                && val_trimmed.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
        }
    }

    let raw_body = if is_chunked {
        let mut all = leftover;
        stream
            .read_to_end(&mut all)
            .await
            .context("failed to read chunked HTTP response body")?;
        decode_chunked_body(&all)?
    } else if let Some(len) = content_length {
        let mut out = leftover;
        if out.len() < len {
            let remaining = len - out.len();
            let mut tail = vec![0u8; remaining];
            stream
                .read_exact(&mut tail)
                .await
                .context("failed to read fixed-length HTTP response body")?;
            out.extend_from_slice(&tail);
        }
        out.truncate(len);
        out
    } else {
        let mut all = leftover;
        stream
            .read_to_end(&mut all)
            .await
            .context("failed to read HTTP response body")?;
        all
    };

    Ok(HttpResponse {
        status,
        body: Bytes::from(raw_body),
    })
}

/// Opens a persistent WebSocket connection to `ws_url` through [`connect_tunnel`], attaching
/// `Authorization: Bearer <bearer_token>`.
pub async fn connect_websocket(
    ws_url: &str,
    bearer_token: &str,
    proxy_url: Option<&str>,
) -> Result<WebSocketStream<ProxyStream>> {
    let url = Url::parse(ws_url).with_context(|| format!("invalid WebSocket URL: {ws_url}"))?;
    let use_tls = match url.scheme() {
        "ws" => false,
        "wss" => true,
        other => bail!("unsupported WebSocket scheme: {other}"),
    };

    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("WebSocket URL missing host: {ws_url}"))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| anyhow!("WebSocket URL missing port: {ws_url}"))?;

    let stream = connect_tunnel(host, port, use_tls, proxy_url).await?;

    let mut request = ws_url
        .into_client_request()
        .with_context(|| format!("failed to construct WebSocket upgrade request for {ws_url}"))?;

    let host_header = format_host_header(host, port, use_tls);
    request.headers_mut().insert(
        HOST,
        host_header
            .parse()
            .context("invalid Host header for WebSocket request")?,
    );
    request.headers_mut().insert(
        AUTHORIZATION,
        format!("Bearer {bearer_token}")
            .parse()
            .context("invalid Authorization header value")?,
    );

    let (ws_stream, _resp) = tokio_tungstenite::client_async(request, stream)
        .await
        .with_context(|| format!("WebSocket handshake failed for {ws_url}"))?;

    Ok(ws_stream)
}

/// Builds the agent WebSocket URL (`/api/v1/agents/ws`) from an HTTP(S) `server_url`
/// or an explicit `ws_url` returned during enrollment.
pub fn build_ws_url(server_url: &str, explicit_ws_url: Option<&str>) -> Result<String> {
    if let Some(ws) = explicit_ws_url
        && !ws.trim().is_empty()
    {
        if ws.starts_with("ws://") || ws.starts_with("wss://") {
            return Ok(ws.to_owned());
        }
        // Relative ws_url path against server_url
        let mut base =
            Url::parse(server_url).with_context(|| format!("invalid server URL: {server_url}"))?;
        let scheme = match base.scheme() {
            "https" => "wss",
            "http" => "ws",
            other => other,
        }
        .to_owned();
        base.set_scheme(&scheme)
            .map_err(|()| anyhow!("failed to set WS scheme on {server_url}"))?;
        let joined = base
            .join(ws)
            .with_context(|| format!("failed to resolve relative ws_url '{ws}'"))?;
        return Ok(joined.to_string());
    }

    let mut url =
        Url::parse(server_url).with_context(|| format!("invalid server URL: {server_url}"))?;
    let ws_scheme = match url.scheme() {
        "http" | "ws" => "ws",
        "https" | "wss" => "wss",
        other => bail!("unsupported server URL scheme: {other}"),
    };
    url.set_scheme(ws_scheme)
        .map_err(|()| anyhow!("failed to convert URL scheme for {server_url}"))?;

    let base_path = url.path().trim_end_matches('/');
    url.set_path(&format!("{base_path}/api/v1/agents/ws"));
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string())
}

pub fn build_enroll_url(server_url: &str) -> Result<String> {
    let mut url =
        Url::parse(server_url).with_context(|| format!("invalid server URL: {server_url}"))?;
    let base_path = url.path().trim_end_matches('/');
    url.set_path(&format!("{base_path}/api/v1/agents/enroll"));
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string())
}

fn format_authority(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn format_host_header(host: &str, port: u16, use_tls: bool) -> String {
    let default_port = if use_tls { 443 } else { 80 };
    if port == default_port {
        host.to_owned()
    } else {
        format_authority(host, port)
    }
}

fn parse_http_status_code(status_line: &str) -> Result<u16> {
    let mut parts = status_line.split_whitespace();
    let version = parts
        .next()
        .ok_or_else(|| anyhow!("malformed HTTP status line: {status_line}"))?;
    if !version.starts_with("HTTP/") {
        bail!("unexpected HTTP version in status line: {status_line}");
    }
    let code_str = parts
        .next()
        .ok_or_else(|| anyhow!("missing HTTP status code in: {status_line}"))?;
    code_str
        .parse::<u16>()
        .with_context(|| format!("invalid HTTP status code in: {status_line}"))
}

async fn read_http_headers<S: AsyncRead + Unpin>(
    stream: &mut S,
    max_header_bytes: usize,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];

    loop {
        if let Some(pos) = find_header_end(&buf) {
            let leftover = buf.split_off(pos + 4);
            buf.truncate(pos);
            return Ok((buf, leftover));
        }
        if buf.len() >= max_header_bytes {
            bail!("HTTP headers exceeded maximum size ({max_header_bytes} bytes)");
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            bail!("unexpected EOF while reading HTTP headers");
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut cursor = 0;

    while cursor < raw.len() {
        let line_end = raw[cursor..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| anyhow!("malformed chunked body: missing CRLF after chunk size"))?;
        let size_line = std::str::from_utf8(&raw[cursor..cursor + line_end])
            .context("invalid UTF-8 in chunk size line")?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16)
            .with_context(|| format!("invalid hex chunk size: {size_hex}"))?;
        cursor += line_end + 2;

        if chunk_len == 0 {
            break;
        }
        if cursor + chunk_len > raw.len() {
            bail!("truncated chunked body");
        }
        out.extend_from_slice(&raw[cursor..cursor + chunk_len]);
        cursor += chunk_len;
        if cursor + 2 <= raw.len() && &raw[cursor..cursor + 2] == b"\r\n" {
            cursor += 2;
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::extract::ws::WebSocketUpgrade;
    use axum::http::HeaderMap;
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use futures_util::{SinkExt, StreamExt};
    use osbx_code_proto::{EnrollRequest, EnrollResponse};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;
    use uuid::Uuid;

    /// Mock local HTTP CONNECT proxy that logs every tunneled authority and relays traffic,
    /// including to `127.0.0.1:<port>`.
    async fn spawn_mock_connect_proxy(
        reject_status: Option<&'static str>,
    ) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut client, _)) = listener.accept().await else {
                    break;
                };
                let hits_inner = Arc::clone(&hits_clone);
                tokio::spawn(async move {
                    let Ok((hdr_bytes, leftover)) = read_http_headers(&mut client, 8192).await
                    else {
                        return;
                    };
                    let hdr = String::from_utf8_lossy(&hdr_bytes);
                    let first_line = hdr.lines().next().unwrap_or("");
                    let mut parts = first_line.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let authority = parts.next().unwrap_or("");
                    if method != "CONNECT" || authority.is_empty() {
                        let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
                        return;
                    }
                    hits_inner.fetch_add(1, Ordering::SeqCst);

                    if let Some(status) = reject_status {
                        let _ = client
                            .write_all(format!("HTTP/1.1 {status}\r\n\r\n").as_bytes())
                            .await;
                        return;
                    }

                    let Ok(mut upstream) = TcpStream::connect(authority).await else {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                        return;
                    };
                    let _ = client
                        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await;
                    if !leftover.is_empty() {
                        let _ = upstream.write_all(&leftover).await;
                    }
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                });
            }
        });

        (addr, hits, handle)
    }

    #[tokio::test]
    async fn connect_tunnel_relays_tcp_to_loopback_target() {
        let (proxy_addr, hits, proxy_task) = spawn_mock_connect_proxy(None).await;

        let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_addr = echo_listener.local_addr().unwrap();
        let echo_task = tokio::spawn(async move {
            let (mut sock, _) = echo_listener.accept().await.unwrap();
            let mut buf = [0u8; 64];
            let n = sock.read(&mut buf).await.unwrap();
            sock.write_all(&buf[..n]).await.unwrap();
        });

        let proxy_url = format!("http://{proxy_addr}");
        let mut stream = connect_tunnel("127.0.0.1", echo_addr.port(), false, Some(&proxy_url))
            .await
            .unwrap();
        stream.write_all(b"ping-through-connect").await.unwrap();
        stream.flush().await.unwrap();

        let mut resp = [0u8; 64];
        let n = stream.read(&mut resp).await.unwrap();
        assert_eq!(&resp[..n], b"ping-through-connect");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        echo_task.abort();
        proxy_task.abort();
    }

    #[tokio::test]
    async fn enroll_http_post_and_websocket_work_through_connect_proxy_to_loopback() {
        let (proxy_addr, hits, proxy_task) = spawn_mock_connect_proxy(None).await;
        let expected_sandbox_id = Uuid::new_v4();
        let expected_token = "sbx_tok_test_value".to_owned();
        let expected_token_ws = expected_token.clone();

        let app = Router::new()
            .route(
                "/api/v1/agents/enroll",
                post(move |Json(req): Json<EnrollRequest>| async move {
                    assert_eq!(req.enrollment_token, "enroll_123");
                    Json(EnrollResponse {
                        sandbox_id: expected_sandbox_id,
                        sandbox_token: expected_token.clone(),
                        project_id: None,
                        ws_url: Some("/api/v1/agents/ws".to_owned()),
                    })
                }),
            )
            .route(
                "/api/v1/agents/ws",
                get(move |headers: HeaderMap, ws: WebSocketUpgrade| {
                    let expected_auth = format!("Bearer {}", expected_token_ws);
                    async move {
                        let auth = headers
                            .get(AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        assert_eq!(auth, expected_auth);
                        ws.on_upgrade(|mut socket| async move {
                            while let Some(Ok(msg)) = socket.next().await {
                                if socket.send(msg).await.is_err() {
                                    break;
                                }
                            }
                        })
                        .into_response()
                    }
                }),
            );

        let server_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            axum::serve(server_listener, app).await.unwrap();
        });

        let proxy_url = format!("http://{proxy_addr}");
        let server_url = format!("http://127.0.0.1:{}", server_addr.port());

        // 1. POST /api/v1/agents/enroll over CONNECT proxy targeting 127.0.0.1:<port>
        let enroll_url = build_enroll_url(&server_url).unwrap();
        let enroll_req = EnrollRequest {
            enrollment_token: "enroll_123".to_owned(),
            sandbox_name: "sbx-test".to_owned(),
            hostname: Some("sbx-host".to_owned()),
            workspace_path: "/workspace".to_owned(),
            project_hint: Some("osbx-code".to_owned()),
            agent_version: "0.1.0".to_owned(),
        };
        let http_resp = http_post_json(&enroll_url, &enroll_req, None, Some(&proxy_url))
            .await
            .unwrap();
        assert_eq!(http_resp.status, 200);
        let enrolled: EnrollResponse = serde_json::from_slice(&http_resp.body).unwrap();
        assert_eq!(enrolled.sandbox_id, expected_sandbox_id);

        // 2. WebSocket over CONNECT proxy targeting 127.0.0.1:<port>
        let ws_url = build_ws_url(&server_url, enrolled.ws_url.as_deref()).unwrap();
        let mut ws = connect_websocket(&ws_url, &enrolled.sandbox_token, Some(&proxy_url))
            .await
            .unwrap();
        ws.send(Message::Text("hello-ws".into())).await.unwrap();
        let reply = ws.next().await.unwrap().unwrap();
        assert_eq!(reply, Message::Text("hello-ws".into()));

        ws.send(Message::Binary(vec![1, 2, 3, 4].into()))
            .await
            .unwrap();
        let bin_reply = ws.next().await.unwrap().unwrap();
        assert_eq!(bin_reply, Message::Binary(vec![1, 2, 3, 4].into()));

        assert_eq!(hits.load(Ordering::SeqCst), 2);

        server_task.abort();
        proxy_task.abort();
    }

    #[tokio::test]
    async fn connect_tunnel_errors_on_non_200_proxy_response() {
        let (proxy_addr, _hits, proxy_task) = spawn_mock_connect_proxy(Some("403 Forbidden")).await;
        let proxy_url = format!("http://{proxy_addr}");

        let err = connect_tunnel("127.0.0.1", 4100, false, Some(&proxy_url))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("403 Forbidden"));

        proxy_task.abort();
    }

    #[test]
    fn build_urls_convert_http_and_https_cleanly() {
        assert_eq!(
            build_ws_url("http://127.0.0.1:4100", None).unwrap(),
            "ws://127.0.0.1:4100/api/v1/agents/ws"
        );
        assert_eq!(
            build_ws_url("https://code.example.com", None).unwrap(),
            "wss://code.example.com/api/v1/agents/ws"
        );
        assert_eq!(
            build_ws_url("https://code.example.com", Some("/api/v1/agents/ws")).unwrap(),
            "wss://code.example.com/api/v1/agents/ws"
        );
        assert_eq!(
            build_enroll_url("http://127.0.0.1:4100/").unwrap(),
            "http://127.0.0.1:4100/api/v1/agents/enroll"
        );
    }
}
