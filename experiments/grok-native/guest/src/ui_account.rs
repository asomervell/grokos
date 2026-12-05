//! Account-scoped native editor reset.

use super::Msg;
use crate::model::AppState;
use alloc::{collections::BTreeMap, string::String};
use vibe_ui::{Ui, WidgetId};

/// Never carry an editor or pending download into another authenticated account.
pub(super) fn reset_account_editor(
    ui: &mut Ui<Msg>,
    composer: WidgetId,
    drafts: &mut BTreeMap<String, String>,
    pending_download: &mut Option<String>,
    previous: &AppState,
    incoming: &AppState,
) -> bool {
    if incoming.authenticated && previous.account_generation == incoming.account_generation {
        return false;
    }
    drafts.clear();
    *pending_download = None;
    ui.wipe_text(composer);
    true
}
