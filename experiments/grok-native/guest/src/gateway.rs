//! Live transcript events from an already running legacy Box gateway.

use alloc::{format, string::String, sync::Arc, vec::Vec};
use serde_json::{Value, json};
use vibe_http::sse::Parser;
use vibe_rt::{
    net::{Shutdown, TcpStream},
    secret,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use crate::{auth::Client, conversations::gateway_reply, model::Message, transport};

const OPEN_TIMEOUT: Duration = Duration::from_secs(6);
const FRAME_TIMEOUT: Duration = Duration::from_secs(75);
const MAX_EVENT: usize = 512 * 1024;

pub(crate) enum Update {
    Status(&'static str),
    Reply(Message),
    Reset,
}

#[derive(Default)]
struct Connection {
    stopped: bool,
    socket: Option<TcpStream>,
}

pub(crate) struct Gateway {
    id: String,
    shared: Arc<Mutex<Connection>>,
}

impl Gateway {
    pub(crate) fn start(
        id: String,
        client: Arc<Client>,
        emit: impl Fn(Update) + Send + 'static,
    ) -> Option<Self> {
        let (agent, session): (String, String) = serde_json::from_str(&id).ok()?;
        let shared = Arc::new(Mutex::new(Connection::default()));
        let receiver = shared.clone();
        thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || run(&client, &receiver, &agent, &session, &emit))
            .ok()?;
        Some(Self { id, shared })
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.stopped = true;
        if let Some(socket) = state.socket.take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

struct Credentials {
    base: String,
    headers: Vec<(String, String)>,
}

impl Drop for Credentials {
    fn drop(&mut self) {
        for (_, value) in &mut self.headers {
            let mut bytes = core::mem::take(value).into_bytes();
            secret::wipe(&mut bytes);
        }
    }
}

fn running(value: &Value) -> bool {
    value.as_u64() == Some(3)
        || matches!(
            value.as_str(),
            Some("RUNNING" | "SANDBOX_RUN_STATE_RUNNING" | "SAND_BOX_RUN_STATE_RUNNING")
        )
}

fn locate(client: &Client) -> Result<Credentials, &'static str> {
    let deadline = Instant::after(OPEN_TIMEOUT);
    let state = client
        .rpc_until("GrokBotService", "GetSandBoxRunState", json!({}), deadline)
        .map_err(|_| "state unavailable")?;
    if !state.get("state").is_some_and(running) {
        return Err("box not running");
    }
    let mut result = client
        .rpc_until(
            "GrokBotService",
            "EnsureSandBox",
            json!({"wake":false}),
            deadline,
        )
        .map_err(|_| "gateway unavailable")?;
    if !result.get("runState").is_some_and(running) {
        return Err("box not running");
    }
    let mut field = |key: &str| match result.as_object_mut()?.remove(key)? {
        Value::String(value) if !value.is_empty() => Some(value),
        _ => None,
    };
    let base = field("gatewayUrl").ok_or("gateway unavailable")?;
    let mut headers = Vec::new();
    if let Some(token) = field("gatewayToken") {
        headers.push(("Authorization".into(), format!("Bearer {token}")));
        let mut bytes = token.into_bytes();
        secret::wipe(&mut bytes);
    }
    if let Some(token) = field("networkToken") {
        headers.push(("x-anyrun-network-token".into(), token));
    } else if let Some(token) = field("gatewayPortToken") {
        headers.push(("x-anyrun-port-token".into(), token));
    }
    if headers.is_empty() {
        return Err("gateway unavailable");
    }
    Ok(Credentials { base, headers })
}

fn run(
    client: &Client,
    shared: &Mutex<Connection>,
    agent: &str,
    session: &str,
    emit: &impl Fn(Update),
) {
    while !shared.lock().stopped {
        let result = locate(client)
            .and_then(|credentials| stream(credentials, shared, agent, session, emit));
        let mut state = shared.lock();
        state.socket = None;
        if state.stopped {
            return;
        }
        drop(state);
        if let Err(status) = result {
            emit(Update::Status(status));
        }
        let deadline = Instant::after(Duration::from_secs(15));
        while Instant::now() < deadline && !shared.lock().stopped {
            thread::sleep(Duration::from_secs(1));
        }
    }
}

fn stream(
    credentials: Credentials,
    shared: &Mutex<Connection>,
    agent: &str,
    session: &str,
    emit: &impl Fn(Update),
) -> Result<(), &'static str> {
    let deadline = Instant::after(OPEN_TIMEOUT);
    let mut stream =
        transport::open_gateway_events(&credentials.base, &credentials.headers, deadline)
            .map_err(|_| "events unavailable")?;
    {
        let mut state = shared.lock();
        if state.stopped {
            return Ok(());
        }
        state.socket = stream.cancellation_socket();
    }
    let mut selection = json!({"id":agent,"limit":100});
    if !session.is_empty() {
        selection["sessionId"] = json!(session);
    }
    transport::open_gateway_tail(
        &credentials.base,
        &credentials.headers,
        &selection,
        Instant::after(OPEN_TIMEOUT),
    )
    .map_err(|_| "tail unavailable")?;
    drop(credentials);
    emit(Update::Status("connected"));
    let mut reader = EventReader::new(agent, session);
    let mut parser = Parser::new(MAX_EVENT);
    let mut bytes = [0; 8192];
    while !shared.lock().stopped {
        let count = stream
            .read(&mut bytes, Instant::after(FRAME_TIMEOUT))
            .map_err(|_| "interrupted")?;
        if count == 0 {
            return Err("interrupted");
        }
        parser
            .feed(&bytes[..count], &mut |event| {
                if let Some(update) = reader.read(&event.data) {
                    emit(update);
                }
            })
            .map_err(|_| "invalid event")?;
    }
    Ok(())
}

struct EventReader<'a> {
    agent: &'a str,
    session: &'a str,
    replica: String,
    epoch: Option<Value>,
    latest: u64,
}

impl<'a> EventReader<'a> {
    fn new(agent: &'a str, session: &'a str) -> Self {
        let replica = if session.is_empty() {
            format!("transcript:{agent}")
        } else {
            format!("transcript:{agent}\0{session}")
        };
        Self {
            agent,
            session,
            replica,
            epoch: None,
            latest: 0,
        }
    }

    fn read(&mut self, event: &str) -> Option<Update> {
        let value: Value = serde_json::from_str(event).ok()?;
        if value.get("channel")?.as_str()? != "transcript" {
            return None;
        }
        let payload = value.get("payload")?;
        let order = payload.get("ordered")?;
        if order.get("replicaKey")?.as_str()? != self.replica {
            return None;
        }
        let epoch = order.get("epoch")?;
        if !epoch.is_u64() && !epoch.as_str().is_some_and(|text| text.len() <= 256) {
            return None;
        }
        let sequence = order.get("sequence")?.as_u64()?;
        let snapshot = payload.get("type")?.as_str()? == "snapshot";
        if self.epoch.as_ref() != Some(epoch) {
            if self.epoch.is_some() && !snapshot {
                return None;
            }
            self.epoch = Some(epoch.clone());
            self.latest = 0;
        }
        if sequence <= self.latest {
            return None;
        }
        self.latest = sequence;
        match payload.get("type")?.as_str()? {
            "appended" | "updated"
                if payload.get("replay").and_then(Value::as_bool) != Some(true) =>
            {
                let body = payload.get("entry")?;
                let sequence = body.get("seq")?.as_u64()?;
                gateway_reply(body, self.agent, self.session, sequence).map(Update::Reply)
            }
            "cleared" | "removed" | "snapshot" => Some(Update::Reset),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn event(replica: &str, order: u64, text: &str, interim: bool) -> String {
        json!({"channel":"transcript","payload":{
            "type":"updated","ordered":{"replicaKey":replica,"epoch":"fixture","sequence":order},
            "entry":{"kind":"send-message","seq":11,"streaming":interim,
                "message":{"type":"text","content":text}}
        }})
        .to_string()
    }

    #[test]
    fn gateway_accepts_only_selected_ordered_revisions_and_explicit_final_body() {
        let mut reader = EventReader::new("agent", "private");
        let scope = "transcript:agent\0private";
        assert!(
            reader
                .read(&event("transcript:agent", 2, "other scope", true))
                .is_none()
        );
        assert!(
            matches!(reader.read(&event(scope, 2, "first", true)), Some(Update::Reply(message)) if message.streaming && message.text == "first")
        );
        assert!(reader.read(&event(scope, 1, "stale", true)).is_none());
        assert!(
            matches!(reader.read(&event(scope, 3, "first second", true)), Some(Update::Reply(message)) if message.streaming && message.text == "first second")
        );
        assert!(
            matches!(reader.read(&event(scope, 4, "first second third", false)), Some(Update::Reply(message)) if !message.streaming && message.text == "first second third")
        );
    }

    #[test]
    fn gateway_run_state_recognizes_only_running() {
        assert!(running(&json!(3)));
        assert!(running(&json!("SANDBOX_RUN_STATE_RUNNING")));
        assert!(!running(&json!("HIBERNATED")));
        assert!(!running(&json!(4)));
    }
}
