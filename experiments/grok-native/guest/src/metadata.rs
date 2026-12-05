//! Bot profile identifiers and bounded account conversation previews.

use alloc::{
    borrow::ToOwned,
    collections::BTreeMap,
    string::{String, ToString},
    vec::Vec,
};
use serde_json::{Value, json};
use vibe_rt::time::Instant;

use crate::{
    auth::Client,
    model::{BotAvatar, BotHarness, Conversation},
};

use super::{Result, SERVICE, conversation_key, repeated_values};

const MAX_TITLE_CHARS: usize = 160;
const MAX_PREVIEW_CHARS: usize = 160;
const MAX_AVATAR_TOKEN_BYTES: usize = 32;
const AGENT_STATUS_BATCH: usize = 100;

impl Client {
    /// Loads the user's existing bot conversations and avatar profile identifiers.
    pub fn list_conversations(&self, deadline: Instant) -> Result<Vec<Conversation>> {
        let response = self.rpc_until(
            SERVICE,
            "ListGrokBotAgents",
            json!({"includeTeamAgents":true}),
            deadline,
        )?;
        parse_roster(&response)
    }

    /// Refreshes the readable sidebar previews for the supplied conversation keys.
    /// Returns true when visible state changed. An incomplete or failed read leaves
    /// the prior previews available for the next sync attempt.
    pub(crate) fn load_conversation_previews(
        &self,
        conversations: &mut [Conversation],
        deadline: Instant,
    ) -> Result<bool> {
        let ids = conversations
            .iter()
            .map(|conversation| conversation_key(&conversation.id).map(|(agent, _session)| agent))
            .collect::<Result<Vec<_>>>()?;
        let mut requested: Vec<_> = ids.iter().map(String::as_str).collect();
        requested.sort_unstable();
        requested.dedup();

        let mut previews = BTreeMap::new();
        for batch in requested.chunks(AGENT_STATUS_BATCH) {
            let response = self.rpc_until(
                SERVICE,
                "ListGrokBotAgentStatuses",
                json!({"agentIds":batch}),
                deadline,
            )?;
            previews.extend(status_previews(&response)?);
        }
        Ok(apply_previews(conversations, &ids, &previews))
    }
}

pub(super) fn parse_roster(response: &Value) -> Result<Vec<Conversation>> {
    repeated_values(response, "agents")?
        .iter()
        .map(|agent| {
            let id = agent
                .get("agentId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or("The service returned an invalid conversation")?;
            let viewer_session = agent
                .get("viewerSessionId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let title = display_title(agent.get("name"))
                .or_else(|| display_title(agent.get("title")))
                .unwrap_or_else(|| "Conversation".into());
            Ok(Conversation {
                id: json!([id, viewer_session]).to_string(),
                title,
                avatar: BotAvatar {
                    shape: avatar_token(agent.get("avatarShape")),
                    color: avatar_token(agent.get("avatarColor")),
                },
                preview: None,
                harness: harness(agent.get("harness")),
            })
        })
        .collect()
}

fn harness(value: Option<&Value>) -> BotHarness {
    match value {
        None | Some(Value::Null) => BotHarness::Box,
        Some(Value::String(name)) if name.is_empty() || name == "box" => BotHarness::Box,
        Some(Value::String(name)) if name == "temporal" => BotHarness::Temporal,
        _ => BotHarness::Unsupported,
    }
}

fn display_title(value: Option<&Value>) -> Option<String> {
    let title: String = value?
        .as_str()?
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    (!title.trim().is_empty()).then_some(title)
}

fn avatar_token(value: Option<&Value>) -> Option<String> {
    let token = value?.as_str()?.trim();
    if token.is_empty()
        || token.len() > MAX_AVATAR_TOKEN_BYTES
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return None;
    }
    Some(token.to_ascii_lowercase())
}

/// A missing client status is an absence of evidence. A returned client state with
/// no text confirms there is no preview, so an older rendered preview can clear.
fn status_previews(response: &Value) -> Result<BTreeMap<String, Option<String>>> {
    let mut previews = BTreeMap::new();
    for status in repeated_values(response, "statuses")? {
        let Some(id) = status
            .get("agentId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 512)
        else {
            continue;
        };
        let Some(client) = status.get("client").filter(|client| client.is_object()) else {
            continue;
        };
        let primary = match client.get("lastMessagePreview") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => clean_preview(text),
            Some(_) => continue,
        };
        let preview = primary
            .or_else(|| clean_preview(client.pointer("/lastEntryPreview/text/text")?.as_str()?));
        previews.insert(id.to_owned(), preview);
    }
    Ok(previews)
}

fn apply_previews(
    conversations: &mut [Conversation],
    ids: &[String],
    previews: &BTreeMap<String, Option<String>>,
) -> bool {
    let mut changed = false;
    for (conversation, id) in conversations.iter_mut().zip(ids) {
        if let Some(preview) = previews.get(id)
            && conversation.preview != *preview
        {
            conversation.preview.clone_from(preview);
            changed = true;
        }
    }
    changed
}

fn clean_preview(raw: &str) -> Option<String> {
    let mut preview = String::new();
    let mut remaining = MAX_PREVIEW_CHARS;
    let mut separator = false;
    for character in raw.chars() {
        if character.is_whitespace() {
            separator = !preview.is_empty();
        } else if !character.is_control() {
            if remaining <= usize::from(separator) {
                break;
            }
            if separator {
                preview.push(' ');
                remaining -= 1;
                separator = false;
            }
            preview.push(character);
            remaining -= 1;
        }
    }
    (!preview.is_empty()).then_some(preview)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn roster_reads_bounded_avatar_tokens_and_keeps_legacy_bots() {
        let conversations = parse_roster(&json!({"agents": [
            {"agentId":"branded", "name":"Bót", "avatarShape":"squircle", "avatarColor":" Violet ", "avatarUrl":"https://example.invalid/private"},
            {"agentId":"legacy", "title":"Legacy", "avatarShape":"https://example.invalid/private"},
            {"agentId":"cropped", "name":"é".repeat(165), "avatarColor":"a".repeat(33)}
        ]})).unwrap();
        assert_eq!(conversations[0].avatar.shape.as_deref(), Some("squircle"));
        assert_eq!(conversations[0].avatar.color.as_deref(), Some("violet"));
        assert_eq!(conversations[0].preview, None);
        assert_eq!(conversations[1].avatar, BotAvatar::default());
        assert_eq!(conversations[1].title, "Legacy");
        assert_eq!(conversations[2].title.chars().count(), MAX_TITLE_CHARS);
        assert_eq!(conversations[2].avatar.color, None);
    }

    #[test]
    fn roster_distinguishes_supported_backend_families_and_legacy_omission() {
        let roster = parse_roster(&json!({"agents":[
            {"agentId":"temporal", "harness":"temporal"},
            {"agentId":"explicit-box", "harness":"box"},
            {"agentId":"legacy"},
            {"agentId":"empty-legacy", "harness":""},
            {"agentId":"unknown", "harness":"Temporal"},
            {"agentId":"malformed", "harness":false}
        ]}))
        .unwrap();
        let families: Vec<_> = roster
            .iter()
            .map(|conversation| conversation.harness)
            .collect();
        assert_eq!(
            families,
            [
                BotHarness::Temporal,
                BotHarness::Box,
                BotHarness::Box,
                BotHarness::Box,
                BotHarness::Unsupported,
                BotHarness::Unsupported,
            ]
        );
    }

    #[test]
    fn statuses_use_agent_identity_across_sessions_and_keep_missing_previews() {
        let response = json!({"statuses": [
            {"agentId":"fallback", "client":{"lastEntryPreview":{"text":{"text":" \n A fallback\u{0007}  "}}}},
            {"agentId":"one", "client":{"lastMessagePreview":"Message\n\npreview", "lastEntryPreview":{"text":{"text":"Ignored fallback"}}}},
            {"agentId":"two", "client":{}},
            {"agentId":"three", "live":{}},
            {"agentId":"four", "client":{"lastMessagePreview":false}}
        ]});
        let previews = status_previews(&response).unwrap();
        assert_eq!(previews["fallback"].as_deref(), Some("A fallback"));
        let ids = vec![
            "one".into(),
            "two".into(),
            "three".into(),
            "four".into(),
            "one".into(),
        ];
        let mut conversations: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| Conversation {
                id: json!([id, i.to_string()]).to_string(),
                preview: Some("cached".into()),
                ..Conversation::default()
            })
            .collect();
        assert!(apply_previews(&mut conversations, &ids, &previews));
        assert_eq!(conversations[0].preview.as_deref(), Some("Message preview"));
        assert_eq!(conversations[1].preview, None);
        assert_eq!(conversations[2].preview.as_deref(), Some("cached"));
        assert_eq!(conversations[3].preview.as_deref(), Some("cached"));
        assert_eq!(conversations[0].preview, conversations[4].preview);
        assert!(!apply_previews(&mut conversations, &ids, &previews));
        assert!(status_previews(&json!({"statuses":false})).is_err());
    }

    #[test]
    fn previews_are_one_line_unicode_and_bounded() {
        assert_eq!(clean_preview("\t\u{0007}  "), None);
        assert_eq!(clean_preview(" 日\n　月 ").as_deref(), Some("日 月"));
        let large = "🦀".repeat(MAX_PREVIEW_CHARS + 1);
        assert_eq!(
            clean_preview(&large).unwrap().chars().count(),
            MAX_PREVIEW_CHARS
        );
    }
}
