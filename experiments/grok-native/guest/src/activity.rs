//! Read-only bot activity from the account's routine service.

use alloc::{string::String, vec::Vec};
use serde_json::{Value, json};
use vibe_rt::time::Instant;

use crate::{auth::Client, roster_settings::agent_id};

const MAX_ROUTINES: usize = 128;
const MAX_NAME_CHARS: usize = 120;
const MAX_TRIGGER_CHARS: usize = 160;

/// A routine visible to the authenticated viewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRoutine {
    pub name: String,
    pub trigger: Option<String>,
    pub enabled: bool,
}

/// Activity for one conversation, keyed so a selection change cannot show stale routines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotActivity {
    pub conversation_id: String,
    pub routines: Option<Vec<BotRoutine>>,
}

impl Client {
    /// Loads routine names, schedule descriptions, and enabled status for a bot.
    pub(crate) fn read_bot_routines(
        &self,
        conversation_id: &str,
        deadline: Instant,
    ) -> Result<Vec<BotRoutine>, String> {
        let id = agent_id(conversation_id).ok_or("Invalid conversation for the routine list")?;
        let response = self.rpc_until(
            "GrokBotService",
            "ListGrokBotAgentRoutines",
            json!({"agentId": id}),
            deadline,
        )?;
        parse_routines(&response)
    }
}

fn parse_routines(response: &Value) -> Result<Vec<BotRoutine>, String> {
    let response = response.as_object().ok_or("Invalid routine response")?;
    let Some(routines) = response.get("routines") else {
        return Ok(Vec::new());
    };
    let routines = routines.as_array().ok_or("Invalid routine list")?;
    Ok(routines
        .iter()
        .filter_map(parse_routine)
        .take(MAX_ROUTINES)
        .collect())
}

fn parse_routine(value: &Value) -> Option<BotRoutine> {
    let name = line(value.get("name"), MAX_NAME_CHARS)?;
    let trigger = line(value.get("triggerDescription"), MAX_TRIGGER_CHARS)
        .or_else(|| line(value.get("schedule"), MAX_TRIGGER_CHARS));
    let enabled = match value.get("isEnabled") {
        Some(value) => value.as_bool()?,
        None => false,
    };
    Some(BotRoutine {
        name,
        trigger,
        enabled,
    })
}

fn line(value: Option<&Value>, limit: usize) -> Option<String> {
    let mut text = String::new();
    let mut remaining = limit;
    let mut space = false;
    for character in value?.as_str()?.chars() {
        if character.is_whitespace() {
            space = !text.is_empty();
        } else if !character.is_control() {
            if remaining <= usize::from(space) {
                break;
            }
            if space {
                text.push(' ');
                remaining -= 1;
                space = false;
            }
            text.push(character);
            remaining -= 1;
        }
    }
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_named_routines_and_the_services_enabled_flags() {
        let response = json!({"routines": [
            {"name":"  Daily report ","triggerDescription":"Every day\n at 6:00","schedule":"0 6 * * *","isEnabled":true},
            {"name":"Digest","schedule":"0 9 * * 1"},
            {"name":"","isEnabled":true},
            {"name":"Malformed status","isEnabled":"yes"}
        ]});
        let routines = parse_routines(&response).unwrap();
        assert_eq!(routines.len(), 2);
        assert_eq!(routines[0].name, "Daily report");
        assert_eq!(routines[0].trigger.as_deref(), Some("Every day at 6:00"));
        assert!(routines[0].enabled);
        assert_eq!(routines[1].trigger.as_deref(), Some("0 9 * * 1"));
        assert!(!routines[1].enabled);
        assert!(parse_routines(&json!({})).unwrap().is_empty());
        assert!(parse_routines(&json!({"routines": false})).is_err());
    }

    #[test]
    fn routine_labels_and_card_count_are_bounded() {
        let name = "🦀".repeat(MAX_NAME_CHARS + 5);
        let routines = alloc::vec![json!({"name":name}); MAX_ROUTINES + 10];
        let result = parse_routines(&json!({"routines":routines})).unwrap();
        assert_eq!(result.len(), MAX_ROUTINES);
        assert_eq!(result[0].name.chars().count(), MAX_NAME_CHARS);
    }
}
