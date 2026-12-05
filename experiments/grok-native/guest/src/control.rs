//! Bounded local control and explicit file transfer for the Mac window viewer.

use alloc::{
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use serde_json::{Value, json};
use vibe_rt::{
    fs::{self, File},
    net::{TcpListener, TcpStream},
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::model::{AppState, BotHarness};

const ROOT: &str = "/data/Transfer";
const MAX_FILE: usize = 8 * 1024 * 1024;
const MAX_HEADER: usize = 8192;

/// Contains no account credentials, conversation titles, or transcript contents.
#[derive(Default)]
pub struct PublicState {
    pub login_url: String,
    pub browser_request_id: u64,
    pub authenticated: bool,
    pub account_loaded: bool,
    pub account_loading: bool,
    pub saved_accounts: usize,
    pub team_members: usize,
    pub conversations: usize,
    pub conversation_previews: usize,
    pub bot_avatars: usize,
    pub box_bots: usize,
    pub temporal_bots: usize,
    pub selected_bot_harness: Option<BotHarness>,
    pub preview_failures: u64,
    pub messages: usize,
    pub transcript_loaded: bool,
    pub assistant_messages: usize,
    pub roster_checks: u64,
    pub sidebar_checks: u64,
    pub pinned_bots: usize,
    pub bot_sections: usize,
    pub transcript_checks: u64,
    pub stream_connected: bool,
    pub stream_connections: u64,
    pub stream_scoped_connections: u64,
    pub default_cursor_trials: u64,
    pub default_cursor_rejections: u64,
    pub stream_frames: u64,
    pub stream_data_frames: u64,
    pub stream_selected_frames: u64,
    pub stream_failures: u64,
    pub stream_last_error: String,
    pub reply_updates: u64,
    pub reply_bodies: u64,
    pub reply_replay_rows: u64,
    pub reply_inline_decoded: u64,
    pub reply_interim_rows: u64,
    pub reply_inline_deferred: u64,
    pub reply_inline_superseded: u64,
    pub reply_interim_updates: u64,
    pub reply_revisions: u64,
    pub inline_reply_updates: u64,
    pub turn_failures: u64,
    pub activity_loaded: bool,
    pub activity_routines: Option<usize>,
    pub gateway_status: &'static str,
    pub gateway_reply_rows: u64,
    pub gateway_interim_rows: u64,
    pub gateway_reply_revisions: u64,
    pub busy: bool,
    pub status: String,
}

impl PublicState {
    pub(crate) fn observe(&mut self, state: &AppState) {
        self.authenticated = state.authenticated;
        self.account_loaded = state.account.is_some();
        self.account_loading = state.account_loading;
        self.saved_accounts = state.saved_accounts.len();
        self.team_members = state
            .account
            .as_ref()
            .map_or(0, |account| account.team_members.len());
        self.conversations = state.conversations.len();
        self.box_bots = state
            .conversations
            .iter()
            .filter(|bot| bot.harness == BotHarness::Box)
            .count();
        self.temporal_bots = state
            .conversations
            .iter()
            .filter(|bot| bot.harness == BotHarness::Temporal)
            .count();
        self.selected_bot_harness = selected_harness(state);
        self.conversation_previews = state
            .conversations
            .iter()
            .filter(|bot| bot.preview.is_some())
            .count();
        self.bot_avatars = state
            .conversations
            .iter()
            .filter(|bot| bot.avatar.color.is_some() || bot.avatar.shape.is_some())
            .count();
        self.messages = state.messages.len();
        self.transcript_loaded = state.transcript_loaded;
        (self.pinned_bots, self.bot_sections) = state.sidebar.as_ref().map_or((0, 0), |sidebar| {
            (sidebar.pinned_agent_ids.len(), sidebar.sections.len())
        });
        self.assistant_messages = state
            .messages
            .iter()
            .filter(|row| row.role == "assistant")
            .count();
        self.activity_loaded = state.activity.is_some();
        self.activity_routines = state
            .activity
            .as_ref()
            .and_then(|activity| activity.routines.as_ref())
            .map(Vec::len);
        self.busy = state.busy;
        self.status = state.status.clone();
    }
}

pub(crate) fn selected_harness(state: &AppState) -> Option<BotHarness> {
    let selected = state.selected_conversation.as_deref()?;
    state
        .conversations
        .iter()
        .find(|bot| bot.id == selected)
        .map(|bot| bot.harness)
}

/// Start one bounded connection at a time on the QEMU-forwarded guest control port.
pub fn start(shared: Arc<Mutex<PublicState>>) -> Result<(), String> {
    fs::create_dir_all(ROOT).map_err(|_| String::from("Cannot prepare Transfer"))?;
    let listener = TcpListener::bind("0.0.0.0:4827")
        .map_err(|_| String::from("Cannot bind native client control port"))?;
    vibe_rt::thread::spawn(move || {
        loop {
            let Ok((mut stream, _)) = listener.accept() else {
                vibe_rt::thread::sleep(Duration::from_millis(100));
                continue;
            };
            stream.set_read_timeout(Some(Duration::from_secs(8)));
            stream.set_write_timeout(Some(Duration::from_secs(8)));
            stream.set_deadline(Some(Instant::after(Duration::from_secs(60))));
            if let Err((status, message)) = handle(&mut stream, &shared) {
                let body = json!({"error":message}).to_string();
                let _ = response(&mut stream, status, "application/json", body.as_bytes());
            }
        }
    })
    .map_err(|_| String::from("Cannot start native client control service"))?;
    Ok(())
}

type Failure = (u16, &'static str);

struct Request {
    method: String,
    target: String,
    length: usize,
    prefix: Vec<u8>,
}

fn handle(stream: &mut TcpStream, shared: &Arc<Mutex<PublicState>>) -> Result<(), Failure> {
    let request = read_request(stream)?;
    match (request.method.as_str(), request.target.as_str()) {
        ("GET", "/status") => {
            let body = public_status(shared).to_string();
            response(stream, 200, "application/json", body.as_bytes())
        }
        ("GET", "/auth-url") => {
            let body = {
                let state = shared.lock();
                json!({"url":state.login_url,"requestId":state.browser_request_id})
            }
            .to_string();
            response(stream, 200, "application/json", body.as_bytes())
        }
        ("GET", "/files") => {
            let body = json!({"names":file_names()?}).to_string();
            response(stream, 200, "application/json", body.as_bytes())
        }
        ("POST", target) if target.starts_with("/upload?") => upload(stream, request),
        ("GET", target) if target.starts_with("/download?") => download(stream, target),
        _ => Err((404, "Unknown native client endpoint")),
    }
}

fn public_status(shared: &Arc<Mutex<PublicState>>) -> Value {
    let state = shared.lock();
    let mut value = json!({"authenticated":state.authenticated,"busy":state.busy,
        "conversations":state.conversations,"messages":state.messages,
        "account_loaded":state.account_loaded,"account_loading":state.account_loading,
        "saved_accounts":state.saved_accounts,"team_members":state.team_members,
        "transcript_loaded":state.transcript_loaded,
        "conversation_previews":state.conversation_previews,"bot_avatars":state.bot_avatars,
        "preview_failures":state.preview_failures,
        "assistant_messages":state.assistant_messages,"stream_connected":state.stream_connected,
        "stream_connections":state.stream_connections,"stream_frames":state.stream_frames,
        "stream_scoped_connections":state.stream_scoped_connections,
        "stream_data_frames":state.stream_data_frames,"stream_selected_frames":state.stream_selected_frames,
        "stream_failures":state.stream_failures,"stream_last_error":state.stream_last_error,
        "reply_updates":state.reply_updates,"inline_reply_updates":state.inline_reply_updates,
        "reply_bodies":state.reply_bodies,"reply_replay_rows":state.reply_replay_rows,
        "reply_inline_decoded":state.reply_inline_decoded,"reply_inline_deferred":state.reply_inline_deferred,
        "reply_interim_rows":state.reply_interim_rows,
        "reply_inline_superseded":state.reply_inline_superseded,
        "reply_interim_updates":state.reply_interim_updates,"reply_revisions":state.reply_revisions,
        "turn_failures":state.turn_failures,
        "roster_checks":state.roster_checks,"transcript_checks":state.transcript_checks,
        "sidebar_checks":state.sidebar_checks,"pinned_bots":state.pinned_bots,"bot_sections":state.bot_sections,
        "status":state.status.chars().take(256).collect::<String>()});
    value["box_bots"] = json!(state.box_bots);
    value["temporal_bots"] = json!(state.temporal_bots);
    value["selected_bot_harness"] = json!(match state.selected_bot_harness {
        Some(BotHarness::Box) => Some("box"),
        Some(BotHarness::Temporal) => Some("temporal"),
        Some(BotHarness::Unsupported) => Some("unsupported"),
        None => None,
    });
    value["activity_loaded"] = json!(state.activity_loaded);
    value["activity_routines"] = json!(state.activity_routines);
    value["gateway_status"] = json!(state.gateway_status);
    value["gateway_reply_rows"] = json!(state.gateway_reply_rows);
    value["gateway_interim_rows"] = json!(state.gateway_interim_rows);
    value["gateway_reply_revisions"] = json!(state.gateway_reply_revisions);
    value["default_cursor_trials"] = json!(state.default_cursor_trials);
    value["default_cursor_rejections"] = json!(state.default_cursor_rejections);
    drop(state);
    if let Ok(system) = vibe_rt::sysinfo::system() {
        value["memory"] = json!({"total_ram":system.total_ram,"free_ram":system.free_ram,
            "used_ram":system.total_ram.saturating_sub(system.free_ram),
            "kernel_heap":system.kernel_heap,"process_count":system.process_count,
            "thread_count":system.thread_count,"uptime_ns":system.uptime_ns,
            "cpu_count":system.cpu_count,"channel_bytes":system.channel_bytes});
    }
    if let Ok(processes) = vibe_rt::sysinfo::processes() {
        let selected: Vec<Value> = processes
            .iter()
            .filter_map(|process| {
                let name = vibe_rt::sysinfo::name_str(&process.name);
                matches!(name, "init" | "grok" | "grok-native" | "grok-window").then(|| {
                    json!({
                "name":name,"pid":process.pid,"resident_bytes":process.mem_bytes,
                "private_bytes":process.private_bytes,"shared_bytes":process.shared_bytes,
                "pss_bytes":process.pss_bytes,"threads":process.threads,"cpu_ns":process.cpu_ns})
                })
            })
            .collect();
        value["processes"] = json!(selected);
    }
    value
}

fn read_request(stream: &mut TcpStream) -> Result<Request, Failure> {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let count = stream
            .read(&mut chunk)
            .map_err(|_| (400, "Cannot read request"))?;
        if count == 0 {
            return Err((400, "Incomplete request"));
        }
        bytes.extend_from_slice(&chunk[..count]);
        if let Some(end) = bytes.windows(4).position(|value| value == b"\r\n\r\n") {
            if end + 4 > MAX_HEADER {
                return Err((431, "Request headers are too large"));
            }
            let (method, target, length) = parse_header(&bytes[..end])?;
            let prefix = bytes[end + 4..].to_vec();
            if prefix.len() > length {
                return Err((400, "Request size does not match"));
            }
            return Ok(Request {
                method,
                target,
                length,
                prefix,
            });
        }
        if bytes.len() > MAX_HEADER {
            return Err((431, "Request headers are too large"));
        }
    }
}

fn parse_header(bytes: &[u8]) -> Result<(String, String, usize), Failure> {
    let header = core::str::from_utf8(bytes).map_err(|_| (400, "Invalid request headers"))?;
    let mut lines = header.split("\r\n");
    let mut first = lines.next().unwrap_or("").split_whitespace();
    let method = first.next().ok_or((400, "Missing request method"))?;
    let target = first.next().ok_or((400, "Missing request target"))?;
    if !matches!(method, "GET" | "POST")
        || !target.starts_with('/')
        || target.len() > 2048
        || !matches!(first.next(), Some("HTTP/1.1" | "HTTP/1.0"))
        || first.next().is_some()
    {
        return Err((400, "Invalid request line"));
    }
    let mut length = None;
    for line in lines {
        let (key, value) = line
            .split_once(':')
            .ok_or((400, "Invalid request header"))?;
        // Browser-generated requests must use the origin-checked WebSocket bridge.
        // The trusted local bridge never sends Origin to this guest-only service.
        if key.eq_ignore_ascii_case("origin") {
            return Err((
                403,
                "Browser requests cannot access the guest control service",
            ));
        }
        if key.eq_ignore_ascii_case("transfer-encoding") {
            return Err((400, "Chunked requests are not supported"));
        }
        if key.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err((400, "Duplicate request length"));
            }
            length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| (400, "Invalid request length"))?,
            );
        }
    }
    let length = length.unwrap_or(0);
    if length > MAX_FILE {
        return Err((413, "File exceeds 8 MiB"));
    }
    if method == "POST"
        && !header
            .lines()
            .any(|line| line.to_ascii_lowercase().starts_with("content-length:"))
    {
        return Err((411, "A request length is required"));
    }
    if method == "GET" && length != 0 {
        return Err((400, "GET requests cannot have a body"));
    }
    Ok((method.to_string(), target.to_string(), length))
}

fn file_names() -> Result<Vec<String>, Failure> {
    let directory = fs::read_dir(ROOT).map_err(|_| (500, "Cannot list Transfer"))?;
    let mut names = Vec::new();
    for item in directory.take(512) {
        let item = item.map_err(|_| (500, "Cannot inspect Transfer"))?;
        if item.is_file() && item.size <= MAX_FILE as u64 && valid_name(&item.name) {
            names.push(item.name);
        }
    }
    names.sort();
    Ok(names)
}

fn upload(stream: &mut TcpStream, request: Request) -> Result<(), Failure> {
    let name = query_name(&request.target)?;
    let path = fs::path::join(ROOT, &name);
    let file = File::create_new(&path).map_err(|error| {
        if error == vibe_rt::Error::ALREADY_EXISTS {
            (409, "A file with that name already exists in Transfer")
        } else {
            (500, "Cannot create the transferred file")
        }
    })?;
    let mut guard = Incoming {
        path,
        committed: false,
    };
    file.write_all(&request.prefix)
        .map_err(|_| (500, "Cannot write the transferred file"))?;
    let mut remaining = request.length - request.prefix.len();
    let mut chunk = [0_u8; 16 * 1024];
    while remaining != 0 {
        let count = stream
            .read(&mut chunk[..remaining.min(16 * 1024)])
            .map_err(|_| (400, "Upload ended early"))?;
        if count == 0 {
            return Err((400, "Upload ended early"));
        }
        file.write_all(&chunk[..count])
            .map_err(|_| (500, "Cannot write the transferred file"))?;
        remaining -= count;
    }
    file.sync_all()
        .map_err(|_| (500, "Cannot finish the transferred file"))?;
    drop(file);
    guard.committed = true;
    response(stream, 200, "application/json", b"{\"complete\":true}")
}

struct Incoming {
    path: String,
    committed: bool,
}
impl Drop for Incoming {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn download(stream: &mut TcpStream, target: &str) -> Result<(), Failure> {
    let name = query_name(target)?;
    let path = fs::path::join(ROOT, &name);
    let file = File::open(&path).map_err(|_| (404, "The transferred file was not found"))?;
    let metadata = file
        .metadata()
        .map_err(|_| (500, "Cannot inspect the transferred file"))?;
    if !metadata.is_file() || metadata.len() > MAX_FILE as u64 {
        return Err((400, "Choose a regular file up to 8 MiB"));
    }
    response_header(
        stream,
        200,
        "application/octet-stream",
        metadata.len() as usize,
    )?;
    let mut remaining = metadata.len() as usize;
    let mut chunk = [0_u8; 16 * 1024];
    while remaining != 0 {
        let count = remaining.min(chunk.len());
        file.read_exact(&mut chunk[..count])
            .map_err(|_| (500, "The transferred file changed"))?;
        stream
            .write_all(&chunk[..count])
            .map_err(|_| (500, "Download disconnected"))?;
        remaining -= count;
    }
    Ok(())
}

fn query_name(target: &str) -> Result<String, Failure> {
    let query = target
        .split_once('?')
        .ok_or((400, "A file name is required"))?
        .1;
    let encoded = query
        .strip_prefix("name=")
        .filter(|value| !value.contains('&'))
        .ok_or((400, "A single file name is required"))?;
    let mut decoded = Vec::new();
    let mut bytes = encoded.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'%' => {
                let high = bytes
                    .next()
                    .and_then(hex)
                    .ok_or((400, "Invalid file name encoding"))?;
                let low = bytes
                    .next()
                    .and_then(hex)
                    .ok_or((400, "Invalid file name encoding"))?;
                decoded.push(high * 16 + low);
            }
            b'+' => decoded.push(b' '),
            value => decoded.push(value),
        }
        if decoded.len() > 120 {
            return Err((400, "File name is too long"));
        }
    }
    let name = String::from_utf8(decoded).map_err(|_| (400, "File name is not UTF-8"))?;
    if !valid_name(&name) {
        return Err((400, "Choose a visible file name without path components"));
    }
    Ok(name)
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.starts_with('.')
        && name.trim() == name
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

fn response_header(
    stream: &mut TcpStream,
    status: u16,
    mime: &str,
    length: usize,
) -> Result<(), Failure> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {mime}\r\nContent-Length: {length}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n"
    );
    stream
        .write_all(header.as_bytes())
        .map_err(|_| (500, "Cannot send response"))
}

fn response(stream: &mut TcpStream, status: u16, mime: &str, body: &[u8]) -> Result<(), Failure> {
    response_header(stream, status, mime, body.len())?;
    stream
        .write_all(body)
        .map_err(|_| (500, "Cannot send response"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_name_decoding_rejects_traversal_and_control_characters() {
        assert_eq!(
            query_name("/upload?name=R%C3%A9sum%C3%A9+final.txt").unwrap(),
            "Résumé final.txt"
        );
        for target in [
            "/upload?name=..%2Fsecret",
            "/upload?name=%2Ehidden",
            "/upload?name=a%00b",
            "/upload?name=a%5Cb",
            "/upload?name=a&name=b",
            "/upload?name=%GG",
        ] {
            assert!(query_name(target).is_err());
        }
    }

    #[test]
    fn bounded_http_framing_rejects_ambiguous_lengths() {
        assert_eq!(
            parse_header(b"POST /upload?name=a.txt HTTP/1.1\r\nContent-Length: 82")
                .unwrap()
                .2,
            82
        );
        for header in [
            b"POST /upload?name=a HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2".as_slice(),
            b"POST /upload?name=a HTTP/1.1\r\nTransfer-Encoding: chunked",
            b"POST /upload?name=a HTTP/1.1",
            b"GET /status HTTP/1.1\r\nContent-Length: 1",
            b"POST /upload?name=a HTTP/1.1\r\nContent-Length: 9000000",
            b"POST /upload?name=a HTTP/1.1\r\nContent-Length: 1\r\nOrigin: http://evil.example",
            b"GET /status HTTP/1.1\r\noRiGiN: null",
        ] {
            assert!(parse_header(header).is_err());
        }
    }
}
