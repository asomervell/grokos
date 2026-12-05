//! Fresh key-bound browser sign-in and Connect RPC on vibeOS's native TLS stack.

use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use core::sync::atomic::{AtomicI64, Ordering};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vibe_rt::{
    secret::{self, SecretKeeper},
    sync::{Mutex, Once},
    time::Instant,
};

use crate::transport::{self, Response};

#[path = "auth/accounts.rs"]
mod accounts;
use accounts::{account_record, remove_saved_account};

pub type Result<T> = core::result::Result<T, String>;
const BACKEND: &str = "https://api2.cursor.sh";
const AUTH_CLIENT_ID: &str = "KbZUR41cY7W6zRSdpSUJ7I7mLYBKOCmB";
const SESSION_RECORD: &str = "grok-native-session";
const ACCOUNTS_RECORD: &str = "grok-native-accounts";
const MAX_ACCOUNTS: usize = 16;
static SECRETS: Once<Option<SecretKeeper>> = Once::new();

/// Native guest client; credentials stay in guest memory and protected storage.
pub struct Client {
    session: Mutex<Option<Session>>,
    keeper: &'static SecretKeeper,
    persistence: Persistence,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Persistence {
    Active,
    SavedOnly,
}

/// Fresh PKCE and DPoP sign-in; only `url()` is relayed to the host browser.
pub struct PendingLogin {
    url: String,
    uuid: String,
    verifier: String,
    private_key: String,
    keeper: &'static SecretKeeper,
    clock_offset: AtomicI64,
}

#[derive(Deserialize, Serialize)]
struct Session {
    access_token: String,
    refresh_token: String,
    private_key: String,
    team_id: Option<u64>,
    machine_id: String,
    #[serde(default)]
    xai_issuer: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
}

impl Drop for Session {
    fn drop(&mut self) {
        for value in [
            &mut self.access_token,
            &mut self.refresh_token,
            &mut self.private_key,
        ] {
            let mut bytes = core::mem::take(value).into_bytes();
            secret::wipe(&mut bytes);
        }
    }
}

impl Client {
    /// Restore this client's protected record; no ordinary filesystem contains credentials.
    pub fn restore(_state_directory: &str) -> Result<Option<Self>> {
        let keeper = keeper()?;
        let Some(session) = load_session(keeper)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            session: Mutex::new(Some(session)),
            keeper,
            persistence: Persistence::Active,
        }))
    }

    /// Invalidate persisted credentials before releasing the session lock. A watcher
    /// holding this client can never refresh or reuse it after this returns.
    pub fn sign_out(&self) -> Result<Option<String>> {
        let mut session = self.session.lock();
        session.as_ref().ok_or("Sign in to continue")?;
        let generation = mark_signed_out(self.keeper)?;
        session.take();
        Ok(remove_signed_out(self.keeper, generation.as_deref()).err())
    }

    /// Retire an old live client after another login has committed its own credentials.
    /// Saved accounts and the new active record remain untouched.
    pub(crate) fn retire_session(&self) {
        self.session.lock().take();
    }

    /// Register a fresh PKCE verifier and P-256 proof key using the kernel CSPRNG.
    pub fn begin_login(_state_directory: &str) -> Result<PendingLogin> {
        let keeper = keeper()?;
        finish_pending_sign_out(keeper)?;
        let mut random = secret::SecretBuf::zeroed(32);
        fill_random(random.as_mut_slice())?;
        let verifier = URL_SAFE_NO_PAD.encode(random.as_slice());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let uuid = random_uuid()?;
        let key = new_signing_key()?;
        let private_key = URL_SAFE_NO_PAD.encode(key.to_bytes());
        let registration = transport::post_json(
            &format!("{BACKEND}/auth/login_intent"),
            &[],
            &json!({"uuid":uuid,"challenge":challenge,"deviceName":"vibeOS Native Grok",
                "platform":"linux","dpop_jkt":jwk_thumbprint(&key)}),
        )?;
        let registration = successful_json(registration, "Register sign-in")?;
        if registration
            .get("shortCode")
            .and_then(Value::as_str)
            .is_none()
        {
            return Err("Sign-in registration was incomplete".into());
        }
        let url = format!(
            "https://cursor.com/loginDeepControl?challenge={challenge}&uuid={uuid}&mode=login&redirectTarget=sand&supportsSelectedTeamLogin=true"
        );
        Ok(PendingLogin {
            url,
            uuid,
            verifier,
            private_key,
            keeper,
            clock_offset: AtomicI64::new(0),
        })
    }

    /// A bounded Connect unary request to the inspected backend, with no credential redirects.
    pub(crate) fn rpc(&self, service: &str, method: &str, request: Value) -> Result<Value> {
        self.rpc_until(
            service,
            method,
            request,
            Instant::after(transport::REQUEST_TIMEOUT),
        )
    }

    pub(crate) fn rpc_until(
        &self,
        service: &str,
        method: &str,
        request: Value,
        deadline: Instant,
    ) -> Result<Value> {
        if !matches!(
            service,
            "GrokBotService" | "AgentStoreService" | "DashboardService"
        ) || method.is_empty()
            || !method.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            return Err("Invalid Grok service method".into());
        }
        let mut headers = self.service_headers(Some(deadline))?;
        let response = transport::post_json_until(
            &format!("{BACKEND}/aiserver.v1.{service}/{method}"),
            &headers,
            &request,
            deadline,
        );
        transport::wipe_authorization(&mut headers);
        successful_json(response?, method)
    }

    pub(crate) fn watch_transcripts(
        &self,
        request: &Value,
        deadline: Instant,
    ) -> core::result::Result<transport::WatchResponse, transport::WatchError> {
        transport::open_watch(
            concat!(
                "https://api2.cursor.sh",
                "/aiserver.v1.GrokBotService/WatchGrokBotTranscripts"
            ),
            self.service_headers(None)
                .map_err(|_| transport::WatchError::Credentials)?,
            request,
            deadline,
        )
    }

    fn service_headers(&self, refresh_deadline: Option<Instant>) -> Result<Vec<(String, String)>> {
        let mut guard = self.session.lock();
        let session = guard.as_mut().ok_or("Sign in to continue")?;
        let now = unix_seconds()?;
        let renew_before = now + if refresh_deadline.is_some() { 60 } else { 0 };
        if token_expiry(&session.access_token).is_some_and(|expiry| expiry <= renew_before) {
            let deadline = refresh_deadline.ok_or("Wait for the foreground session to renew")?;
            self.refresh(session, deadline)?;
        }
        let mut headers = vec![
            ("Connect-Protocol-Version".into(), "1".into()),
            ("x-cursor-client-type".into(), "sand".into()),
            ("x-cursor-client-version".into(), "1.4.0".into()),
            ("x-cursor-client-source".into(), "sand-desktop".into()),
            ("x-cursor-client-os".into(), "linux".into()),
            ("x-sand-box-namespace".into(), "prod".into()),
            ("x-ghost-mode".into(), "true".into()),
            (
                "x-cursor-checksum".into(),
                checksum(&session.machine_id, now),
            ),
            ("x-request-id".into(), random_uuid()?),
            (
                "Authorization".into(),
                format!("Bearer {}", session.access_token),
            ),
        ];
        if let Some(team) = session.team_id {
            headers.push(("x-cursor-team-id".into(), team.to_string()));
        }
        Ok(headers)
    }

    fn refresh(&self, session: &mut Session, deadline: Instant) -> Result<()> {
        if session.xai_issuer.is_some() {
            return Err("Renew this Grok sign-in in the browser".into());
        }
        let key = decode_key(&session.private_key)?;
        let url = format!("{BACKEND}/oauth/token");
        let headers = vec![(
            "DPoP".into(),
            sign_proof(&key, "POST", &url, unix_seconds()?)?,
        )];
        let response = transport::post_json_until(
            &url,
            &headers,
            &json!({"client_id":AUTH_CLIENT_ID,
            "grant_type":"refresh_token","refresh_token":session.refresh_token}),
            deadline,
        )?;
        let mut body = successful_json(response, "Renew sign-in")?;
        let access_token = take_string(&mut body, "access_token")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| String::from("Sign-in renewal was incomplete"))?;
        let refresh_token = take_string(&mut body, "refresh_token")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| session.refresh_token.clone());
        let replacement = Session {
            access_token,
            refresh_token,
            private_key: session.private_key.clone(),
            team_id: session.team_id,
            machine_id: session.machine_id.clone(),
            xai_issuer: None,
            account_id: session.account_id.clone(),
        };
        persist_with(self.keeper, &replacement, self.persistence)?;
        *session = replacement;
        Ok(())
    }
}

impl PendingLogin {
    /// Public challenge URL; never contains the verifier, signing key, or token.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// One polling attempt; the UI owns scheduling and cancellation.
    pub fn poll(&self) -> Result<Option<Client>> {
        self.poll_replacing(None)
    }

    /// Commit a completed browser sign-in while preventing the old client from
    /// refreshing over the new active credentials. Network polling stays unlocked.
    pub(crate) fn poll_replacing(&self, previous: Option<&Client>) -> Result<Option<Client>> {
        let key = decode_key(&self.private_key)?;
        let url = format!("{BACKEND}/auth/poll");
        for attempt in 0..2 {
            let now = unix_seconds()?.saturating_add(self.clock_offset.load(Ordering::Relaxed));
            let headers = vec![("DPoP".into(), sign_proof(&key, "POST", &url, now)?)];
            let response = transport::post_json(
                &url,
                &headers,
                &json!({"uuid":self.uuid,"verifier":self.verifier}),
            )?;
            if response.status == 404 {
                return Ok(None);
            }
            if response.status == 401
                && attempt == 0
                && let Some(server_time) = response
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("date"))
                    .and_then(|(_, value)| http_date_seconds(value))
            {
                self.clock_offset
                    .store(server_time - unix_seconds()?, Ordering::Relaxed);
                continue;
            }
            let mut body = successful_json(response, "Complete sign-in")?;
            let xai = !(body.get("accessToken").is_some_and(Value::is_string)
                && body.get("refreshToken").is_some_and(Value::is_string));
            let access_token = take_string(
                &mut body,
                if xai { "xaiAccessToken" } else { "accessToken" },
            )
            .filter(|value| !value.is_empty())
            .ok_or_else(|| String::from("Sign-in returned no access token"))?;
            let refresh_token = take_string(
                &mut body,
                if xai {
                    "xaiRefreshToken"
                } else {
                    "refreshToken"
                },
            )
            .filter(|value| !value.is_empty())
            .ok_or_else(|| String::from("Sign-in returned no refresh token"))?;
            let session = Session {
                access_token,
                refresh_token,
                private_key: self.private_key.clone(),
                team_id: body.get("selectedTeamId").and_then(Value::as_u64),
                machine_id: random_uuid()?,
                xai_issuer: if xai {
                    take_string(&mut body, "xaiIssuer")
                } else {
                    None
                },
                account_id: None,
            };
            validate_session(&session)?;
            let mut previous_guard = previous.map(|client| client.session.lock());
            commit_replacement(previous_guard.as_deref_mut(), || {
                persist(self.keeper, &session)
            })?;
            return Ok(Some(Client {
                session: Mutex::new(Some(session)),
                keeper: self.keeper,
                persistence: Persistence::Active,
            }));
        }
        Err("Sign-in proof was rejected after correcting the server clock".into())
    }
}

fn commit_replacement(
    previous: Option<&mut Option<Session>>,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    commit()?;
    if let Some(previous) = previous {
        previous.take();
    }
    Ok(())
}

fn keeper() -> Result<&'static SecretKeeper> {
    SECRETS
        .get_or_init(SecretKeeper::from_startup)
        .as_ref()
        .ok_or_else(|| String::from("Start Grok Bot with protected credential storage access"))
}

#[derive(Deserialize, Serialize)]
struct SessionManifest {
    version: u8,
    generation: String,
    team_id: Option<u64>,
    machine_id: String,
    xai_issuer: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
}

trait CredentialRecords {
    fn read_record(&self, name: &str) -> Result<Option<secret::SecretBuf>>;
    fn write_record(&self, name: &str, bytes: &[u8]) -> Result<()>;
    fn remove_record(&self, name: &str) -> Result<()>;
}

impl CredentialRecords for SecretKeeper {
    fn read_record(&self, name: &str) -> Result<Option<secret::SecretBuf>> {
        match self.read(name) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(vibe_rt::Error::NOT_FOUND) => Ok(None),
            Err(_) => Err("Cannot read protected Grok sign-in".into()),
        }
    }

    fn write_record(&self, name: &str, bytes: &[u8]) -> Result<()> {
        self.write(name, bytes)
            .map_err(|_| String::from("Cannot save protected Grok sign-in"))
    }

    fn remove_record(&self, name: &str) -> Result<()> {
        match self.remove(name) {
            Ok(()) | Err(vibe_rt::Error::NOT_FOUND) => Ok(()),
            Err(_) => Err("Cannot remove superseded Grok sign-in".into()),
        }
    }
}

fn record_name(generation: &str, suffix: &str) -> Result<String> {
    if generation.len() != 24
        || !generation
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || !matches!(suffix, "a" | "r" | "k")
    {
        return Err("Saved sign-in generation is invalid".into());
    }
    Ok(format!("gn-{generation}-{suffix}"))
}

fn load_session(records: &impl CredentialRecords) -> Result<Option<Session>> {
    load_session_at(records, SESSION_RECORD)
}

fn load_session_at(records: &impl CredentialRecords, record: &str) -> Result<Option<Session>> {
    let Some(bytes) = records.read_record(record)? else {
        return Ok(None);
    };
    let value: Value = serde_json::from_slice(bytes.as_slice())
        .map_err(|_| String::from("Saved Grok sign-in is invalid"))?;
    if value.get("version").and_then(Value::as_u64) == Some(3) {
        finish_pending_sign_out_at(records, record)?;
        return Ok(None);
    }
    if value.get("version").and_then(Value::as_u64) != Some(2) {
        let session: Session = serde_json::from_slice(bytes.as_slice())
            .map_err(|_| String::from("Saved Grok sign-in is invalid"))?;
        validate_session(&session)?;
        return Ok(Some(session));
    }
    let manifest: SessionManifest = serde_json::from_value(value)
        .map_err(|_| String::from("Saved Grok sign-in metadata is invalid"))?;
    let read = |suffix| -> Result<String> {
        let bytes = records
            .read_record(&record_name(&manifest.generation, suffix)?)?
            .ok_or_else(|| String::from("Saved Grok sign-in is incomplete"))?;
        String::from_utf8(bytes.as_slice().to_vec())
            .map_err(|_| String::from("Saved Grok sign-in is invalid"))
    };
    let session = Session {
        access_token: read("a")?,
        refresh_token: read("r")?,
        private_key: read("k")?,
        team_id: manifest.team_id,
        machine_id: manifest.machine_id,
        xai_issuer: manifest.xai_issuer,
        account_id: manifest.account_id,
    };
    validate_session(&session)?;
    Ok(Some(session))
}

// Version 3 is a tombstone, committed before deleting any token records. It
// keeps an interrupted cleanup signed out and retains only the cleanup names.
fn mark_signed_out(records: &impl CredentialRecords) -> Result<Option<String>> {
    mark_signed_out_at(records, SESSION_RECORD)
}

fn mark_signed_out_at(records: &impl CredentialRecords, record: &str) -> Result<Option<String>> {
    let previous = records.read_record(record)?;
    let generation = previous
        .as_ref()
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes.as_slice()).ok())
        .and_then(|value| {
            value
                .get("generation")
                .and_then(Value::as_str)
                .map(String::from)
        });
    if let Some(generation) = generation.as_deref() {
        record_name(generation, "a")?;
    }
    let account_id = previous
        .as_ref()
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes.as_slice()).ok())
        .and_then(|value| {
            value
                .get("account_id")
                .and_then(Value::as_str)
                .map(String::from)
        });
    let tombstone =
        serde_json::to_vec(&json!({"version":3,"generation":generation,"account_id":account_id}))
            .map_err(|_| String::from("Cannot clear protected Grok sign-in"))?;
    if let Err(error) = records.write_record(record, &tombstone) {
        let committed = records
            .read_record(record)?
            .is_some_and(|bytes| bytes.as_slice() == tombstone);
        if !committed {
            return Err(error);
        }
    }
    Ok(generation)
}

fn finish_pending_sign_out(records: &impl CredentialRecords) -> Result<()> {
    finish_pending_sign_out_at(records, SESSION_RECORD)
}

fn finish_pending_sign_out_at(records: &impl CredentialRecords, record: &str) -> Result<()> {
    let Some(bytes) = records.read_record(record)? else {
        return Ok(());
    };
    let value: Value = serde_json::from_slice(bytes.as_slice())
        .map_err(|_| String::from("Saved Grok sign-in is invalid"))?;
    if value.get("version").and_then(Value::as_u64) == Some(3) {
        if record == SESSION_RECORD
            && let Some(id) = value.get("account_id").and_then(Value::as_str)
        {
            remove_saved_account(records, id)?;
        }
        remove_signed_out_at(
            records,
            record,
            value.get("generation").and_then(Value::as_str),
        )?;
    }
    Ok(())
}

fn remove_signed_out(records: &impl CredentialRecords, generation: Option<&str>) -> Result<()> {
    finish_pending_sign_out(records)?;
    remove_signed_out_at(records, SESSION_RECORD, generation)
}

fn remove_signed_out_at(
    records: &impl CredentialRecords,
    record: &str,
    generation: Option<&str>,
) -> Result<()> {
    if let Some(generation) = generation {
        for suffix in ["a", "r", "k"] {
            records.remove_record(&record_name(generation, suffix)?)?;
        }
    }
    records.remove_record(record)
}

fn generation() -> Result<String> {
    let mut random = [0_u8; 12];
    fill_random(&mut random)?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn persist(keeper: &SecretKeeper, session: &Session) -> Result<()> {
    persist_with(keeper, session, Persistence::Active)
}

fn persist_with(keeper: &SecretKeeper, session: &Session, persistence: Persistence) -> Result<()> {
    let active_generation = generation()?;
    let saved_generation = session
        .account_id
        .as_ref()
        .map(|_| generation())
        .transpose()?;
    persist_target_generation(
        keeper,
        session,
        persistence,
        &active_generation,
        saved_generation.as_deref(),
    )
}

fn persist_target_generation(
    records: &impl CredentialRecords,
    session: &Session,
    persistence: Persistence,
    active_generation: &str,
    saved_generation: Option<&str>,
) -> Result<()> {
    if persistence == Persistence::SavedOnly {
        let id = session
            .account_id
            .as_deref()
            .ok_or("Saved account identity is missing")?;
        let generation = saved_generation.ok_or("Saved account generation is missing")?;
        return persist_generation_at(records, session, generation, &account_record(id)?);
    }
    persist_account_generation(records, session, active_generation, saved_generation)
}

fn persist_account_generation(
    records: &impl CredentialRecords,
    session: &Session,
    active_generation: &str,
    saved_generation: Option<&str>,
) -> Result<()> {
    if let Some(id) = &session.account_id {
        // Publish the saved snapshot first. A failed account switch must not replace
        // the active record while the previous live client is still retained.
        let saved_generation =
            saved_generation.ok_or("A saved account needs a credential generation")?;
        if saved_generation == active_generation {
            return Err("Account credential generations must be independent".into());
        }
        persist_generation_at(records, session, saved_generation, &account_record(id)?)?;
    }
    persist_generation(records, session, active_generation)
}

fn persist_generation(
    records: &impl CredentialRecords,
    session: &Session,
    generation: &str,
) -> Result<()> {
    persist_generation_at(records, session, generation, SESSION_RECORD)
}

fn persist_generation_at(
    records: &impl CredentialRecords,
    session: &Session,
    generation: &str,
    record: &str,
) -> Result<()> {
    let previous = records
        .read_record(record)?
        .and_then(|bytes| serde_json::from_slice::<SessionManifest>(bytes.as_slice()).ok());
    if previous
        .as_ref()
        .is_some_and(|manifest| manifest.generation == generation)
    {
        return Err("Refusing to replace the active sign-in generation".into());
    }
    let values = [
        ("a", session.access_token.as_bytes()),
        ("r", session.refresh_token.as_bytes()),
        ("k", session.private_key.as_bytes()),
    ];
    for (_, bytes) in values {
        if bytes.is_empty() || bytes.len() > vibe_rt::abi::limits::SECRET_MAX {
            return Err("A sign-in token exceeds the protected storage record limit".into());
        }
    }
    let manifest = SessionManifest {
        version: 2,
        generation: generation.to_string(),
        team_id: session.team_id,
        machine_id: session.machine_id.clone(),
        xai_issuer: session.xai_issuer.clone(),
        account_id: session.account_id.clone(),
    };
    let bytes = serde_json::to_vec(&manifest)
        .map_err(|_| String::from("Cannot encode sign-in metadata"))?;
    if bytes.len() > vibe_rt::abi::limits::SECRET_MAX {
        return Err("Sign-in metadata is too large".into());
    }
    for (suffix, bytes) in values {
        if let Err(error) = records.write_record(&record_name(generation, suffix)?, bytes) {
            // The active manifest has not changed; only this unpublished generation is disposable.
            for suffix in ["a", "r", "k"] {
                let _ = records.remove_record(&record_name(generation, suffix)?);
            }
            return Err(error);
        }
    }
    if let Err(error) = records.write_record(record, &bytes) {
        // A failed commit may have become durable. Reconcile before treating it as failed.
        if !records
            .read_record(record)?
            .is_some_and(|actual| actual.as_slice() == bytes)
        {
            return Err(error);
        }
    }
    if let Some(previous) = previous
        && previous.version == 2
    {
        for suffix in ["a", "r", "k"] {
            if let Ok(name) = record_name(&previous.generation, suffix) {
                let _ = records.remove_record(&name);
            }
        }
    }
    Ok(())
}

pub(crate) fn successful_json(mut response: Response, operation: &str) -> Result<Value> {
    let result = if (200..300).contains(&response.status) {
        serde_json::from_slice(&response.body)
            .map_err(|_| String::from("The service returned invalid JSON"))
    } else {
        Err(service_error(&response, operation))
    };
    secret::wipe(&mut response.body);
    result
}

fn service_error(response: &Response, operation: &str) -> String {
    let credit_error = serde_json::from_slice::<Value>(&response.body)
        .ok()
        .and_then(|body| {
            body.get("message")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
        })
        .is_some_and(|message| message.contains("prepaid") || message.contains("credit balance"));
    if credit_error {
        "The account's prepaid balance is exhausted".into()
    } else if response.status == 401 {
        "Sign-in expired; sign in again".into()
    } else if response.status == 403 {
        "The service refused this account operation".into()
    } else {
        format!("{operation} failed (HTTP {})", response.status)
    }
}

fn take_string(body: &mut Value, name: &str) -> Option<String> {
    match body.as_object_mut()?.remove(name)? {
        Value::String(value) => Some(value),
        _ => None,
    }
}

fn validate_session(session: &Session) -> Result<()> {
    if session.access_token.is_empty() || session.refresh_token.is_empty() {
        return Err("Saved sign-in is incomplete".into());
    }
    decode_key(&session.private_key)?;
    Ok(())
}

fn fill_random(bytes: &mut [u8]) -> Result<()> {
    vibe_rt::random::fill(bytes)
        .map_err(|_| String::from("No secure entropy source; sign-in cannot continue"))
}

fn new_signing_key() -> Result<SigningKey> {
    for _ in 0..8 {
        let mut bytes = secret::SecretBuf::zeroed(32);
        fill_random(bytes.as_mut_slice())?;
        let result = SigningKey::from_slice(bytes.as_slice());
        if let Ok(key) = result {
            return Ok(key);
        }
    }
    Err("Could not generate a valid P-256 signing key".into())
}

fn decode_key(encoded: &str) -> Result<SigningKey> {
    let mut bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| String::from("Invalid Grok sign-in key"))?;
    let result =
        SigningKey::from_slice(&bytes).map_err(|_| String::from("Invalid Grok sign-in key"));
    secret::wipe(&mut bytes);
    result
}

fn public_jwk(key: &SigningKey) -> Value {
    let point = key.verifying_key().to_sec1_point(false);
    json!({"crv":"P-256","kty":"EC","x":URL_SAFE_NO_PAD.encode(point.x().expect("P-256 has public x")),
        "y":URL_SAFE_NO_PAD.encode(point.y().expect("P-256 has public y"))})
}

fn jwk_thumbprint(key: &SigningKey) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(public_jwk(key).to_string().as_bytes()))
}

fn sign_proof(key: &SigningKey, method: &str, target: &str, now: i64) -> Result<String> {
    proof_with_jti(key, method, target, now, &random_uuid()?)
}

fn proof_with_jti(
    key: &SigningKey,
    method: &str,
    target: &str,
    now: i64,
    jti: &str,
) -> Result<String> {
    let normalized = target
        .split(['?', '#'])
        .next()
        .ok_or_else(|| String::from("Invalid proof target"))?;
    let header = json!({"typ":"dpop+jwt","alg":"ES256","jwk":public_jwk(key)});
    let claims = json!({"jti":jti,"htm":method.to_ascii_uppercase(),"htu":normalized,"iat":now});
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature: Signature = key.sign(input.as_bytes());
    Ok(format!(
        "{input}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    ))
}

pub(crate) fn random_uuid() -> Result<String> {
    let mut bytes = [0_u8; 16];
    fill_random(&mut bytes)?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    ))
}

fn unix_seconds() -> Result<i64> {
    vibe_rt::time::wall_clock_ns()
        .map(|ns| (ns / 1_000_000_000) as i64)
        .map_err(|_| String::from("No wall clock; secure sign-in cannot continue"))
}

fn token_expiry(token: &str) -> Option<i64> {
    let payload = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    serde_json::from_slice::<Value>(&payload)
        .ok()?
        .get("exp")?
        .as_i64()
}

fn checksum(machine_id: &str, seconds: i64) -> String {
    let ticks = (seconds / 1_000) as i32;
    let mut bytes = [
        (ticks >> 8) as u8,
        ticks as u8,
        (ticks >> 24) as u8,
        (ticks >> 16) as u8,
        (ticks >> 8) as u8,
        ticks as u8,
    ];
    let mut previous = 165_u8;
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = (*byte ^ previous).wrapping_add(index as u8);
        previous = *byte;
    }
    format!("{}{machine_id}", URL_SAFE_NO_PAD.encode(bytes))
}

fn http_date_seconds(date: &str) -> Option<i64> {
    // IMF-fixdate from the authenticated TLS peer, e.g. Fri, 04 Dec 2026 12:00:00 GMT.
    let parts: Vec<_> = date.split_ascii_whitespace().collect();
    if parts.len() != 6 || parts[5] != "GMT" {
        return None;
    }
    let day = parts[1].parse::<i64>().ok()?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|month| *month == parts[2])? as i64
        + 1;
    let year = parts[3].parse::<i64>().ok()?;
    let time: Vec<_> = parts[4]
        .split(':')
        .map(str::parse::<i64>)
        .collect::<core::result::Result<_, _>>()
        .ok()?;
    if time.len() != 3
        || !(1970..=9999).contains(&year)
        || !(1..=31).contains(&day)
        || !(0..24).contains(&time[0])
        || !(0..60).contains(&time[1])
        || !(0..60).contains(&time[2])
    {
        return None;
    }
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    Some(days * 86400 + time[0] * 3600 + time[1] * 60 + time[2])
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Verifier;

    #[test]
    fn proof_verifies_with_public_key_and_contains_no_secret() {
        // Raw P-256 scalar encoding already stored by the native client.
        let encoded_key = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
        let key = decode_key(encoded_key).expect("valid fixture scalar");
        assert_eq!(URL_SAFE_NO_PAD.encode(key.to_bytes()), encoded_key);
        assert!(decode_key(&URL_SAFE_NO_PAD.encode([0_u8; 32])).is_err());
        let proof = proof_with_jti(
            &key,
            "post",
            "https://api2.cursor.sh/auth/poll?excluded=secret#fragment",
            1234,
            "fixture-id",
        )
        .unwrap();
        let parts: Vec<_> = proof.split('.').collect();
        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(header["alg"], "ES256");
        assert_eq!(header["typ"], "dpop+jwt");
        assert!(header["jwk"].get("d").is_none());
        assert_eq!(
            header["jwk"]["x"],
            "b_A7lJJBzh2t1DUZ5pYOCoW0GmmgXDKBA6orzhWUyhY"
        );
        assert_eq!(
            header["jwk"]["y"],
            "PE91OlW_AdxT9sCwx-7ni0DG_30lqW4igrmJzvccFEo"
        );
        assert_eq!(claims["htu"], "https://api2.cursor.sh/auth/poll");
        assert_eq!(claims["htm"], "POST");
        assert_eq!(claims["iat"], 1234);
        assert_eq!(
            parts[2],
            "QSrfVlX0MQjjZR3bef4YO-8FxIX3fz2Hx9alUoBSGP74cqWF2mtpSDepjZW1RRhO5Jy7QGMUF6nqMwl_Xph5wg"
        );
        let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(parts[2]).unwrap()).unwrap();
        key.verifying_key()
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .unwrap();
    }

    #[test]
    fn date_and_checksum_match_observed_javascript_contract() {
        assert_eq!(
            http_date_seconds("Fri, 04 Dec 2026 12:00:00 GMT"),
            Some(1_796_385_600)
        );
        assert_eq!(http_date_seconds("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(http_date_seconds("invalid"), None);
        assert_eq!(
            checksum("fixture-machine", 1_796_385_600),
            "zO7w7ouvfixture-machine"
        );
    }

    #[derive(Default)]
    pub(super) struct MemoryRecords {
        pub(super) records: core::cell::RefCell<alloc::collections::BTreeMap<String, Vec<u8>>>,
        pub(super) writes: core::cell::Cell<usize>,
        pub(super) fail_on: core::cell::Cell<Option<usize>>,
        pub(super) fail_after_commit: core::cell::Cell<bool>,
        pub(super) fail_remove: core::cell::Cell<bool>,
    }

    impl CredentialRecords for MemoryRecords {
        fn read_record(&self, name: &str) -> Result<Option<secret::SecretBuf>> {
            if !vibe_rt::abi::fs::valid_secret_name(name.as_bytes()) {
                return Err("invalid protected record name".into());
            }
            if self
                .records
                .borrow()
                .get(name)
                .is_some_and(|bytes| bytes.len() > vibe_rt::abi::limits::SECRET_MAX)
            {
                return Err("invalid protected record payload".into());
            }
            Ok(self.records.borrow().get(name).map(|bytes| {
                let mut result = secret::SecretBuf::zeroed(bytes.len());
                result.as_mut_slice().copy_from_slice(bytes);
                result
            }))
        }
        fn write_record(&self, name: &str, bytes: &[u8]) -> Result<()> {
            if !vibe_rt::abi::fs::valid_secret_name(name.as_bytes())
                || bytes.is_empty()
                || bytes.len() > vibe_rt::abi::limits::SECRET_MAX
            {
                return Err("invalid protected record name or payload".into());
            }
            let count = self.writes.get() + 1;
            self.writes.set(count);
            let fail = self.fail_on.get() == Some(count);
            if !fail || self.fail_after_commit.get() {
                self.records
                    .borrow_mut()
                    .insert(name.into(), bytes.to_vec());
            }
            if fail {
                Err("simulated storage failure".into())
            } else {
                Ok(())
            }
        }
        fn remove_record(&self, name: &str) -> Result<()> {
            if !vibe_rt::abi::fs::valid_secret_name(name.as_bytes()) {
                return Err("invalid protected record name".into());
            }
            if self.fail_remove.get() {
                return Err("simulated removal failure".into());
            }
            self.records.borrow_mut().remove(name);
            Ok(())
        }
    }

    pub(super) fn fixture_session(marker: &str) -> Session {
        Session {
            access_token: format!("access-{marker}"),
            refresh_token: format!("refresh-{marker}"),
            private_key: URL_SAFE_NO_PAD.encode([1_u8; 32]),
            team_id: Some(3),
            machine_id: "fixture-machine".into(),
            xai_issuer: None,
            account_id: None,
        }
    }

    #[test]
    fn sign_out_removes_only_its_credentials_and_allows_another_account() {
        let records = MemoryRecords::default();
        records.write_record("unrelated-secret", b"keep").unwrap();
        persist_generation(
            &records,
            &fixture_session("first"),
            "000000000000000000000001",
        )
        .unwrap();
        let generation = mark_signed_out(&records).unwrap();
        remove_signed_out(&records, generation.as_deref()).unwrap();
        assert!(load_session(&records).unwrap().is_none());
        assert_eq!(records.records.borrow().len(), 1);
        assert_eq!(
            records.records.borrow().get("unrelated-secret").unwrap(),
            b"keep"
        );
        persist_generation(
            &records,
            &fixture_session("second"),
            "000000000000000000000002",
        )
        .unwrap();
        assert_eq!(
            load_session(&records).unwrap().unwrap().access_token,
            "access-second"
        );
    }

    #[test]
    fn interrupted_sign_out_never_restores_old_credentials_and_resumes_cleanup() {
        let records = MemoryRecords::default();
        persist_generation(
            &records,
            &fixture_session("old"),
            "000000000000000000000001",
        )
        .unwrap();
        let generation = mark_signed_out(&records).unwrap();
        records.fail_remove.set(true);
        assert!(remove_signed_out(&records, generation.as_deref()).is_err());
        // A restart fails closed while storage is unavailable; it cannot restore the old user.
        assert!(load_session(&records).is_err());
        records.fail_remove.set(false);
        assert!(load_session(&records).unwrap().is_none());
        assert!(records.records.borrow().is_empty());
    }

    #[test]
    fn failed_sign_out_commit_preserves_session_for_retry() {
        let records = MemoryRecords::default();
        persist_generation(
            &records,
            &fixture_session("old"),
            "000000000000000000000001",
        )
        .unwrap();
        records.fail_on.set(Some(records.writes.get() + 1));
        assert!(mark_signed_out(&records).is_err());
        assert_eq!(
            load_session(&records).unwrap().unwrap().access_token,
            "access-old"
        );
        records.fail_after_commit.set(true);
        records.fail_on.set(Some(records.writes.get() + 1));
        let generation = mark_signed_out(&records).unwrap();
        remove_signed_out(&records, generation.as_deref()).unwrap();
        assert!(load_session(&records).unwrap().is_none());
    }

    #[test]
    fn sign_out_removes_legacy_single_record_credentials() {
        let records = MemoryRecords::default();
        records
            .write_record(
                SESSION_RECORD,
                &serde_json::to_vec(&fixture_session("legacy")).unwrap(),
            )
            .unwrap();
        let generation = mark_signed_out(&records).unwrap();
        assert!(generation.is_none());
        remove_signed_out(&records, None).unwrap();
        assert!(records.records.borrow().is_empty());
        assert!(load_session(&records).unwrap().is_none());
    }

    #[test]
    fn interrupted_generation_keeps_previous_session_complete() {
        for failure in 1..=4 {
            let records = MemoryRecords::default();
            persist_generation(
                &records,
                &fixture_session("old"),
                "000000000000000000000001",
            )
            .unwrap();
            records.writes.set(0);
            records.fail_on.set(Some(failure));
            assert!(
                persist_generation(
                    &records,
                    &fixture_session("new"),
                    "000000000000000000000002"
                )
                .is_err()
            );
            let restored = load_session(&records).unwrap().unwrap();
            assert_eq!(restored.access_token, "access-old");
            assert_eq!(restored.refresh_token, "refresh-old");
        }
    }

    #[test]
    fn large_token_pair_and_uncertain_manifest_commit_are_reconciled() {
        let records = MemoryRecords::default();
        let mut session = fixture_session("large");
        session.access_token = "a".repeat(3000);
        session.refresh_token = "r".repeat(3000);
        records.fail_on.set(Some(4));
        records.fail_after_commit.set(true);
        persist_generation(&records, &session, "000000000000000000000001").unwrap();
        let restored = load_session(&records).unwrap().unwrap();
        assert_eq!(restored.access_token, session.access_token);
        assert_eq!(restored.refresh_token, session.refresh_token);
        for (name, value) in records.records.borrow().iter() {
            assert!(vibe_rt::abi::fs::valid_secret_name(name.as_bytes()));
            assert!(value.len() <= vibe_rt::abi::limits::SECRET_MAX);
        }
    }
}
