//! WebSocket connections. The handshake uses the request's URL, headers and auth (resolved by
//! `http::prepare`) and the TLS settings (extra CA, client certificates, "verify SSL"); after it,
//! messages go both ways until either side closes or the tab disconnects.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use tokio::sync::mpsc;
use tokio_tungstenite::Connector;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{self, Message};

use crate::http::Prepared;
use crate::model::{ClientCert, NetSettings};

/// A message payload.
#[derive(Clone, Debug, PartialEq)]
pub enum WsData {
    Text(String),
    Binary(Vec<u8>),
}

impl WsData {
    pub fn len(&self) -> usize {
        match self {
            WsData::Text(t) => t.len(),
            WsData::Binary(b) => b.len(),
        }
    }

    /// Text as is; binary as hex bytes.
    pub fn display(&self) -> String {
        match self {
            WsData::Text(t) => t.clone(),
            WsData::Binary(b) => b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" "),
        }
    }

    fn into_message(self) -> Message {
        match self {
            WsData::Text(t) => Message::text(t),
            WsData::Binary(b) => Message::binary(b),
        }
    }
}

/// What the UI asks the connection to do.
pub enum WsCmd {
    Send(WsData),
    Close,
}

/// What happened on the connection.
#[derive(Debug)]
pub enum WsEvent {
    /// The handshake succeeded: the URL connected to and the server's answer (101) headers.
    Connected { url: String, status: u16, headers: Vec<(String, String)> },
    Sent(WsData),
    Received(WsData),
    /// The connection ended. `by_server` is false when the user disconnected.
    Closed { code: Option<u16>, reason: String, by_server: bool },
    Error(String),
}

/// Headers the WebSocket handshake sets itself; a request header with one of these names is
/// left out instead of breaking the upgrade.
const HANDSHAKE_HEADERS: [&str; 8] =
    ["host", "connection", "upgrade", "sec-websocket-key", "sec-websocket-version", "sec-websocket-extensions", "content-length", "content-type"];

/// `http(s)://` → `ws(s)://`; `ws(s)://` stays.
pub fn ws_url(url: &str) -> String {
    let url = url.trim();
    if let Some(rest) = url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        url.to_string()
    }
}

/// Connects, then relays messages until the connection ends. Every outcome goes to `emit`; the
/// last event is always `Closed` or `Error`.
pub async fn run(p: Prepared, net: NetSettings, mut cmds: mpsc::UnboundedReceiver<WsCmd>, emit: impl Fn(WsEvent)) {
    if let Err(e) = session(p, &net, &mut cmds, &emit).await {
        emit(WsEvent::Error(e));
    }
}

async fn session(p: Prepared, net: &NetSettings, cmds: &mut mpsc::UnboundedReceiver<WsCmd>, emit: &impl Fn(WsEvent)) -> Result<(), String> {
    let url = ws_url(&p.url);
    if !url.starts_with("ws://") && !url.starts_with("wss://") {
        return Err(format!("'{url}' is not a WebSocket URL (ws:// or wss://)"));
    }
    let mut req = url.as_str().into_client_request().map_err(|e| format!("Invalid WebSocket URL '{url}': {e}"))?;
    for (k, v) in &p.headers {
        if HANDSHAKE_HEADERS.contains(&k.to_ascii_lowercase().as_str()) {
            continue;
        }
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|e| format!("Invalid header name '{k}': {e}"))?;
        let value = HeaderValue::from_str(v).map_err(|e| format!("Invalid value for header '{k}': {e}"))?;
        req.headers_mut().append(name, value);
    }
    let connector = if url.starts_with("wss://") { Some(Connector::Rustls(Arc::new(tls_config(net, &url, p.settings.verify_ssl)?))) } else { None };
    let connect = tokio_tungstenite::connect_async_tls_with_config(req, None, true, connector);
    let (stream, resp) = if p.settings.timeout_ms > 0 {
        tokio::time::timeout(Duration::from_millis(p.settings.timeout_ms), connect)
            .await
            .map_err(|_| format!("Connection timed out after {} ms", p.settings.timeout_ms))?
    } else {
        connect.await
    }
    .map_err(describe_error)?;
    let headers = resp.headers().iter().map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
    emit(WsEvent::Connected { url, status: resp.status().as_u16(), headers });

    let (mut sink, mut source) = stream.split();
    loop {
        tokio::select! {
            cmd = cmds.recv() => match cmd {
                Some(WsCmd::Send(data)) => {
                    sink.send(data.clone().into_message()).await.map_err(describe_error)?;
                    emit(WsEvent::Sent(data));
                }
                Some(WsCmd::Close) | None => {
                    let frame = CloseFrame { code: CloseCode::Normal, reason: "".into() };
                    let _ = sink.send(Message::Close(Some(frame))).await;
                    // Give the server a moment to answer the close frame.
                    let _ = tokio::time::timeout(Duration::from_secs(2), async {
                        while let Some(Ok(m)) = source.next().await {
                            if matches!(m, Message::Close(_)) {
                                break;
                            }
                        }
                    })
                    .await;
                    emit(WsEvent::Closed { code: Some(1000), reason: String::new(), by_server: false });
                    return Ok(());
                }
            },
            msg = source.next() => match msg {
                Some(Ok(Message::Text(t))) => emit(WsEvent::Received(WsData::Text(t.to_string()))),
                Some(Ok(Message::Binary(b))) => emit(WsEvent::Received(WsData::Binary(b.to_vec()))),
                // tungstenite answers pings itself.
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Ok(Message::Close(frame))) => {
                    let (code, reason) = match frame {
                        Some(f) => (Some(u16::from(f.code)), f.reason.to_string()),
                        None => (None, String::new()),
                    };
                    emit(WsEvent::Closed { code, reason, by_server: true });
                    return Ok(());
                }
                Some(Err(e)) => return Err(describe_error(e)),
                None => {
                    emit(WsEvent::Closed { code: None, reason: "Connection closed".into(), by_server: true });
                    return Ok(());
                }
            }
        }
    }
}

fn describe_error(e: tungstenite::Error) -> String {
    match e {
        tungstenite::Error::Http(resp) => {
            let status = resp.status();
            let body = resp.body().as_ref().map(|b| String::from_utf8_lossy(b).trim().to_string()).unwrap_or_default();
            let mut msg = format!("The server refused the WebSocket upgrade: {} {}", status.as_u16(), status.canonical_reason().unwrap_or(""));
            if !body.is_empty() {
                msg.push_str("\n\n");
                msg.push_str(&body.chars().take(2000).collect::<String>());
            }
            msg
        }
        tungstenite::Error::Io(e) => format!("Connection failed: {e}"),
        tungstenite::Error::Tls(e) => format!("TLS error: {e}"),
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => "Connection closed".into(),
        other => other.to_string(),
    }
}

/// rustls configuration for `wss://`: the system roots plus the extra CA from Settings, or no
/// verification at all when the request turns "Verify SSL" off; the client certificate for the
/// host, if one is configured.
fn tls_config(net: &NetSettings, url: &str, verify: bool) -> Result<rustls::ClientConfig, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions().map_err(|e| e.to_string())?;
    let builder = if verify {
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        if net.ca_enabled && !net.ca_path.trim().is_empty() {
            let path = net.ca_path.trim();
            let pem = std::fs::read(path).map_err(|e| format!("Cannot read CA certificates '{path}': {e}"))?;
            let mut added = 0;
            for cert in CertificateDer::pem_slice_iter(&pem) {
                let cert = cert.map_err(|e| format!("Invalid CA certificates in '{path}': {e}"))?;
                roots.add(cert).map_err(|e| format!("Invalid CA certificate in '{path}': {e}"))?;
                added += 1;
            }
            if added == 0 {
                return Err(format!("No certificate found in '{path}' (PEM expected)"));
            }
        }
        if roots.is_empty() {
            return Err("No trusted root certificates found on this system".into());
        }
        builder.with_root_certificates(roots)
    } else {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(NoVerify(provider)))
    };
    let cert = url::Url::parse(url).ok().and_then(|u| {
        let host = u.host_str()?.to_string();
        let port = u.port_or_known_default().unwrap_or(443);
        net.client_certs.iter().find(|c| c.enabled && c.matches(&host, port)).cloned()
    });
    match cert {
        Some(c) => {
            let (chain, key) = load_client_cert(&c)?;
            builder.with_client_auth_cert(chain, key).map_err(|e| format!("Invalid client certificate for {}: {e}", c.host.trim()))
        }
        None => Ok(builder.with_no_client_auth()),
    }
}

fn load_client_cert(c: &ClientCert) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), String> {
    let read = |path: &str, what: &str| std::fs::read(path.trim()).map_err(|e| format!("Cannot read client {what} '{}' for {}: {e}", path.trim(), c.host.trim()));
    let cert_pem = read(&c.cert_path, "certificate")?;
    let key_pem = if c.key_path.trim().is_empty() { cert_pem.clone() } else { read(&c.key_path, "key")? };
    let chain = CertificateDer::pem_slice_iter(&cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Invalid client certificate for {}: {e}", c.host.trim()))?;
    if chain.is_empty() {
        return Err(format!("No certificate found in '{}' (PEM expected)", c.cert_path.trim()));
    }
    let key = PrivateKeyDer::from_pem_slice(&key_pem).map_err(|e| format!("Invalid private key for {} (unencrypted PEM expected): {e}", c.host.trim()))?;
    Ok((chain, key))
}

/// Accepts any server certificate ("Verify SSL" off). Signatures are still checked, so the
/// handshake itself stays well-formed.
#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RequestSettings;

    #[test]
    fn http_urls_become_ws_urls() {
        assert_eq!(ws_url("https://x.io/socket"), "wss://x.io/socket");
        assert_eq!(ws_url(" http://localhost:8080/ws "), "ws://localhost:8080/ws");
        assert_eq!(ws_url("wss://x.io"), "wss://x.io");
        assert_eq!(WsData::Binary(vec![0, 255, 16]).display(), "00 ff 10");
    }

    fn prepared(url: String, headers: Vec<(String, String)>) -> Prepared {
        Prepared { method: crate::model::Method::Get, url, headers, body: crate::http::PreparedBody::None, settings: RequestSettings::default(), digest: None }
    }

    /// Echo server: answers every text message with "echo: <text>", reports the request headers
    /// it saw, and closes with 4000 when told "bye".
    #[allow(clippy::result_large_err)] // the handshake callback's signature is tungstenite's
    async fn echo_server(listener: tokio::net::TcpListener, seen: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>) {
        let (tcp, _) = listener.accept().await.unwrap();
        let cb = |req: &tungstenite::handshake::server::Request, resp: tungstenite::handshake::server::Response| {
            *seen.lock().unwrap() = req.headers().iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string())).collect();
            Ok(resp)
        };
        let mut ws = tokio_tungstenite::accept_hdr_async(tcp, cb).await.unwrap();
        while let Some(Ok(m)) = ws.next().await {
            match m {
                Message::Text(t) if t.as_str() == "bye" => {
                    ws.send(Message::Close(Some(CloseFrame { code: CloseCode::Library(4000), reason: "bye bye".into() }))).await.unwrap();
                }
                Message::Text(t) => ws.send(Message::text(format!("echo: {}", t.as_str()))).await.unwrap(),
                Message::Binary(b) => ws.send(Message::binary(b)).await.unwrap(),
                _ => {}
            }
        }
    }

    #[test]
    fn echo_round_trip_and_server_close() {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/chat", listener.local_addr().unwrap());
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            tokio::spawn(echo_server(listener, seen.clone()));

            let headers = vec![("Authorization".into(), "Bearer t0k".into()), ("Connection".into(), "keep-alive".into())];
            let (tx, rx) = mpsc::unbounded_channel();
            let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(run(prepared(url, headers), NetSettings::default(), rx, move |e| {
                let _ = ev_tx.send(e);
            }));
            match ev_rx.recv().await.unwrap() {
                WsEvent::Connected { url, status, .. } => {
                    assert!(url.starts_with("ws://127.0.0.1:"), "{url}");
                    assert_eq!(status, 101);
                }
                other => panic!("{other:?}"),
            }
            let seen = seen.lock().unwrap().clone();
            assert!(seen.iter().any(|(k, v)| k == "authorization" && v == "Bearer t0k"), "request headers go into the handshake");
            assert!(seen.iter().any(|(k, v)| k == "connection" && v.eq_ignore_ascii_case("upgrade")), "handshake headers are not overridden");

            tx.send(WsCmd::Send(WsData::Text("hi".into()))).unwrap();
            assert!(matches!(ev_rx.recv().await.unwrap(), WsEvent::Sent(WsData::Text(t)) if t == "hi"));
            assert!(matches!(ev_rx.recv().await.unwrap(), WsEvent::Received(WsData::Text(t)) if t == "echo: hi"));
            tx.send(WsCmd::Send(WsData::Binary(vec![1, 2, 3]))).unwrap();
            assert!(matches!(ev_rx.recv().await.unwrap(), WsEvent::Sent(_)));
            assert!(matches!(ev_rx.recv().await.unwrap(), WsEvent::Received(WsData::Binary(b)) if b == [1, 2, 3]));
            tx.send(WsCmd::Send(WsData::Text("bye".into()))).unwrap();
            assert!(matches!(ev_rx.recv().await.unwrap(), WsEvent::Sent(_)));
            match ev_rx.recv().await.unwrap() {
                WsEvent::Closed { code, reason, by_server } => assert_eq!((code, reason.as_str(), by_server), (Some(4000), "bye bye", true)),
                other => panic!("{other:?}"),
            }
            task.await.unwrap();
        });
    }

    #[test]
    fn client_disconnect_and_refused_upgrade() {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/", listener.local_addr().unwrap());
            tokio::spawn(echo_server(listener, Default::default()));
            let (tx, rx) = mpsc::unbounded_channel();
            let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
            tokio::spawn(run(prepared(url, vec![]), NetSettings::default(), rx, move |e| {
                let _ = ev_tx.send(e);
            }));
            assert!(matches!(ev_rx.recv().await.unwrap(), WsEvent::Connected { .. }));
            tx.send(WsCmd::Close).unwrap();
            assert!(matches!(ev_rx.recv().await.unwrap(), WsEvent::Closed { by_server: false, .. }));

            // A plain HTTP server refuses the upgrade.
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/", listener.local_addr().unwrap());
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let (mut s, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 6\r\n\r\nno way").await;
            });
            let (_tx, rx) = mpsc::unbounded_channel();
            let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
            tokio::spawn(run(prepared(url, vec![]), NetSettings::default(), rx, move |e| {
                let _ = ev_tx.send(e);
            }));
            match ev_rx.recv().await.unwrap() {
                WsEvent::Error(e) => assert!(e.contains("403"), "{e}"),
                other => panic!("{other:?}"),
            }
        });
    }
}
