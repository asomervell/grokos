//! Device-local saved identities backed only by the protected secret store.

use super::*;

impl Client {
    /// The selected workspace returned by the browser sign-in.
    pub(crate) fn current_team_id(&self) -> Option<u64> {
        self.session.lock().as_ref().and_then(|s| s.team_id)
    }

    /// Save this signed-in identity and an independent protected credential snapshot.
    pub(crate) fn remember_account(
        &self,
        identity: &crate::account::AccountIdentity,
    ) -> Result<()> {
        let entry = SavedAccount::from_identity(identity)?;
        let mut entries = read_accounts(self.keeper)?;
        if let Some(existing) = entries.iter_mut().find(|item| item.id == entry.id) {
            *existing = entry;
        } else {
            if entries.len() >= MAX_ACCOUNTS {
                return Err("Remove a saved account before adding another".into());
            }
            entries.push(entry);
        }
        let encoded = encode_accounts(&entries)?;
        let mut guard = self.session.lock();
        let session = guard.as_mut().ok_or("Sign in to continue")?;
        session.account_id = Some(identity.id.clone());
        persist(self.keeper, session)?;
        self.keeper.write_record(ACCOUNTS_RECORD, &encoded)
    }

    /// Return display metadata only; saved credentials never leave protected storage.
    pub(crate) fn saved_accounts(&self) -> Result<Vec<crate::account::LinkedAccount>> {
        let guard = self.session.lock();
        let current = guard.as_ref().and_then(|s| s.account_id.as_deref());
        list_saved_accounts_from(self.keeper, current)
    }

    /// Show other remembered identities after the current account has signed out.
    pub(crate) fn list_saved_accounts() -> Result<Vec<crate::account::LinkedAccount>> {
        let keeper = keeper()?;
        finish_pending_sign_out(keeper)?;
        list_saved_accounts_from(keeper, None)
    }

    /// Activate a remembered identity from the signed-out account picker.
    pub(crate) fn restore_account(id: &str) -> Result<Self> {
        let keeper = keeper()?;
        if load_session(keeper)?.is_some() {
            return Err("Switch accounts from the current signed-in window".into());
        }
        let session = Self::verified_saved_account(keeper, id)?;
        // A concurrent login must not be overwritten after the preflight request.
        if load_session(keeper)?.is_some() {
            return Err("Another account has signed in; try switching again".into());
        }
        persist(keeper, &session)?;
        Ok(Self {
            session: Mutex::new(Some(session)),
            keeper,
            persistence: Persistence::Active,
        })
    }

    /// Forget a remembered identity while showing the signed-out account picker.
    pub(crate) fn remove_saved_account(id: &str) -> Result<()> {
        let keeper = keeper()?;
        if load_session(keeper)?
            .as_ref()
            .and_then(|s| s.account_id.as_deref())
            == Some(id)
        {
            return Err("Sign out to remove the current account".into());
        }
        if !read_accounts(keeper)?.iter().any(|entry| entry.id == id) {
            return Err("Choose a saved account".into());
        }
        remove_saved_account(keeper, id)
    }

    fn verified_saved_account(keeper: &'static SecretKeeper, id: &str) -> Result<Session> {
        let session = saved_session(keeper, id)?;
        let candidate = Self {
            session: Mutex::new(Some(session)),
            keeper,
            persistence: Persistence::SavedOnly,
        };
        // Refreshing this candidate can update only its saved slot, never the active
        // session. An expired or revoked account leaves the working account in place.
        candidate.rpc_until(
            "DashboardService",
            "GetMe",
            json!({}),
            Instant::after(vibe_rt::time::Duration::from_secs(4)),
        )?;
        candidate
            .session
            .lock()
            .take()
            .ok_or_else(|| "Saved account is unavailable".into())
    }

    /// Authenticate a saved identity before replacing the current working account.
    pub(crate) fn switch_account(&self, id: &str) -> Result<Self> {
        {
            let guard = self.session.lock();
            let current = guard.as_ref().ok_or("Sign in to continue")?;
            if current.account_id.as_deref() == Some(id) {
                return Err("This account is already active".into());
            }
        }
        let session = Self::verified_saved_account(self.keeper, id)?;
        let mut guard = self.session.lock();
        guard.as_ref().ok_or("Sign in to continue")?;
        persist(self.keeper, &session)?;
        guard.take();
        Ok(Self {
            session: Mutex::new(Some(session)),
            keeper: self.keeper,
            persistence: Persistence::Active,
        })
    }

    /// Forget an inactive identity on this device. Does not change team membership.
    pub(crate) fn remove_account(&self, id: &str) -> Result<()> {
        let guard = self.session.lock();
        guard.as_ref().ok_or("Sign in to continue")?;
        if guard.as_ref().and_then(|s| s.account_id.as_deref()) == Some(id) {
            return Err("Sign out to remove the current account".into());
        }
        if !read_accounts(self.keeper)?
            .iter()
            .any(|entry| entry.id == id)
        {
            return Err("Choose a saved account".into());
        }
        remove_saved_account(self.keeper, id)
    }
}

#[derive(Deserialize, Serialize)]
struct SavedAccount {
    id: String,
    name: String,
    email: String,
    team: Option<String>,
}

impl SavedAccount {
    fn from_identity(identity: &crate::account::AccountIdentity) -> Result<Self> {
        account_record(&identity.id)?;
        if identity.name.len() > 256
            || identity.email.len() > 320
            || identity.team.as_ref().is_some_and(|s| s.len() > 256)
        {
            return Err("Account details are too long".into());
        }
        Ok(Self {
            id: identity.id.clone(),
            name: identity.name.clone(),
            email: identity.email.clone(),
            team: identity.team.clone(),
        })
    }
}

pub(super) fn account_record(id: &str) -> Result<String> {
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err("Account identifier is invalid".into());
    }
    let digest = Sha256::digest(id.as_bytes());
    // A 120-bit digest plus the two-byte namespace fits the kernel's 32-byte
    // record-name limit. IDs themselves never become protected record names.
    let hex: String = digest[..15]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(format!("ga{hex}"))
}

fn read_accounts(records: &impl CredentialRecords) -> Result<Vec<SavedAccount>> {
    let Some(bytes) = records.read_record(ACCOUNTS_RECORD)? else {
        return Ok(Vec::new());
    };
    let entries: Vec<SavedAccount> =
        serde_json::from_slice(bytes.as_slice()).map_err(|_| "Saved accounts are invalid")?;
    if entries.len() > MAX_ACCOUNTS {
        return Err("Saved accounts are invalid".into());
    }
    for entry in &entries {
        account_record(&entry.id)?;
    }
    Ok(entries)
}

fn list_saved_accounts_from(
    records: &impl CredentialRecords,
    current: Option<&str>,
) -> Result<Vec<crate::account::LinkedAccount>> {
    let mut result = Vec::new();
    for item in read_accounts(records)? {
        let record = account_record(&item.id)?;
        let Some(bytes) = records.read_record(&record)? else {
            continue;
        };
        let metadata: Value =
            serde_json::from_slice(bytes.as_slice()).map_err(|_| "Saved account is invalid")?;
        if metadata.get("version").and_then(Value::as_u64) != Some(2) {
            continue;
        }
        result.push(crate::account::LinkedAccount {
            current: current == Some(item.id.as_str()),
            id: item.id,
            name: item.name,
            email: item.email,
            team: item.team,
        });
    }
    Ok(result)
}

fn encode_accounts(entries: &[SavedAccount]) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(entries).map_err(|_| "Cannot encode saved accounts")?;
    if bytes.len() > vibe_rt::abi::limits::SECRET_MAX {
        return Err("Saved account list is full".into());
    }
    Ok(bytes)
}

fn saved_session(records: &impl CredentialRecords, id: &str) -> Result<Session> {
    if !read_accounts(records)?.iter().any(|entry| entry.id == id) {
        return Err("Choose a saved account".into());
    }
    let session =
        load_session_at(records, &account_record(id)?)?.ok_or("Saved account has signed out")?;
    if session.account_id.as_deref() != Some(id) {
        return Err("Saved account does not match its credentials".into());
    }
    Ok(session)
}

pub(super) fn remove_saved_account(records: &impl CredentialRecords, id: &str) -> Result<()> {
    let record = account_record(id)?;
    let generation = mark_signed_out_at(records, &record)?;
    remove_signed_out_at(records, &record, generation.as_deref())?;
    let entries: Vec<_> = read_accounts(records)?
        .into_iter()
        .filter(|entry| entry.id != id)
        .collect();
    records.write_record(ACCOUNTS_RECORD, &encode_accounts(&entries)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::tests::{MemoryRecords, fixture_session};

    fn account_fixture(records: &MemoryRecords, id: &str, generation: &str) -> Session {
        let mut session = fixture_session(id);
        session.account_id = Some(id.into());
        persist_generation_at(records, &session, generation, &account_record(id).unwrap()).unwrap();
        session
    }

    fn set_account_fixtures(records: &MemoryRecords) {
        let entries = ["account-a", "account-b"].map(|id| SavedAccount {
            id: id.into(),
            name: "Fixture User".into(),
            email: "fixture@example.invalid".into(),
            team: None,
        });
        records
            .write_record(ACCOUNTS_RECORD, &encode_accounts(&entries).unwrap())
            .unwrap();
    }

    #[test]
    fn generated_account_records_fit_the_kernel_secret_store_contract() {
        for id in ["account-a", "provider|subject:with-symbols", "δοκιμή"] {
            let name = account_record(id).unwrap();
            assert!(
                vibe_rt::abi::fs::valid_secret_name(name.as_bytes()),
                "generated account name must pass the real ABI validator"
            );
            assert!(name.len() <= vibe_rt::abi::limits::SECRET_NAME_MAX);
        }
        assert_ne!(account_record("a").unwrap(), account_record("b").unwrap());
        assert_eq!(account_record("a").unwrap(), account_record("a").unwrap());
    }

    #[test]
    fn saved_accounts_switch_and_remove_without_touching_other_credentials() {
        let records = MemoryRecords::default();
        let a = account_fixture(&records, "account-a", "000000000000000000000001");
        account_fixture(&records, "account-b", "000000000000000000000002");
        set_account_fixtures(&records);
        records.write_record("unrelated-secret", b"keep").unwrap();
        persist_generation(&records, &a, "000000000000000000000003").unwrap();
        let b = saved_session(&records, "account-b").unwrap();
        persist_account_generation(
            &records,
            &b,
            "000000000000000000000004",
            Some("000000000000000000000005"),
        )
        .unwrap();
        assert_eq!(
            load_session(&records)
                .unwrap()
                .unwrap()
                .account_id
                .as_deref(),
            Some("account-b")
        );
        assert_eq!(
            saved_session(&records, "account-a").unwrap().access_token,
            "access-account-a"
        );
        remove_saved_account(&records, "account-a").unwrap();
        assert!(saved_session(&records, "account-a").is_err());
        assert_eq!(
            load_session(&records).unwrap().unwrap().access_token,
            "access-account-b"
        );
        let generation = mark_signed_out(&records).unwrap();
        remove_signed_out(&records, generation.as_deref()).unwrap();
        assert!(load_session(&records).unwrap().is_none());
        assert!(saved_session(&records, "account-b").is_err());
        assert_eq!(
            records.records.borrow().get("unrelated-secret").unwrap(),
            b"keep"
        );
    }

    #[test]
    fn failed_account_activation_keeps_previous_active_record() {
        for failure in 1..=8 {
            let records = MemoryRecords::default();
            let a = account_fixture(&records, "account-a", "000000000000000000000001");
            let b = account_fixture(&records, "account-b", "000000000000000000000002");
            set_account_fixtures(&records);
            persist_generation(&records, &a, "000000000000000000000003").unwrap();
            records.writes.set(0);
            records.fail_on.set(Some(failure));
            assert!(
                persist_account_generation(
                    &records,
                    &b,
                    "000000000000000000000004",
                    Some("000000000000000000000005")
                )
                .is_err()
            );
            assert_eq!(
                load_session(&records)
                    .unwrap()
                    .unwrap()
                    .account_id
                    .as_deref(),
                Some("account-a"),
                "write {failure}"
            );
        }
    }

    #[test]
    fn refreshed_tokens_update_only_the_named_saved_account() {
        let records = MemoryRecords::default();
        let mut a = account_fixture(&records, "account-a", "000000000000000000000001");
        account_fixture(&records, "account-b", "000000000000000000000002");
        set_account_fixtures(&records);
        a.access_token = "access-refreshed".into();
        a.refresh_token = "refresh-refreshed".into();
        persist_account_generation(
            &records,
            &a,
            "000000000000000000000003",
            Some("000000000000000000000004"),
        )
        .unwrap();
        assert_eq!(
            load_session(&records).unwrap().unwrap().refresh_token,
            "refresh-refreshed"
        );
        assert_eq!(
            saved_session(&records, "account-a").unwrap().refresh_token,
            "refresh-refreshed"
        );
        assert_eq!(
            saved_session(&records, "account-b").unwrap().refresh_token,
            "refresh-account-b"
        );
    }

    #[test]
    fn interrupted_saved_account_removal_is_fail_closed() {
        let records = MemoryRecords::default();
        account_fixture(&records, "account-a", "000000000000000000000001");
        set_account_fixtures(&records);
        records.fail_remove.set(true);
        assert!(remove_saved_account(&records, "account-a").is_err());
        assert!(saved_session(&records, "account-a").is_err());
        records.fail_remove.set(false);
        remove_saved_account(&records, "account-a").unwrap();
        assert!(saved_session(&records, "account-a").is_err());
        assert!(account_record("\ninvalid").is_err());
        assert!(account_record("").is_err());
    }
    #[test]
    fn signing_out_current_account_keeps_other_saved_accounts() {
        let records = MemoryRecords::default();
        let a = account_fixture(&records, "account-a", "000000000000000000000001");
        account_fixture(&records, "account-b", "000000000000000000000002");
        set_account_fixtures(&records);
        persist_generation(&records, &a, "000000000000000000000003").unwrap();
        let generation = mark_signed_out(&records).unwrap();
        remove_signed_out(&records, generation.as_deref()).unwrap();
        assert!(load_session(&records).unwrap().is_none());
        assert!(saved_session(&records, "account-a").is_err());
        assert_eq!(
            saved_session(&records, "account-b").unwrap().access_token,
            "access-account-b"
        );
        assert_eq!(read_accounts(&records).unwrap().len(), 1);
    }
    #[test]
    fn browser_login_commit_retires_old_client_only_after_durable_success() {
        let records = MemoryRecords::default();
        let mut previous = Some(fixture_session("old"));
        persist_generation(
            &records,
            previous.as_ref().unwrap(),
            "000000000000000000000001",
        )
        .unwrap();
        records.fail_on.set(Some(records.writes.get() + 4));
        assert!(
            commit_replacement(Some(&mut previous), || {
                persist_generation(
                    &records,
                    &fixture_session("new"),
                    "000000000000000000000002",
                )
            })
            .is_err()
        );
        assert_eq!(previous.as_ref().unwrap().access_token, "access-old");
        assert_eq!(
            load_session(&records).unwrap().unwrap().access_token,
            "access-old"
        );
        records.fail_on.set(None);
        commit_replacement(Some(&mut previous), || {
            persist_generation(
                &records,
                &fixture_session("new"),
                "000000000000000000000003",
            )
        })
        .unwrap();
        assert!(
            previous.is_none(),
            "the old refresh client must be retired before unlocking"
        );
        assert_eq!(
            load_session(&records).unwrap().unwrap().access_token,
            "access-new"
        );
    }
    #[test]
    fn candidate_refresh_cannot_replace_the_current_account_before_preflight() {
        let records = MemoryRecords::default();
        let a = account_fixture(&records, "account-a", "000000000000000000000001");
        let mut b = account_fixture(&records, "account-b", "000000000000000000000002");
        set_account_fixtures(&records);
        persist_generation(&records, &a, "000000000000000000000003").unwrap();
        b.access_token = "access-renewed-candidate".into();
        persist_target_generation(
            &records,
            &b,
            Persistence::SavedOnly,
            "000000000000000000000004",
            Some("000000000000000000000005"),
        )
        .unwrap();
        assert_eq!(
            load_session(&records).unwrap().unwrap().access_token,
            "access-account-a"
        );
        assert_eq!(
            saved_session(&records, "account-b").unwrap().access_token,
            "access-renewed-candidate"
        );
    }
}
