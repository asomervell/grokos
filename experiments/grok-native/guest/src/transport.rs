//! Bounded HTTP/1.1 over verified guest TLS, using immutable image trust roots.

use alloc::{boxed::Box, format, string::String, vec, vec::Vec};
use core::cell::Cell;
use serde_json::Value;
use vibe_http::{
    dns,
    http::{self, Connector, Options, Request},
    url::{Scheme, Url},
};
use vibe_rt::{
    AsHandle,
    abi::rights,
    net::{self, SocketAddr, TcpStream},
    time::{Duration, Instant},
    tls,
};

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

struct SecureConnector {
    deadline: Instant,
}

impl Connector for SecureConnector {
    type Error = String;
    type Conn = Connection;

    fn connect(&mut self, url: &Url) -> Result<Self::Conn, String> {
        if url.scheme != Scheme::Https || url.port != 443 {
            return Err("Only HTTPS on port443 is allowed".into());
        }
        let time_left = self.deadline - Instant::now();
        if time_left.is_zero() {
            return Err("Service request timed out".into());
        }
        let mut resolver = net::Resolver::system();
        let queries = (dns::MAX_CNAME_HOPS + 1).saturating_mul(resolver.servers.len().max(1));
        if time_left < REQUEST_TIMEOUT / 2 {
            resolver.attempts = 1;
            resolver.timeout = resolver.timeout.min(time_left / queries as u32);
        }
        let addresses = resolver
            .resolve(&url.host)
            .map_err(|_| "Service DNS lookup failed")?;
        let mut tcp = None;
        for address in addresses {
            if let Ok(stream) =
                TcpStream::connect_deadline(SocketAddr::v4(address, 443), Some(self.deadline))
            {
                tcp = Some(stream);
                break;
            }
        }
        let mut tcp = tcp.ok_or("Cannot connect to the service")?;
        tcp.set_deadline(Some(self.deadline));
        let mut stream =
            tls::TlsStream::handshake(tcp, &url.host, tls::config_system_only(&[b"http/1.1"]))
                .map_err(|error| format!("Service TLS failed: {error:?}"))?;
        stream.set_deadline(Some(self.deadline));
        Ok(Connection {
            tls: Box::new(stream),
            deadline: Cell::new(self.deadline),
        })
    }
}

struct Connection {
    tls: Box<tls::TlsStream>,
    deadline: Cell<Instant>,
}

impl http::Conn for Connection {
    type Error = String;

    fn read(&mut self, bytes: &mut [u8]) -> Result<usize, String> {
        self.tls.set_deadline(Some(self.deadline.get()));
        self.tls
            .read(bytes)
            .map_err(|_| "Cannot read service response".into())
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.tls
            .write_all(bytes)
            .map_err(|_| "Cannot send service request".into())
    }
}

fn checked_url(value: &str) -> Result<Url, String> {
    if value.len() > 8192
        || value != value.trim()
        || value.chars().any(char::is_control)
        || !value.starts_with("https://")
        || value.contains('@')
        || value.contains('#')
    {
        return Err("Invalid service URL".into());
    }
    let url = Url::parse(value).map_err(|_| "Invalid service URL")?;
    if url.scheme != Scheme::Https || url.port != 443 {
        return Err("Only secure service URLs are allowed".into());
    }
    Ok(url)
}

pub fn post_json(
    url: &str,
    headers: &[(String, String)],
    value: &Value,
) -> Result<Response, String> {
    post_json_until(url, headers, value, Instant::after(REQUEST_TIMEOUT))
}

pub(crate) fn post_json_until(
    url: &str,
    headers: &[(String, String)],
    value: &Value,
    deadline: Instant,
) -> Result<Response, String> {
    let url = checked_service_url(url)?;
    let body = serde_json::to_vec(value).map_err(|_| "Cannot encode service request")?;
    let mut request = Request::post(url, "application/json", body);
    request.headers.extend_from_slice(headers);
    fetch(request, 4 * 1024 * 1024, deadline)
}

fn checked_service_url(value: &str) -> Result<Url, String> {
    let url = checked_url(value)?;
    if url.host != "api2.cursor.sh" {
        return Err("Credential request origin is not allowed".into());
    }
    Ok(url)
}

const CONNECT_JSON: &str = "application/connect+json";
const MAX_WATCH_FRAME: usize = 1024 * 1024;

pub(crate) struct WatchResponse(http::Response<Connection>);

pub(crate) enum WatchEnvelope {
    Message(Value),
    End,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WatchError {
    Credentials,
    Connection,
    Http(u16),
    ContentType,
    Interrupted,
    InvalidFrame,
    Rejected,
}

impl WatchError {
    pub(crate) fn summary(&self) -> String {
        match self {
            Self::Credentials => "credentials".into(),
            Self::Connection => "connection".into(),
            Self::Http(status) => format!("HTTP {status}"),
            Self::ContentType => "content type".into(),
            Self::Interrupted => "interrupted".into(),
            Self::InvalidFrame => "invalid frame".into(),
            Self::Rejected => "server ended with an error".into(),
        }
    }
}

pub(crate) fn open_watch(
    url: &str,
    mut headers: Vec<(String, String)>,
    request: &Value,
    deadline: Instant,
) -> Result<WatchResponse, WatchError> {
    let result = open_watch_request(url, &headers, request, deadline);
    wipe_authorization(&mut headers);
    result
}

fn open_watch_request(
    url: &str,
    headers: &[(String, String)],
    value: &Value,
    deadline: Instant,
) -> Result<WatchResponse, WatchError> {
    let url = checked_service_url(url).map_err(|_| WatchError::Connection)?;
    let body = serde_json::to_vec(value).map_err(|_| WatchError::InvalidFrame)?;
    let mut envelope = Vec::with_capacity(5 + body.len());
    envelope.push(0);
    envelope.extend_from_slice(&(body.len() as u32).to_be_bytes());
    envelope.extend_from_slice(&body);
    let mut request = Request::post(url, CONNECT_JSON, envelope);
    request.headers.extend_from_slice(headers);
    request.headers.push(("Accept".into(), CONNECT_JSON.into()));
    request
        .headers
        .push(("Connect-Accept-Encoding".into(), "identity".into()));
    let incoming = open(request, deadline).map_err(|_| WatchError::Connection)?;
    if incoming.head.status != 200 {
        return Err(WatchError::Http(incoming.head.status));
    }
    let mime = incoming
        .head
        .header("content-type")
        .and_then(|value| value.split(';').next());
    if !mime.is_some_and(|value| value.trim().eq_ignore_ascii_case(CONNECT_JSON)) {
        return Err(WatchError::ContentType);
    }
    Ok(WatchResponse(incoming))
}

impl WatchResponse {
    /// A duplicate socket handle can cancel an in-flight read when watch scope changes.
    pub(crate) fn cancellation_socket(&self) -> Option<TcpStream> {
        let handle = self.0.conn().tls.as_handle().duplicate(rights::SAME).ok()?;
        Some(TcpStream::from_handle(handle))
    }

    pub(crate) fn next(&mut self, deadline: Instant) -> Result<WatchEnvelope, WatchError> {
        self.0.conn().deadline.set(deadline);
        read_envelope(|bytes| self.0.read(bytes).map_err(|_| WatchError::Interrupted))
    }
}

pub(crate) struct GatewayResponse(http::Response<Connection>);

impl GatewayResponse {
    pub(crate) fn cancellation_socket(&self) -> Option<TcpStream> {
        let handle = self.0.conn().tls.as_handle().duplicate(rights::SAME).ok()?;
        Some(TcpStream::from_handle(handle))
    }

    pub(crate) fn read(
        &mut self,
        bytes: &mut [u8],
        deadline: Instant,
    ) -> Result<usize, WatchError> {
        self.0.conn().deadline.set(deadline);
        self.0.read(bytes).map_err(|_| WatchError::Interrupted)
    }
}

fn gateway_url(base: &str, path: &str) -> Result<Url, WatchError> {
    let base = checked_url(base).map_err(|_| WatchError::Connection)?;
    if !base.host.ends_with(".cursorvm.com") || base.path.contains('?') {
        return Err(WatchError::Connection);
    }
    checked_url(&format!(
        "https://{}{}{path}",
        base.host,
        base.path.trim_end_matches('/')
    ))
    .map_err(|_| WatchError::Connection)
}

pub(crate) fn open_gateway_events(
    base: &str,
    headers: &[(String, String)],
    deadline: Instant,
) -> Result<GatewayResponse, WatchError> {
    let mut request = Request::get(gateway_url(base, "/events")?);
    request.headers.extend_from_slice(headers);
    request
        .headers
        .push(("Accept".into(), "text/event-stream".into()));
    let response = open(request, deadline).map_err(|_| WatchError::Connection)?;
    if response.head.status != 200 {
        return Err(WatchError::Http(response.head.status));
    }
    if !response
        .head
        .header("content-type")
        .and_then(|mime| mime.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
    {
        return Err(WatchError::ContentType);
    }
    Ok(GatewayResponse(response))
}

pub(crate) fn open_gateway_tail(
    base: &str,
    headers: &[(String, String)],
    selection: &Value,
    deadline: Instant,
) -> Result<(), WatchError> {
    let body = serde_json::to_vec(selection).map_err(|_| WatchError::InvalidFrame)?;
    let mut request = Request::post(
        gateway_url(base, "/api/openAgentTail")?,
        "application/json",
        body,
    );
    request.headers.extend_from_slice(headers);
    let response = open(request, deadline).map_err(|_| WatchError::Connection)?;
    if response.head.status != 200 {
        return Err(WatchError::Http(response.head.status));
    }
    // The canonical transcript handles initial history. This request binds the
    // gateway's live tail, so the response body need not be read into memory.
    Ok(())
}

fn read_envelope(
    mut read: impl FnMut(&mut [u8]) -> Result<usize, WatchError>,
) -> Result<WatchEnvelope, WatchError> {
    fn read_exact(
        read: &mut impl FnMut(&mut [u8]) -> Result<usize, WatchError>,
        mut bytes: &mut [u8],
    ) -> Result<(), WatchError> {
        while !bytes.is_empty() {
            let count = read(bytes)?;
            if count == 0 {
                return Err(WatchError::Interrupted);
            }
            bytes = &mut bytes[count..];
        }
        Ok(())
    }

    let mut header = [0; 5];
    read_exact(&mut read, &mut header)?;
    let [flags, a, b, c, d] = header;
    let size = u32::from_be_bytes([a, b, c, d]) as usize;
    if !matches!(flags, 0 | 2) || size > MAX_WATCH_FRAME {
        return Err(WatchError::InvalidFrame);
    }
    let mut body = vec![0; size];
    read_exact(&mut read, &mut body)?;
    let value: Value = serde_json::from_slice(&body).map_err(|_| WatchError::InvalidFrame)?;
    if !value.is_object() {
        return Err(WatchError::InvalidFrame);
    }
    if flags == 0 {
        return Ok(WatchEnvelope::Message(value));
    }
    if value.get("error").is_some() {
        return Err(WatchError::Rejected);
    }
    Ok(WatchEnvelope::End)
}

pub(crate) fn wipe_authorization(headers: &mut [(String, String)]) {
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("authorization") {
            let mut bytes = core::mem::take(value).into_bytes();
            vibe_rt::secret::wipe(&mut bytes);
        }
    }
}

pub fn get_bytes(url: &str, limit: usize, deadline: Instant) -> Result<Vec<u8>, String> {
    let url = checked_url(url)?;
    let allowed = url.host == "storage.googleapis.com"
        || url.host.ends_with(".storage.googleapis.com")
        || url.host.ends_with(".amazonaws.com")
        || url.host == "cursor.com"
        || url.host.ends_with(".cursor.com")
        || url.host.ends_with(".cursor.sh");
    if !allowed {
        return Err("File download origin is not allowed".into());
    }
    let response = fetch(Request::get(url), limit, deadline)?;
    if response.status != 200 {
        return Err(format!("File download failed (HTTP {})", response.status));
    }
    Ok(response.body)
}

fn fetch(request: Request, limit: usize, deadline: Instant) -> Result<Response, String> {
    let mut response = open(request, deadline)?;
    let body = response
        .read_to_end(limit)
        .map_err(|_| "Cannot read bounded service response")?;
    Ok(Response {
        status: response.head.status,
        headers: response.head.headers.clone(),
        body,
    })
}

fn open(request: Request, deadline: Instant) -> Result<http::Response<Connection>, String> {
    let mut connector = SecureConnector { deadline };
    http::fetch(
        &mut connector,
        request,
        &Options {
            follow_redirects: false,
            max_redirects: 0,
        },
        "vibeOS-Grok-Native/0.1.0",
        &mut |_| {},
    )
    .map_err(|error| format!("Service HTTP failed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::VecDeque;
    #[test]
    fn credentials_never_use_insecure_or_ambiguous_urls() {
        for url in [
            "http://api2.cursor.sh/",
            "https://x@api2.cursor.sh/",
            "https://api2.cursor.sh:8443/",
            "https://api2.cursor.sh/#x",
            " https://api2.cursor.sh/",
            "https://api2.cursor.sh/\n",
        ] {
            assert!(checked_url(url).is_err(), "{url}");
        }
        assert!(checked_url("https://api2.cursor.sh/auth/poll").is_ok());
        assert!(checked_service_url("https://cursor.sh/").is_err());
        assert!(gateway_url("https://instance.cursorvm.com", "/events").is_ok());
        assert!(gateway_url("https://cursorvm.com.example.com", "/events").is_err());
        assert!(gateway_url("https://instance.cursorvm.com:8443", "/events").is_err());
        assert!(gateway_url("https://api2.cursor.sh", "/events").is_err());
    }

    #[test]
    fn connect_watch_accepts_fragmented_messages_and_a_clean_end() {
        let message = br#"{"heartbeat":{"serverTimeMs":"42"}}"#;
        let mut wire = vec![0];
        wire.extend_from_slice(&(message.len() as u32).to_be_bytes());
        wire.extend_from_slice(message);
        wire.extend_from_slice(b"\x02\x00\x00\x00\x02{}");
        let mut position = 0;
        let mut read = |bytes: &mut [u8]| {
            let count = bytes.len().min(2).min(wire.len() - position);
            bytes[..count].copy_from_slice(&wire[position..position + count]);
            position += count;
            Ok(count)
        };
        assert!(
            matches!(read_envelope(&mut read), Ok(WatchEnvelope::Message(value)) if value["heartbeat"]["serverTimeMs"] == "42")
        );
        assert!(matches!(read_envelope(&mut read), Ok(WatchEnvelope::End)));
    }

    #[test]
    fn chunked_http_yields_a_watch_frame_while_the_stream_is_open() {
        struct Fixture(VecDeque<Vec<u8>>);
        impl http::Conn for Fixture {
            type Error = ();

            fn read(&mut self, out: &mut [u8]) -> Result<usize, Self::Error> {
                let front = self.0.front_mut().ok_or(())?;
                let count = out.len().min(front.len());
                out[..count].copy_from_slice(&front[..count]);
                front.drain(..count);
                if front.is_empty() {
                    self.0.pop_front();
                }
                Ok(count)
            }

            fn write_all(&mut self, _: &[u8]) -> Result<(), Self::Error> {
                Ok(())
            }
        }

        struct LocalHttp(Option<Fixture>);
        impl http::Connector for LocalHttp {
            type Error = ();
            type Conn = Fixture;

            fn connect(&mut self, _: &Url) -> Result<Self::Conn, Self::Error> {
                self.0.take().ok_or(())
            }
        }

        let first_body = br#"{"rows":{"entries":[]}}"#;
        let mut first_envelope = vec![0];
        first_envelope.extend_from_slice(&(first_body.len() as u32).to_be_bytes());
        first_envelope.extend_from_slice(first_body);
        let mut http_parts = VecDeque::from([b"HTTP/1.1 200 OK\r\nContent-Type: application/connect+json\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec()]);
        for part in [&first_envelope[..3], &first_envelope[3..]] {
            let mut chunk = format!("{:x}\r\n", part.len()).into_bytes();
            chunk.extend_from_slice(part);
            chunk.extend_from_slice(b"\r\n");
            http_parts.push_back(chunk);
        }
        // No EOF, second envelope or chunk terminator is available yet.
        let mut http = LocalHttp(Some(Fixture(http_parts)));
        let request = Request::get(checked_url("https://api2.cursor.sh/watch").unwrap());
        let mut response = http::fetch(
            &mut http,
            request,
            &Options::default(),
            "fixture",
            &mut |_| {},
        )
        .unwrap();
        let first = read_envelope(|out| response.read(out).map_err(|_| WatchError::Interrupted));
        assert!(
            matches!(first, Ok(WatchEnvelope::Message(value)) if value["rows"]["entries"] == serde_json::json!([]))
        );
    }

    #[test]
    fn connect_watch_bounds_frames_and_keeps_service_errors_private() {
        let cases: [(&[u8], WatchError); 5] = [
            (b"\x00\xff\xff\xff\xff", WatchError::InvalidFrame),
            (b"\x01\x00\x00\x00\x02{}", WatchError::InvalidFrame),
            (b"\x00\x00\x00\x00\x03{}", WatchError::Interrupted),
            (b"\x00\x00\x00\x00\x02[]", WatchError::InvalidFrame),
            (b"\x02\x00\x00\x00\x0c{\"error\":{}}", WatchError::Rejected),
        ];
        for (mut fixture, wanted) in cases {
            let result = read_envelope(|bytes| {
                let count = bytes.len().min(fixture.len());
                bytes[..count].copy_from_slice(&fixture[..count]);
                fixture = &fixture[count..];
                Ok(count)
            });
            assert!(matches!(result, Err(actual) if actual == wanted));
        }
    }
}
