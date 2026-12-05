//! Grok Bot pins and named sidebar sections, scoped to the authenticated account.

use alloc::{string::String, vec::Vec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vibe_rt::time::Instant;

use crate::auth::{Client, random_uuid};

const SERVICE: &str = "GrokBotService";
const INVALID_RESPONSE: &str = "The service returned invalid conversation settings.";
const MAX_ID_BYTES: usize = 512;
const MAX_GROUP_LABEL_BYTES: usize = 4096;
const MAX_GROUP_NAME_CHARS: usize = 80;
const MAX_GROUPS: usize = 256;
const MAX_MEMBERS: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SidebarSettings {
    pub pinned_agent_ids: Vec<String>,
    pub sections: Vec<SidebarSection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarSection {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub agent_ids: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum SidebarChange {
    SetPinned {
        agent_id: String,
        pinned: bool,
    },
    CreateGroup {
        name: String,
        agent_id: Option<String>,
    },
    RenameGroup {
        id: String,
        name: String,
    },
    MoveBot {
        agent_id: String,
        group_id: Option<String>,
    },
    RemoveGroup {
        id: String,
    },
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireSettings {
    pinned_agents: Option<WirePins>,
    sidebar_sections: Option<WireSections>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePins {
    #[serde(default)]
    agent_ids: Vec<String>,
}

#[derive(Deserialize)]
struct WireSections {
    #[serde(default)]
    sections: Vec<SidebarSection>,
}

impl Client {
    pub(crate) fn read_sidebar_until(&self, deadline: Instant) -> Result<SidebarSettings, String> {
        let reply = self.rpc_until(
            SERVICE,
            "GetGrokBotUserRuntimeSettings",
            json!({}),
            deadline,
        )?;
        let wire = decode_sidebar(reply)?;
        to_sidebar(wire)
    }

    pub(crate) fn change_sidebar(&self, change: SidebarChange) -> Result<SidebarSettings, String> {
        // Refresh before applying each intent, preserving changes made on other devices.
        let before = to_sidebar(decode_sidebar(self.rpc(
            SERVICE,
            "GetGrokBotUserRuntimeSettings",
            json!({}),
        )?)?)?;
        let new_id = matches!(change, SidebarChange::CreateGroup { .. })
            .then(random_uuid)
            .transpose()?;
        let after = apply_change(&before, change.clone(), new_id.clone())?;
        let Some(patch) = encode_patch(&before, &after) else {
            return Ok(before);
        };
        let reply = self.rpc(SERVICE, "UpdateGrokBotUserRuntimeSettings", patch)?;
        let mut wire = decode_sidebar(reply)?;
        if (after.pinned_agent_ids != before.pinned_agent_ids && wire.pinned_agents.is_none())
            || (after.sections != before.sections && wire.sidebar_sections.is_none())
        {
            return Err("The service did not confirm the conversation settings update.".into());
        }
        // Some server versions return only the settings fields affected by the update.
        if wire.pinned_agents.is_none() {
            wire.pinned_agents = Some(WirePins {
                agent_ids: before.pinned_agent_ids,
            });
        }
        if wire.sidebar_sections.is_none() {
            wire.sidebar_sections = Some(WireSections {
                sections: before.sections,
            });
        }
        let observed = to_sidebar(wire)?;
        if !confirms_change(&observed, &change, &after, new_id.as_deref()) {
            return Err(
                "The service did not apply the requested conversation settings change.".into(),
            );
        }
        Ok(observed)
    }
}

/// Map a current conversation key to the bot ID used by account settings.
pub(crate) fn agent_id(conversation_id: &str) -> Option<String> {
    let (agent, _session): (String, String) = serde_json::from_str(conversation_id).ok()?;
    valid_id(&agent).then_some(agent)
}

pub(crate) fn group_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_GROUP_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err("Enter a group name with up to 80 characters.".into());
    }
    Ok(String::from(name))
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= MAX_ID_BYTES && !id.chars().any(char::is_control)
}

fn valid_ids(ids: &[String]) -> bool {
    ids.len() <= MAX_MEMBERS && ids.iter().all(|id| valid_id(id))
}

fn decode_sidebar(mut reply: Value) -> Result<WireSettings, String> {
    match reply
        .as_object_mut()
        .ok_or(INVALID_RESPONSE)?
        .remove("settings")
    {
        None | Some(Value::Null) => Ok(WireSettings::default()),
        Some(value) => serde_json::from_value(value).map_err(|_| INVALID_RESPONSE.into()),
    }
}

fn to_sidebar(wire: WireSettings) -> Result<SidebarSettings, String> {
    let pins = wire
        .pinned_agents
        .map_or_else(Vec::new, |value| value.agent_ids);
    let sections = wire
        .sidebar_sections
        .map_or_else(Vec::new, |value| value.sections);
    if !valid_ids(&pins)
        || sections.len() > MAX_GROUPS
        || sections.iter().any(|section| {
            !valid_id(&section.id)
                || section.name.len() > MAX_GROUP_LABEL_BYTES
                || !valid_ids(&section.agent_ids)
        })
    {
        return Err(INVALID_RESPONSE.into());
    }
    Ok(SidebarSettings {
        pinned_agent_ids: pins,
        sections,
    })
}

pub(crate) fn apply_change(
    before: &SidebarSettings,
    change: SidebarChange,
    new_id: Option<String>,
) -> Result<SidebarSettings, String> {
    let mut after = before.clone();
    match change {
        SidebarChange::SetPinned { agent_id, pinned } => {
            check_agent(&agent_id)?;
            let ids = &mut after.pinned_agent_ids;
            if pinned && !ids.contains(&agent_id) {
                if ids.len() >= MAX_MEMBERS {
                    return Err("Unpin a conversation before pinning another.".into());
                }
                ids.push(agent_id);
            } else if !pinned {
                ids.retain(|id| id != &agent_id);
            }
        }
        SidebarChange::CreateGroup { name, agent_id } => {
            if after.sections.len() >= MAX_GROUPS {
                return Err("Remove a group before creating another.".into());
            }
            let id = new_id.ok_or("Could not create a group identifier.")?;
            after.sections.push(SidebarSection {
                id: id.clone(),
                name: group_name(&name)?,
                agent_ids: Vec::new(),
            });
            if let Some(agent_id) = agent_id {
                move_bot(&mut after.sections, agent_id, Some(id))?;
            }
        }
        SidebarChange::RenameGroup { id, name } => {
            group(&mut after.sections, &id)?.name = group_name(&name)?;
        }
        SidebarChange::MoveBot { agent_id, group_id } => {
            move_bot(&mut after.sections, agent_id, group_id)?;
        }
        SidebarChange::RemoveGroup { id } => {
            after.sections.retain(|section| section.id != id);
        }
    }
    Ok(after)
}

fn group<'a>(
    sections: &'a mut [SidebarSection],
    id: &str,
) -> Result<&'a mut SidebarSection, String> {
    sections
        .iter_mut()
        .find(|section| section.id == id)
        .ok_or_else(|| "This group no longer exists.".into())
}

fn check_agent(agent_id: &str) -> Result<(), String> {
    if valid_id(agent_id) {
        Ok(())
    } else {
        Err("This conversation has an invalid bot identifier.".into())
    }
}

fn move_bot(
    sections: &mut [SidebarSection],
    agent_id: String,
    group_id: Option<String>,
) -> Result<(), String> {
    check_agent(&agent_id)?;
    if let Some(id) = &group_id {
        let target = group(sections, id)?;
        if !target.agent_ids.contains(&agent_id) {
            if target.agent_ids.len() == MAX_MEMBERS {
                return Err("This group is full.".into());
            }
            target.agent_ids.push(agent_id.clone());
        }
    }
    for section in sections {
        if group_id.as_deref() != Some(section.id.as_str()) {
            section.agent_ids.retain(|member| member != &agent_id);
        }
    }
    Ok(())
}

fn encode_patch(before: &SidebarSettings, after: &SidebarSettings) -> Option<Value> {
    if before.pinned_agent_ids != after.pinned_agent_ids {
        Some(json!({"pinnedAgents": {"agentIds": after.pinned_agent_ids}}))
    } else if before.sections != after.sections {
        Some(json!({
            "sidebarSections": {"sections": after.sections},
            "sidebarSectionsBase": {"sections": before.sections},
        }))
    } else {
        None
    }
}

/// A concurrent section edit can merge cleanly while also changing unrelated groups.
/// Verify the intended effect against the server response without comparing entire snapshots.
fn confirms_change(
    observed: &SidebarSettings,
    change: &SidebarChange,
    desired: &SidebarSettings,
    created: Option<&str>,
) -> bool {
    let names_match = |id: &str| {
        group_label(observed, id)
            .zip(group_label(desired, id))
            .is_some_and(|(seen, wanted)| seen == wanted)
    };
    match change {
        SidebarChange::SetPinned { agent_id, pinned } => {
            observed.pinned_agent_ids.contains(agent_id) == *pinned
        }
        SidebarChange::CreateGroup { agent_id, .. } => created.is_some_and(|id| {
            names_match(id)
                && agent_id
                    .as_ref()
                    .is_none_or(|agent| group_assignment(observed, agent, Some(id)))
        }),
        SidebarChange::RenameGroup { id, .. } => names_match(id),
        SidebarChange::MoveBot { agent_id, group_id } => {
            group_assignment(observed, agent_id, group_id.as_deref())
        }
        SidebarChange::RemoveGroup { id } => {
            observed.sections.iter().all(|section| section.id != *id)
        }
    }
}

fn group_label<'a>(settings: &'a SidebarSettings, id: &str) -> Option<&'a str> {
    settings
        .sections
        .iter()
        .find(|section| section.id == id)
        .map(|section| section.name.as_str())
}

fn group_assignment(settings: &SidebarSettings, agent: &str, target: Option<&str>) -> bool {
    let mut groups = settings
        .sections
        .iter()
        .filter(|group| group.agent_ids.iter().any(|id| id == agent));
    groups.next().map(|group| group.id.as_str()) == target && groups.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn decodes_server_pins_and_named_sections() {
        let reply = json!({"settings": {
            "pinnedAgents": {"agentIds": ["bot"]}, "sidebarSections": {
                "sections": [{"id":"a", "name":"Build", "agentIds":["bot"]}, {"id":"b", "name":"Ops"}]
            }, "jobRole": "unchanged"
        }});
        let sidebar = to_sidebar(decode_sidebar(reply).unwrap()).unwrap();
        assert_eq!(sidebar.pinned_agent_ids, ["bot"]);
        assert_eq!(sidebar.sections[0].agent_ids, ["bot"]);
        assert!(sidebar.sections[1].agent_ids.is_empty());
        assert!(decode_sidebar(json!({"settings": {"sidebarSections": false}})).is_err());
    }

    #[test]
    fn section_moves_preserve_pins_and_encode_concurrent_merge_base() {
        let before = SidebarSettings {
            pinned_agent_ids: vec!["bot".into()],
            sections: vec![
                SidebarSection {
                    id: "origin".into(),
                    name: "Ops".into(),
                    agent_ids: vec!["bot".into(), "other".into()],
                },
                SidebarSection {
                    id: "target".into(),
                    name: "Build".into(),
                    agent_ids: vec![],
                },
            ],
        };
        let after = apply_change(
            &before,
            SidebarChange::MoveBot {
                agent_id: "bot".into(),
                group_id: Some("target".into()),
            },
            None,
        )
        .unwrap();
        assert_eq!(after.pinned_agent_ids, before.pinned_agent_ids);
        assert_eq!(after.sections[0].agent_ids, ["other"]);
        assert_eq!(after.sections[1].agent_ids, ["bot"]);
        let patch = encode_patch(&before, &after).unwrap();
        assert_eq!(
            patch,
            json!({"sidebarSections": {"sections":after.sections}, "sidebarSectionsBase":{"sections":before.sections}})
        );
    }

    #[test]
    fn pin_changes_omit_sidebar_sections_and_target_the_same_bot_across_sessions() {
        let id = agent_id(r#"["bot","viewer-session-1"]"#).unwrap();
        assert_eq!(Some(id.clone()), agent_id(r#"["bot","viewer-session-2"]"#));
        let before = SidebarSettings {
            pinned_agent_ids: vec!["first".into()],
            ..SidebarSettings::default()
        };
        let after = apply_change(
            &before,
            SidebarChange::SetPinned {
                agent_id: id,
                pinned: true,
            },
            None,
        )
        .unwrap();
        assert_eq!(
            encode_patch(&before, &after),
            Some(json!({"pinnedAgents":{"agentIds":["first","bot"]}}))
        );
    }

    #[test]
    fn group_lifecycle_keeps_conversations_independent_of_sections() {
        let empty = SidebarSettings::default();
        let create = SidebarChange::CreateGroup {
            name: "  Projects  ".into(),
            agent_id: Some("bot".into()),
        };
        let created = apply_change(&empty, create.clone(), Some("group-id".into())).unwrap();
        assert_eq!(created.sections[0].name, "Projects");
        assert!(confirms_change(
            &created,
            &create,
            &created,
            Some("group-id")
        ));
        assert!(!confirms_change(
            &empty,
            &create,
            &created,
            Some("group-id")
        ));

        let renamed = apply_change(
            &created,
            SidebarChange::RenameGroup {
                id: "group-id".into(),
                name: "Ops".into(),
            },
            None,
        )
        .unwrap();
        assert_eq!(renamed.sections[0].name, "Ops");
        assert_eq!(renamed.sections[0].agent_ids, ["bot"]);

        let ungrouped = apply_change(
            &renamed,
            SidebarChange::MoveBot {
                agent_id: "bot".into(),
                group_id: None,
            },
            None,
        )
        .unwrap();
        assert!(ungrouped.sections[0].agent_ids.is_empty());
        let removed = apply_change(
            &ungrouped,
            SidebarChange::RemoveGroup {
                id: "group-id".into(),
            },
            None,
        )
        .unwrap();
        assert_eq!(removed, empty);
    }
}
