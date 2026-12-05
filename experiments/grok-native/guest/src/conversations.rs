//! The small conversation and file surface recovered from the distributed client.

use crate::auth::Client;
use crate::{Attachment, Message};
use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vibe_rt::{
    fs::{self, File},
    time::{Duration, Instant},
};

type Result<T> = core::result::Result<T, String>;

macro_rules! bail { ($($argument:tt)*) => { return Err(format!($($argument)*)) }; }
macro_rules! anyhow { ($($argument:tt)*) => { format!($($argument)*) }; }

#[path = "metadata.rs"]
mod metadata;

const SERVICE: &str = "GrokBotService";
const CHUNK_BYTES: usize = 128 * 1024;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_BODY_BYTES: u64 = 2 * 1024 * 1024;
const TRANSCRIPT_BUDGET: usize = 256 * 1024;
const TRANSCRIPT_PAGE_LENGTH: usize = 100;

struct FileReference {
    path: String,
    agent_id: String,
    session_id: String,
}

pub(crate) type TranscriptRevision = [u8; 32];

pub(crate) struct TranscriptUpdate {
    pub(crate) revision: TranscriptRevision,
    pub(crate) messages: Vec<Message>,
    pub(crate) generation: u64,
    pub(crate) updated_through: u64,
    pub(crate) row_revisions: Vec<(u64, u64)>,
}

pub(crate) enum TranscriptRead {
    Unchanged,
    InProgress,
    Updated(TranscriptUpdate),
}

pub(crate) struct TranscriptPage {
    revision: TranscriptRevision,
    generation: u64,
    updated_through: u64,
    entries: Vec<Value>,
    messages: Vec<Message>,
    row_revisions: Vec<(u64, u64)>,
    remaining: usize,
    failures_at_current_entry: u8,
}

impl TranscriptPage {
    fn new(revision: TranscriptRevision, generation: u64, entries: Vec<Value>) -> Self {
        let updated_through = entries
            .iter()
            .filter_map(|entry| number(entry.get("updatedSeq")))
            .max()
            .unwrap_or_default();
        Self {
            revision,
            generation,
            updated_through,
            entries,
            messages: Vec::new(),
            row_revisions: Vec::new(),
            remaining: TRANSCRIPT_BUDGET - 128,
            failures_at_current_entry: 0,
        }
    }

    fn finish(mut self) -> TranscriptUpdate {
        if !self.entries.is_empty() {
            self.messages.push(Message {
                sequence: None,
                timestamp_ms: None,
                streaming: false,
                role: String::from("notice"),
                text: String::from("Earlier messages omitted to keep memory bounded."),
                attachments: Vec::new(),
            });
        }
        self.messages.reverse();
        TranscriptUpdate {
            revision: self.revision,
            messages: self.messages,
            generation: self.generation,
            updated_through: self.updated_through,
            row_revisions: self.row_revisions,
        }
    }
}

impl Client {
    /// Load the latest transcript page, resolving content-addressed bodies as needed.
    pub(crate) fn read_conversation(
        &self,
        id: &str,
        previous: Option<&TranscriptRevision>,
        pending: &mut Option<TranscriptPage>,
        deadline: Instant,
    ) -> Result<TranscriptRead> {
        let (agent_id, session_id) = conversation_key(id)?;
        if pending.is_none() {
            *pending = self.transcript_page(&agent_id, &session_id, previous, deadline)?;
        }
        let Some(page) = pending.as_mut() else {
            return Ok(TranscriptRead::Unchanged);
        };
        // Resolve newest first. Keep the reduced page when this poll exhausts its
        // time budget so a long transcript makes progress across requests.
        let mut progressed = false;
        while page.remaining > 0
            && let Some(entry) = page.entries.last()
        {
            if progressed && deadline - Instant::now() < Duration::from_millis(750) {
                return Ok(TranscriptRead::InProgress);
            }
            let body = match self.transcript_body(entry, deadline) {
                Ok(body) => body,
                Err(_) if progressed && Instant::now() >= deadline => {
                    return Ok(TranscriptRead::InProgress);
                }
                Err(error) => {
                    page.failures_at_current_entry += 1;
                    if page.failures_at_current_entry >= 3 {
                        // Re-read the list if the same entry remains unavailable.
                        *pending = None;
                    }
                    return Err(error);
                }
            };
            let sequence = number(entry.get("seq"));
            let omitted = entry.get("bodyOmitted").and_then(Value::as_bool) == Some(true);
            let parsed = parse_entry(
                body,
                omitted,
                &agent_id,
                &session_id,
                sequence,
                &mut page.remaining,
            );
            match parsed {
                Ok(message) => {
                    if message.is_some()
                        && let (Some(sequence), Some(stamp)) =
                            (sequence, number(entry.get("updatedSeq")))
                    {
                        page.row_revisions.push((sequence, stamp));
                    }
                    page.messages.extend(message);
                }
                Err(error) => {
                    *pending = None;
                    return Err(error);
                }
            }
            page.entries.pop();
            page.failures_at_current_entry = 0;
            progressed = true;
        }
        Ok(TranscriptRead::Updated(
            pending.take().expect("loaded transcript page").finish(),
        ))
    }

    fn transcript_page(
        &self,
        agent_id: &str,
        session_id: &str,
        previous: Option<&TranscriptRevision>,
        deadline: Instant,
    ) -> Result<Option<TranscriptPage>> {
        let mut response = self.rpc_until(
            SERVICE,
            "ListGrokBotTranscriptEntries",
            json!({"agentId":agent_id,"sessionId":session_id,"limit":TRANSCRIPT_PAGE_LENGTH}),
            deadline,
        )?;
        let generation = number(response.get("generation")).unwrap_or_default();
        let mut entries = match response.get_mut("entries") {
            Some(Value::Array(entries)) => core::mem::take(entries),
            None => Vec::new(),
            _ => bail!("The service returned an invalid transcript list"),
        };
        entries.sort_by_key(|entry| number(entry.get("seq")).unwrap_or(0));
        entries.drain(..entries.len().saturating_sub(TRANSCRIPT_PAGE_LENGTH));
        let revision = transcript_revision(generation, &entries);
        Ok((previous != Some(&revision))
            .then(|| TranscriptPage::new(revision, generation, entries)))
    }

    fn transcript_body(&self, entry: &Value, deadline: Instant) -> Result<Option<Vec<u8>>> {
        if let Some(body) = entry.get("body").and_then(Value::as_str) {
            let bytes = decode_bytes(body, MAX_BODY_BYTES)?;
            if !bytes.is_empty() {
                return Ok(Some(bytes));
            }
        }
        let Some(hash) = entry.get("blobHash").and_then(Value::as_str) else {
            return Ok(None);
        };
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            bail!("The service returned an invalid transcript blob reference");
        }
        let rel_path = format!("blobs/{hash}");
        let response = self.rpc_until(
            SERVICE,
            "PresignSandBoxStoreReads",
            json!({"relPaths":[rel_path]}),
            deadline,
        )?;
        let instruction = response
            .get("instructions")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item.get("relPath").and_then(Value::as_str) == Some(&rel_path))
            })
            .ok_or_else(|| anyhow!("A conversation body is unavailable"))?;
        let url = instruction
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("The service returned no conversation download URL"))?;
        let body = crate::transport::get_bytes(url, MAX_BODY_BYTES as usize, deadline)?;
        // The distributed reader trusts HTTPS storage responses. Its descriptor does
        // not identify the digest algorithm, so do not assume that 64 hex means SHA256.
        Ok(Some(body))
    }

    /// Submit a user message and require explicit acceptance from the service.
    pub fn send(&self, id: &str, text: &str, attachments: &[Attachment]) -> Result<()> {
        if text.trim().is_empty() && attachments.is_empty() {
            bail!("Write a message or attach a file");
        }
        if text.len() > 256 * 1024 {
            bail!("The message is too large");
        }
        let (agent_id, session_id) = conversation_key(id)?;
        let references = attachments
            .iter()
            .map(file_reference)
            .collect::<Result<Vec<_>>>()?;
        if references
            .iter()
            .any(|reference| reference.agent_id != agent_id || reference.session_id != session_id)
        {
            bail!("The attached file belongs to another conversation");
        }
        let now = (vibe_rt::time::wall_clock_ns()
            .map_err(|_| String::from("The system clock is unavailable"))?
            / 1_000_000)
            .to_string();
        let response = self.rpc(SERVICE, "SendGrokBotUserMessage", json!({
            "agentId":agent_id,"sessionId":session_id,"messageId":random_uuid()?,
            "text":text,"sentAtMs":now,"source":1,"initiator":1,"sendSource":1,
            "attachmentPaths":references.iter().map(|reference|&reference.path).collect::<Vec<_>>(),
            "attachmentNames":attachments.iter().map(|attachment|&attachment.name).collect::<Vec<_>>()
        }))?;
        check_delivery(&response)
    }

    /// Upload bounded chunks without holding the complete file in memory.
    pub fn upload(&self, id: &str, path: &str) -> Result<Attachment> {
        let (agent_id, session_id) = conversation_key(id)?;
        let name = fs::path::file_name(path);
        if name.is_empty() {
            bail!("Choose a file with a valid name");
        }
        let file = File::open(path).map_err(|_| String::from("Cannot open the selected file"))?;
        let metadata = file
            .metadata()
            .map_err(|_| String::from("Cannot inspect the selected file"))?;
        if !metadata.is_file() {
            bail!("Choose a regular file");
        }
        let total = metadata.len();
        if total == 0 || total > MAX_FILE_BYTES {
            bail!("Choose a file between 1 byte and 8 MiB");
        }
        let upload_id = random_uuid()?;
        let mut offset = 0_u64;
        while offset < total {
            let length = (total - offset).min(CHUNK_BYTES as u64) as usize;
            let mut data = vec![0_u8; length];
            file.read_exact(&mut data)
                .map_err(|_| String::from("The selected file changed during upload"))?;
            let response = self.rpc(SERVICE, "UploadGrokBotAgentAttachmentChunk", json!({
                "agentId":agent_id,"sessionId":session_id,"uploadId":upload_id,"fileName":name,
                "offset":offset.to_string(),"totalSize":total.to_string(),"data":STANDARD.encode(&data)
            }))?;
            offset += length as u64;
            // The distributed uploader advances on a successful response and treats
            // the final path as completion; receivedBytes is not its acceptance gate.
            if let Some(remote_path) = response
                .get("path")
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty())
            {
                if offset != total {
                    bail!("The service completed the upload before receiving the full file");
                }
                return Ok(Attachment {
                    id: file_reference_id(&FileReference {
                        path: remote_path.to_owned(),
                        agent_id,
                        session_id,
                    }),
                    name: name.to_owned(),
                });
            }
        }
        bail!("The service received the file but did not return its attachment reference")
    }

    /// Save an attachment with bounded reads and replace the destination only on success.
    pub fn download(&self, attachment: &Attachment, path: &str) -> Result<()> {
        let reference = file_reference(attachment)?;
        let (temporary, file) = TemporaryDownload::new(path)?;
        let mut offset = 0_u64;
        let mut expected_total = None;
        loop {
            let response = self.rpc(
                SERVICE,
                "ReadGrokBotAgentAttachmentChunk",
                json!({
                    "path":reference.path,"sessionId":reference.session_id,
                    "offset":offset.to_string(),"length":CHUNK_BYTES
                }),
            )?;
            let total = number(response.get("totalSize"))
                .ok_or_else(|| anyhow!("The service returned no attachment size"))?;
            if total > MAX_FILE_BYTES {
                bail!("This client downloads files up to 8 MiB");
            }
            if expected_total.is_some_and(|expected| expected != total) {
                bail!("The attachment changed during download");
            }
            expected_total = Some(total);
            let data = decode_bytes(
                response.get("data").and_then(Value::as_str).unwrap_or(""),
                CHUNK_BYTES as u64,
            )?;
            validate_chunk(offset, total, data.len())?;
            file.write_all(&data)
                .map_err(|_| String::from("Cannot write the downloaded file"))?;
            offset += data.len() as u64;
            if offset == total {
                break;
            }
        }
        file.sync_all()
            .map_err(|_| String::from("Cannot finish writing the downloaded file"))?;
        drop(file);
        fs::rename(&temporary.path, path)
            .map_err(|_| String::from("Cannot save the downloaded file"))?;
        Ok(())
    }
}

fn parse_entry(
    body: Option<Vec<u8>>,
    omitted: bool,
    agent_id: &str,
    session_id: &str,
    sequence: Option<u64>,
    remaining: &mut usize,
) -> Result<Option<Message>> {
    let Some(body) = body else {
        if omitted {
            bail!("The service omitted a conversation entry");
        }
        return Ok(None);
    };
    let value: Value = serde_json::from_slice(&body)
        .map_err(|_| anyhow!("A conversation entry has invalid content"))?;
    parse_message(&value, agent_id, session_id, sequence, remaining)
}

/// Extracts assistant text and its completion marker from a service inline row.
pub(crate) fn inline_reply(entry: &Value, agent_id: &str, session_id: &str) -> Option<Message> {
    let sequence = number(entry.get("seq"))?;
    const INLINE_TEXT_BUDGET: usize = 32 * 1024;
    let body = decode_bytes(entry.get("body")?.as_str()?, INLINE_TEXT_BUDGET as u64).ok()?;
    let body = serde_json::from_slice(&body).ok()?;
    gateway_reply(&body, agent_id, session_id, sequence)
}

pub(crate) fn gateway_reply(
    body: &Value,
    agent_id: &str,
    session_id: &str,
    sequence: u64,
) -> Option<Message> {
    let mut remaining = 32 * 1024;
    let message =
        parse_message(body, agent_id, session_id, Some(sequence), &mut remaining).ok()??;
    (message.role == "assistant" && !message.text.is_empty()).then_some(message)
}

// Hash the fields that affect rendering before resolving signed blob bodies. For an
// unchanged page, the UI can keep its messages without another storage request.
fn transcript_revision(generation: u64, entries: &[Value]) -> TranscriptRevision {
    let mut digest = Sha256::new();
    digest.update(generation.to_le_bytes());
    for entry in entries {
        let sequence = number(entry.get("seq"));
        digest.update([
            u8::from(sequence.is_some()),
            u8::from(entry.get("bodyOmitted") == Some(&Value::Bool(true))),
        ]);
        digest.update(sequence.unwrap_or(0).to_le_bytes());
        digest.update(number(entry.get("updatedSeq")).unwrap_or(0).to_le_bytes());
        for field in ["body", "blobHash"] {
            let value = entry.get(field).and_then(Value::as_str).unwrap_or("");
            digest.update(value.len().to_le_bytes());
            digest.update(value.as_bytes());
        }
    }
    digest.finalize().into()
}

fn conversation_key(id: &str) -> Result<(String, String)> {
    let key: (String, String) =
        serde_json::from_str(id).map_err(|_| anyhow!("Choose a conversation from the list"))?;
    if key.0.is_empty() || key.0.len() > 512 || key.1.len() > 512 {
        bail!("The conversation reference is invalid");
    }
    Ok(key)
}

fn file_reference(attachment: &Attachment) -> Result<FileReference> {
    let value: Value = serde_json::from_str(&attachment.id)
        .map_err(|_| String::from("The attachment reference is invalid"))?;
    let field = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| String::from("The attachment reference is invalid"))
    };
    let reference = FileReference {
        path: field("path")?,
        agent_id: field("agent_id")?,
        session_id: field("session_id")?,
    };
    if reference.path.is_empty() || reference.path.len() > 8192 || reference.path.contains('\0') {
        bail!("The attachment path is invalid");
    }
    Ok(reference)
}

fn parse_message(
    value: &Value,
    agent_id: &str,
    session_id: &str,
    sequence: Option<u64>,
    remaining: &mut usize,
) -> Result<Option<Message>> {
    let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
    let (role, text) = match kind {
        "message" => (
            match value.get("role").and_then(Value::as_str) {
                Some("assistant") => "assistant",
                Some("system") => "system",
                _ => "user",
            },
            value.get("content").and_then(Value::as_str).unwrap_or(""),
        ),
        "send-message" => (
            "assistant",
            value
                .pointer("/message/content")
                .and_then(Value::as_str)
                .unwrap_or(""),
        ),
        "notice" => (
            "notice",
            value.get("text").and_then(Value::as_str).unwrap_or(""),
        ),
        "user-attachment" => ("user", ""),
        _ => return Ok(None),
    };
    let text = bounded_text(text, remaining);
    let mut attachments = Vec::new();
    if kind == "user-attachment"
        && let Some(path) = value.get("file_path").and_then(Value::as_str)
        && let Some(attachment) = attachment_from_path(
            path,
            value.get("file_name").and_then(Value::as_str),
            agent_id,
            session_id,
            remaining,
        )
    {
        attachments.push(attachment);
    }
    if let Some(items) = value.get("attachments").and_then(Value::as_array) {
        for item in items {
            if attachments.len() >= 128 || *remaining == 0 {
                break;
            }
            let path = item
                .get("path")
                .or_else(|| item.get("file_path"))
                .or_else(|| item.get("absolutePath"))
                .and_then(Value::as_str);
            if let Some(path) = path {
                let name = item
                    .get("name")
                    .or_else(|| item.get("filename"))
                    .or_else(|| item.get("fileName"))
                    .and_then(Value::as_str);
                if let Some(attachment) =
                    attachment_from_path(path, name, agent_id, session_id, remaining)
                {
                    attachments.push(attachment);
                }
            }
        }
    }
    if text.is_empty() && attachments.is_empty() {
        return Ok(None);
    }
    Ok(Some(Message {
        sequence,
        timestamp_ms: message_timestamp_ms(value),
        streaming: match kind {
            "send-message" => value.get("streaming"),
            "message" if role == "assistant" => value.get("isStreaming"),
            _ => None,
        }
        .and_then(Value::as_bool)
            == Some(true),
        role: role.to_owned(),
        text,
        attachments,
    }))
}

fn message_timestamp_ms(body: &Value) -> Option<u64> {
    // The transcript envelope has no time field. Its decoded body carries numeric
    // Unix milliseconds, unlike the protobuf JSON strings used for 64-bit fields.
    let milliseconds = body.get("timestampMs")?.as_f64()?;
    let max = (u64::MAX / 1_000_000) as f64;
    (1.0..=max)
        .contains(&milliseconds)
        .then_some(milliseconds as u64)
}

fn attachment_from_path(
    path: &str,
    name: Option<&str>,
    agent_id: &str,
    session_id: &str,
    remaining: &mut usize,
) -> Option<Attachment> {
    if path.len() > 8192 || path.chars().any(char::is_control) {
        return None;
    }
    let fallback = path
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("attachment");
    let name = name.unwrap_or(fallback);
    let name = &name[..utf8_floor(name, name.len().min(512))];
    if path.len() + name.len() + agent_id.len() + session_id.len() + 128 > *remaining {
        return None;
    }
    let attachment = Attachment {
        id: file_reference_id(&FileReference {
            path: path.to_owned(),
            agent_id: agent_id.to_owned(),
            session_id: session_id.to_owned(),
        }),
        name: name.to_owned(),
    };
    let cost = attachment.id.len() + attachment.name.len() + 64;
    if cost > *remaining {
        return None;
    }
    *remaining -= cost;
    Some(attachment)
}

fn utf8_floor(text: &str, mut limit: usize) -> usize {
    while !text.is_char_boundary(limit) {
        limit -= 1;
    }
    limit
}

fn bounded_text(text: &str, remaining: &mut usize) -> String {
    if text.len() <= *remaining {
        *remaining -= text.len();
        return text.to_owned();
    }
    const MARKER: &str = "\n[Truncated]";
    let marker = if *remaining >= MARKER.len() {
        MARKER
    } else {
        ""
    };
    let length = utf8_floor(text, remaining.saturating_sub(marker.len()));
    let value = format!("{}{marker}", &text[..length]);
    *remaining = 0;
    value
}

fn check_delivery(response: &Value) -> Result<()> {
    let delivery = response.get("delivery");
    if matches!(delivery.and_then(Value::as_u64), Some(1..=3))
        || matches!(
            delivery.and_then(Value::as_str),
            Some(
                "ACCEPTED_BOX"
                    | "ACCEPTED_TEMPORAL"
                    | "DUPLICATE"
                    | "GROK_BOT_USER_MESSAGE_DELIVERY_ACCEPTED_BOX"
                    | "GROK_BOT_USER_MESSAGE_DELIVERY_ACCEPTED_TEMPORAL"
                    | "GROK_BOT_USER_MESSAGE_DELIVERY_DUPLICATE"
            )
        )
    {
        return Ok(());
    }
    if let Some(refusal) = response.get("refusal") {
        let message = refusal
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("The service refused this message");
        // This field is a service-authored user-facing error, never a raw request dump.
        bail!("{}", message.chars().take(512).collect::<String>());
    }
    bail!("The service did not confirm that the message was accepted")
}

fn number(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn repeated_values<'a>(value: &'a Value, field: &str) -> Result<&'a [Value]> {
    match value.get(field) {
        Some(Value::Array(items)) => Ok(items),
        None => Ok(&[]),
        _ => bail!("The service returned an invalid list"),
    }
}

fn decode_bytes(encoded: &str, limit: u64) -> Result<Vec<u8>> {
    if encoded.len() as u64 > limit.saturating_mul(4) / 3 + 4 {
        bail!("The service returned too much file content");
    }
    let decoded = STANDARD
        .decode(encoded)
        .map_err(|_| anyhow!("The service returned invalid file content"))?;
    if decoded.len() as u64 > limit {
        bail!("The service returned too much file content");
    }
    Ok(decoded)
}

fn validate_chunk(offset: u64, total: u64, length: usize) -> Result<()> {
    let expected = total
        .checked_sub(offset)
        .ok_or_else(|| anyhow!("The service returned an invalid file size"))?
        .min(CHUNK_BYTES as u64);
    if length as u64 != expected {
        bail!("The attachment download was incomplete");
    }
    Ok(())
}

fn file_reference_id(reference: &FileReference) -> String {
    json!({"path":reference.path,"agent_id":reference.agent_id,"session_id":reference.session_id})
        .to_string()
}

fn random_uuid() -> Result<String> {
    let mut bytes = [0_u8; 16];
    vibe_rt::random::fill(&mut bytes)
        .map_err(|_| String::from("Secure randomness is unavailable"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut result = String::with_capacity(36);
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            result.push('-');
        }
        result.push_str(&format!("{byte:02x}"));
    }
    Ok(result)
}

struct TemporaryDownload {
    path: String,
}

impl TemporaryDownload {
    fn new(destination: &str) -> Result<(Self, File)> {
        let parent = fs::path::parent(destination).unwrap_or(".");
        if fs::path::file_name(destination).is_empty() {
            bail!("Choose a file destination");
        }
        let path = fs::path::join(
            parent,
            &format!(".grok-download-{}.partial", random_uuid()?),
        );
        let file = File::create_new(&path)
            .map_err(|_| String::from("Cannot create the downloaded file"))?;
        Ok((Self { path }, file))
    }
}

impl Drop for TemporaryDownload {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_revision_changes_only_with_content_relevant_fields() {
        let original = json!({"seq":"1","blobHash":"aa","unused":"x"});
        let reencoded = json!({"seq":1,"blobHash":"aa","unused":"y","bodyOmitted":false});
        assert_eq!(
            transcript_revision(1, core::slice::from_ref(&original)),
            transcript_revision(1, &[reencoded])
        );
        for changed in [
            json!({"seq":2,"blobHash":"aa"}),
            json!({"seq":1,"updatedSeq":"4","blobHash":"aa"}),
            json!({"seq":1,"blobHash":"bb"}),
            json!({"seq":1,"blobHash":"aa","body":"text"}),
            json!({"seq":1,"blobHash":"aa","bodyOmitted":true}),
        ] {
            assert_ne!(
                transcript_revision(1, core::slice::from_ref(&original)),
                transcript_revision(1, &[changed])
            );
        }
        assert_ne!(
            transcript_revision(1, core::slice::from_ref(&original)),
            transcript_revision(2, &[original])
        );
    }

    #[test]
    fn roster_keeps_viewer_session_and_backend_agent_id() {
        use metadata::parse_roster;
        let roster = parse_roster(&json!({"agents":[{"id":"database-id","agentId":"agent-1",
            "name":"Research","viewerSessionId":"viewer-2"}]}))
        .unwrap();
        assert_eq!(roster[0].title, "Research");
        assert_eq!(
            conversation_key(&roster[0].id).unwrap(),
            ("agent-1".to_owned(), "viewer-2".to_owned())
        );
        assert!(parse_roster(&json!({"agents":[{"name":"bad"}]})).is_err());
        assert!(parse_roster(&json!({})).unwrap().is_empty());
        assert!(repeated_values(&json!({}), "entries").unwrap().is_empty());
        assert!(repeated_values(&json!({"entries":false}), "entries").is_err());
    }

    #[test]
    fn transcript_preserves_human_text_assistant_text_and_attachment_context() {
        let mut remaining = TRANSCRIPT_BUDGET;
        let human = parse_message(
            &json!({"kind":"message","role":"user","content":"hello",
            "attachments":[{"path":"/workspace/test.txt","filename":"test.txt"}]}),
            "agent",
            "session",
            Some(17),
            &mut remaining,
        )
        .unwrap()
        .unwrap();
        assert_eq!(human.role, "user");
        assert_eq!(human.sequence, Some(17));
        assert_eq!(human.text, "hello");
        let reference = file_reference(&human.attachments[0]).unwrap();
        assert_eq!(reference.path, "/workspace/test.txt");
        assert_eq!(reference.session_id, "session");
        let assistant = parse_message(
            &json!({"kind":"send-message","message":{"type":"text","content":"reply"}}),
            "agent",
            "",
            None,
            &mut remaining,
        )
        .unwrap()
        .unwrap();
        assert_eq!(assistant.role, "assistant");
        assert_eq!(assistant.sequence, None);
        assert_eq!(assistant.text, "reply");
        assert!(
            parse_message(
                &json!({"kind":"tool-call","name":"command"}),
                "agent",
                "",
                None,
                &mut remaining
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn assistant_completion_markers_follow_the_two_verified_body_formats() {
        for (body, streaming) in [
            (
                json!({"kind":"send-message","streaming":true,"message":{"content":"partial"}}),
                true,
            ),
            (
                json!({"kind":"send-message","streaming":false,"message":{"content":"finished"}}),
                false,
            ),
            (
                json!({"kind":"message","role":"assistant","isStreaming":true,"content":"partial"}),
                true,
            ),
            (
                json!({"kind":"message","role":"user","isStreaming":true,"content":"user input"}),
                false,
            ),
            (
                json!({"kind":"message","role":"assistant","isStreaming":"true","content":"legacy"}),
                false,
            ),
        ] {
            let mut remaining = TRANSCRIPT_BUDGET;
            let message = parse_message(&body, "agent", "session", Some(7), &mut remaining)
                .unwrap()
                .unwrap();
            assert_eq!(message.streaming, streaming, "body {body}");
        }
    }

    #[test]
    fn message_timestamp_comes_from_the_decoded_body() {
        let mut remaining = TRANSCRIPT_BUDGET;
        let message = parse_message(
            &json!({"kind":"send-message","timestampMs":1_767_225_600_000_u64,
                "message":{"type":"text","content":"reply"}}),
            "agent",
            "session",
            Some(17),
            &mut remaining,
        )
        .unwrap()
        .unwrap();
        assert_eq!(message.timestamp_ms, Some(1_767_225_600_000));

        for payload in [
            json!({}),
            json!({"sentAtMs":1_767_225_600_000_u64}),
            json!({"timestampMs":null}),
            json!({"timestampMs":"1767225600000"}),
            json!({"timestampMs":0}),
            json!({"timestampMs":-1}),
            json!({"timestampMs":u64::MAX}),
        ] {
            assert_eq!(message_timestamp_ms(&payload), None, "{payload}");
        }
    }

    #[test]
    fn http_success_without_delivery_acceptance_does_not_count_as_send() {
        for delivery in [json!(1), json!(2), json!(3), json!("ACCEPTED_TEMPORAL")] {
            assert!(check_delivery(&json!({"delivery":delivery})).is_ok());
        }
        assert!(check_delivery(&json!({"dispatched":true})).is_err());
        assert!(
            check_delivery(
                &json!({"delivery":"REFUSED","refusal":{"message":"Credits exhausted"}})
            )
            .unwrap_err()
            .to_string()
            .contains("Credits exhausted")
        );
    }

    #[test]
    fn partial_zero_and_oversized_chunk_payloads_are_rejected() {
        assert!(validate_chunk(0, CHUNK_BYTES as u64 + 1, CHUNK_BYTES).is_ok());
        assert!(validate_chunk(CHUNK_BYTES as u64, CHUNK_BYTES as u64 + 1, 1).is_ok());
        assert!(validate_chunk(0, 82, 81).is_err());
        assert!(validate_chunk(0, 82, 0).is_err());
        assert!(validate_chunk(83, 82, 0).is_err());
        assert!(decode_bytes(&STANDARD.encode([1_u8, 2, 3]), 2).is_err());
        assert!(decode_bytes("invalid!", 8).is_err());
    }

    #[test]
    fn transcript_budget_counts_retained_utf8_text_and_attachment_references() {
        let mut remaining = TRANSCRIPT_BUDGET;
        let text = "é".repeat(TRANSCRIPT_BUDGET);
        let message = parse_message(
            &json!({"kind":"message","role":"user","content":text}),
            "agent",
            "",
            None,
            &mut remaining,
        )
        .unwrap()
        .unwrap();
        assert!(message.text.len() <= TRANSCRIPT_BUDGET);
        assert!(message.text.ends_with("[Truncated]"));
        assert_eq!(remaining, 0);
        assert!(core::str::from_utf8(message.text.as_bytes()).is_ok());
        let mut remaining = 1024;
        let before = remaining;
        let attachment = attachment_from_path(
            "/data/Transfer/fixture.txt",
            Some("fixture.txt"),
            "agent",
            "",
            &mut remaining,
        )
        .unwrap();
        assert_eq!(
            before - remaining,
            attachment.id.len() + attachment.name.len() + 64
        );
    }
}
