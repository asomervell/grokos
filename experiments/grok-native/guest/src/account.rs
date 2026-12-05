//! Account settings read through the same authenticated Dashboard service as Grok Bot.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use serde_json::{Value, json};
use vibe_rt::time::Instant;

use crate::auth::Client;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountIdentity {
    pub id: String,
    pub name: String,
    pub email: String,
    pub team: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkedAccount {
    pub id: String,
    pub name: String,
    pub email: String,
    pub current: bool,
    pub team: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountUsage {
    /// Percentage in hundredths, bounded to a maximum of 100%.
    pub percent_hundredths: Option<u32>,
    pub plan: Option<String>,
    pub next_reset: Option<String>,
    pub has_available_usage: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountSettings {
    pub identity: AccountIdentity,
    pub linked_accounts: Vec<LinkedAccount>,
    pub team_members: Vec<AccountIdentity>,
    pub usage: Option<AccountUsage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountPage {
    Billing,
    Usage,
}

impl AccountPage {
    pub fn url(self) -> &'static str {
        match self {
            Self::Billing => "https://cursor.com/dashboard?tab=billing",
            Self::Usage => "https://cursor.com/dashboard/spending",
        }
    }
}

pub(crate) struct AccountRead {
    pub settings: AccountSettings,
    pub warning: String,
}

impl Client {
    pub(crate) fn read_account(&self, deadline: Instant) -> Result<AccountRead, String> {
        let me = self.rpc_until("DashboardService", "GetMe", json!({}), deadline)?;
        let mut identity = parse_identity(&me)?;
        let mut warnings = Vec::new();
        let mut team_members = Vec::new();
        let mut usage = None;
        let team_id = self.current_team_id().or_else(|| number(&me, "teamId"));
        match self.rpc_until("DashboardService", "GetTeams", json!({}), deadline) {
            Ok(teams) => {
                if let Some(team_id) = team_id {
                    identity.team = team_name(&teams, team_id).or(identity.team);
                }
            }
            Err(_) => warnings.push("Team details could not be loaded."),
        }
        if let Some(team_id) = team_id {
            match self.rpc_until(
                "DashboardService",
                "GetTeamMembers",
                json!({"teamId":team_id}),
                deadline,
            ) {
                Ok(members) => match parse_members(&members, identity.team.as_deref()) {
                    Ok(members) => team_members = members,
                    Err(_) => warnings.push("Team members could not be loaded."),
                },
                Err(_) => warnings.push("Team members could not be loaded."),
            }
        }
        match self.rpc_until(
            "DashboardService",
            "GetSandUsageStatus",
            json!({}),
            deadline,
        ) {
            Ok(value) => usage = Some(parse_usage(&value)),
            Err(_) => warnings.push("Usage could not be loaded."),
        }
        self.remember_account(&identity)?;
        let linked_accounts = self.saved_accounts()?;
        Ok(AccountRead {
            settings: AccountSettings {
                identity,
                linked_accounts,
                team_members,
                usage,
            },
            warning: warnings.join(" "),
        })
    }

    pub(crate) fn update_account_name(&self, name: &str) -> Result<(), String> {
        let (first_name, last_name) = split_name(name)?;
        self.rpc(
            "DashboardService",
            "UpdateUserName",
            json!({"firstName":first_name,"lastName":last_name}),
        )?;
        Ok(())
    }
}

fn bounded(value: Option<&Value>, limit: usize) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty() && text.len() <= limit && !text.chars().any(char::is_control))
        .then(|| text.to_string())
}

fn identifier(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(_) => bounded(value, 256),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn number(value: &Value, field: &str) -> Option<u64> {
    let value = value.get(field)?;
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| *n != 0)
}

pub(crate) fn parse_identity(value: &Value) -> Result<AccountIdentity, String> {
    let id = identifier(value.get("authId"))
        .or_else(|| identifier(value.get("userId")))
        .ok_or("The account response did not include an identity.")?;
    let first = bounded(value.get("firstName"), 128).unwrap_or_default();
    let last = bounded(value.get("lastName"), 128).unwrap_or_default();
    let name = format!("{first} {last}").trim().to_string();
    let email = bounded(value.get("email"), 320).unwrap_or_default();
    Ok(AccountIdentity {
        id,
        name,
        email,
        team: bounded(value.get("teamName"), 256),
    })
}

fn team_name(value: &Value, id: u64) -> Option<String> {
    value
        .get("teams")?
        .as_array()?
        .iter()
        .take(100)
        .find(|team| number(team, "id") == Some(id))
        .and_then(|team| bounded(team.get("name"), 256))
}

fn parse_members(value: &Value, team: Option<&str>) -> Result<Vec<AccountIdentity>, String> {
    let members = value
        .get("teamMembers")
        .and_then(Value::as_array)
        .ok_or("The team response did not include members.")?;
    if members.len() > 1000 {
        return Err("The team member list is too large.".into());
    }
    Ok(members
        .iter()
        .filter(|v| v.get("isRemoved").and_then(Value::as_bool) != Some(true))
        .filter_map(|v| {
            Some(AccountIdentity {
                id: identifier(v.get("id"))?,
                name: bounded(v.get("name"), 256).unwrap_or_default(),
                email: bounded(v.get("email"), 320).unwrap_or_default(),
                team: team.map(String::from),
            })
        })
        .collect())
}

fn parse_usage(value: &Value) -> AccountUsage {
    AccountUsage {
        percent_hundredths: value
            .get("usagePercent")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| (n.min(100.0) * 100.0) as u32),
        plan: bounded(value.get("grokPlanLabel"), 128),
        next_reset: bounded(value.get("nextResetTimestampUtc"), 128),
        has_available_usage: value.get("hasAvailableUsage").and_then(Value::as_bool),
    }
}

fn split_name(name: &str) -> Result<(String, String), String> {
    if name.len() > 256 || name.chars().any(char::is_control) {
        return Err("Enter a shorter account name without control characters.".into());
    }
    let mut words = name.split_whitespace();
    let first = words.next().ok_or("Enter an account name.")?.to_string();
    let last = words.collect::<Vec<_>>().join(" ");
    Ok((first, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_profile_uses_service_identity_and_no_guessed_name() {
        let identity = parse_identity(&json!({"authId":"fixture-user", "firstName":" Avery ","lastName":" Rowan ","email":"avery@example.invalid","teamName":"Studio"})).unwrap();
        assert_eq!(identity.name, "Avery Rowan");
        assert_eq!(identity.email, "avery@example.invalid");
        assert_eq!(identity.team.as_deref(), Some("Studio"));
        assert!(parse_identity(&json!({"email":"x@example.invalid"})).is_err());
    }

    #[test]
    fn removed_team_members_are_not_presented_as_saved_accounts() {
        let members = parse_members(&json!({"teamMembers":[{"id":7,"name":"Avery","email":"a@example.invalid"},{"id":8,"isRemoved":true},{"id":9,"name":"Sam"}]}), Some("Studio")).unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members[0].id, "7");
        assert_eq!(members[0].team.as_deref(), Some("Studio"));
    }

    #[test]
    fn name_edit_matches_service_word_split_and_rejects_invalid_input() {
        assert_eq!(
            split_name("  Avery  Rowan Lee  ").unwrap(),
            ("Avery".into(), "Rowan Lee".into())
        );
        assert!(split_name("\nAvery").is_err());
        assert!(split_name("").is_err());
    }

    #[test]
    fn malformed_or_out_of_range_usage_does_not_create_unbounded_percent() {
        assert_eq!(
            parse_usage(&json!({"usagePercent":200})).percent_hundredths,
            Some(10000)
        );
        assert_eq!(
            parse_usage(&json!({"usagePercent":-3})).percent_hundredths,
            None
        );
        assert_eq!(parse_usage(&json!({})).percent_hundredths, None);
    }
}
