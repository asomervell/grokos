use super::*;
use alloc::vec;
use base64::{Engine, engine::general_purpose::STANDARD};

fn selected() -> Mailbox {
    Mailbox {
        selected: Some(("test-agent".into(), "test-session".into())),
        ..Mailbox::default()
    }
}

#[test]
fn selected_cursor_readiness_changes_scope_and_later_checkpoints_only_advance_resume() {
    let mut mailbox = selected();
    let (initial_epoch, initial, scoped) = mailbox.subscription();
    assert!(!scoped);
    assert_eq!(initial["includeUnlistedAgents"], true);
    assert_eq!(initial["cursors"], json!([]));

    mailbox.checkpoint(3, 42);
    let (epoch, first, scoped) = mailbox.subscription();
    assert_ne!(initial_epoch, epoch);
    assert!(scoped);
    assert_eq!(
        first["cursors"],
        json!([{"agentId":"test-agent","sessionId":"test-session","generation":3,"afterUpdatedSeq":"42"}])
    );
    mailbox.checkpoint(3, 50);
    mailbox.checkpoint(3, 45);
    let (same_epoch, resumed, _) = mailbox.subscription();
    assert_eq!(epoch, same_epoch);
    assert_eq!(resumed["cursors"][0]["afterUpdatedSeq"], "50");

    mailbox.select(Some(("another-agent".into(), String::new())));
    assert!(!mailbox.has_scope(epoch));
    mailbox.checkpoint(0, 0);
    assert!(!mailbox.subscription().2);
    mailbox.checkpoint(1, 5);
    let (_, default_session, scoped) = mailbox.subscription();
    assert!(scoped);
    assert_eq!(
        default_session["cursors"],
        json!([{"agentId":"another-agent","generation":1,"afterUpdatedSeq":"5"}])
    );
}

#[test]
fn temporal_default_cursor_trial_uses_real_watermark_and_falls_back_once() {
    let mut mailbox = selected();
    mailbox.select(Some(("test-agent".into(), String::new())));
    mailbox.allow_default_cursor(true);
    mailbox.checkpoint(0, 0);
    assert!(!mailbox.subscription().2);

    mailbox.checkpoint(0, 27);
    let (epoch, request, scoped) = mailbox.subscription();
    assert!(scoped);
    assert_eq!(
        request["cursors"],
        json!([{"agentId":"test-agent","generation":0,"afterUpdatedSeq":"27"}])
    );
    assert_eq!(mailbox.updates.default_cursor_trials, 1);
    mailbox.checkpoint(0, 28);
    assert_eq!(mailbox.subscription().0, epoch);

    mailbox.apply(
        &json!({"cursorTooOld":{"agentId":"test-agent","generation":0}}),
        true,
    );
    assert!(mailbox.updates.reset_transcript);
    assert_eq!(mailbox.updates.default_cursor_rejections, 1);
    assert!(!mailbox.has_scope(epoch));
    mailbox.checkpoint(0, 29);
    assert!(!mailbox.subscription().2);
    assert_eq!(mailbox.updates.default_cursor_trials, 1);

    mailbox.checkpoint(4, 30);
    assert!(mailbox.subscription().2);
    mailbox.checkpoint(0, 31);
    assert_eq!(mailbox.subscription().1["cursors"][0]["generation"], 4);
}

fn reply(generation: u64, sequence: u64, stamp: u64, text: &str) -> InlineReply {
    InlineReply {
        generation,
        sequence,
        stamp,
        message: Message {
            role: "assistant".into(),
            sequence: Some(sequence),
            text: text.into(),
            ..Message::default()
        },
    }
}

#[test]
fn gateway_partial_survives_connect_resynchronization_until_authoritative_completion() {
    let mut live = LiveReplies::default();
    let mut visible = Vec::new();
    let mut draft = reply(0, 9, 0, "Gateway draft").message;
    draft.streaming = true;
    assert_eq!(
        live.apply_gateway(draft.clone(), &mut visible),
        InlineResult::Applied {
            interim: true,
            revised: false
        }
    );
    live.reconnect();
    let mut stale = Vec::new();
    live.reconcile(0, 10, &mut stale);
    assert_eq!(stale, vec![draft.clone()]);
    let mut older = reply(0, 9, 12, "Older snapshot draft");
    older.message.streaming = true;
    assert_eq!(live.apply(older, &mut stale), InlineResult::Superseded);

    let mut complete = vec![reply(0, 9, 13, "Authoritative completion").message];
    live.reconcile(0, 13, &mut complete);
    assert_eq!(complete[0].text, "Authoritative completion");
    assert_eq!(
        live.apply_gateway(draft, &mut complete),
        InlineResult::Superseded
    );
}

#[test]
fn mutation_order_keeps_inline_text_until_the_snapshot_catches_up() {
    let mut live = LiveReplies::default();
    let initial = reply(1, 5, 12, "Initial").message;
    let mut visible = vec![initial.clone()];
    live.reconcile(1, 12, &mut visible);
    assert_eq!(
        live.apply(reply(1, 5, 15, "Updated"), &mut visible),
        InlineResult::Applied {
            interim: false,
            revised: true
        }
    );
    assert_eq!(
        live.apply(reply(1, 5, 14, "Late stale revision"), &mut visible),
        InlineResult::Superseded
    );
    assert_eq!(
        live.apply(reply(2, 5, 99, "Different generation"), &mut visible),
        InlineResult::Deferred
    );
    assert_eq!(visible[0].text, "Updated");

    let mut stale_snapshot = vec![initial];
    live.reconcile(1, 13, &mut stale_snapshot);
    assert_eq!(stale_snapshot[0].text, "Updated");

    let mut current_snapshot = vec![reply(1, 5, 16, "Final").message];
    live.reconcile(1, 16, &mut current_snapshot);
    assert_eq!(current_snapshot[0].text, "Final");
    assert_eq!(
        live.apply(reply(1, 5, 15, "Duplicate"), &mut current_snapshot),
        InlineResult::Superseded
    );
    assert!(live.pending.iter().all(|row| row.generation == 2));
}

#[test]
fn default_session_applies_actual_partial_text_revisions_and_final_state_in_order() {
    let mut mailbox = selected();
    mailbox.select(Some(("test-agent".into(), String::new())));
    let frame = |stamp, text, streaming| {
        let body = STANDARD.encode(
            json!({"kind":"send-message","streaming":streaming,
            "message":{"type":"text","content":text}})
            .to_string(),
        );
        json!({"rows":{"agentId":"test-agent","entries":[
            {"seq":"9","updatedSeq":stamp,"entryKind":"send-message","body":body}
        ]}})
    };
    mailbox.apply(&frame("11", "A real", true), false);
    mailbox.apply(&frame("12", "A real partial", true), false);
    assert!(!mailbox.updates.transcript);
    mailbox.apply(&frame("13", "A real partial reply", false), false);
    assert!(mailbox.updates.transcript);
    assert_eq!(mailbox.updates.reply_inline_decoded, 3);
    assert_eq!(mailbox.updates.reply_interim_rows, 2);
    assert_eq!(mailbox.updates.reply_bodies, 3);

    let mut live = LiveReplies::default();
    let mut visible = Vec::new();
    live.reconcile(0, 10, &mut visible);
    let mut rows = mailbox.updates.inline_replies.into_iter();
    assert_eq!(
        live.apply(rows.next().unwrap(), &mut visible),
        InlineResult::Applied {
            interim: true,
            revised: false
        }
    );
    assert_eq!(visible[0].text, "A real");
    assert_eq!(
        live.apply(rows.next().unwrap(), &mut visible),
        InlineResult::Applied {
            interim: true,
            revised: true
        }
    );
    assert_eq!(visible[0].text, "A real partial");
    assert_eq!(
        live.apply(rows.next().unwrap(), &mut visible),
        InlineResult::Applied {
            interim: false,
            revised: true
        }
    );
    assert_eq!(visible[0].text, "A real partial reply");
    assert!(!visible[0].streaming);
    assert_eq!(visible.len(), 1);
}

#[test]
fn zero_generation_wire_rows_can_extend_a_known_generation() {
    let mut live = LiveReplies::default();
    let mut messages = Vec::new();
    live.reconcile(7, 19, &mut messages);
    assert_eq!(
        live.apply(reply(0, 5, 20, "Late connection delta"), &mut messages),
        InlineResult::Applied {
            interim: false,
            revised: false
        }
    );
    let mut older_snapshot = Vec::new();
    live.reconcile(0, 19, &mut older_snapshot);
    assert_eq!(older_snapshot[0].text, "Late connection delta");
}

#[test]
fn selecting_another_session_discards_buffered_inline_replies() {
    let mut mailbox = selected();
    let body = STANDARD.encode(
        br#"{"kind":"send-message","message":{"type":"text","content":"Synthetic inline reply"}}"#,
    );
    let frame = |session| {
        json!({"rows":{
            "agentId":"test-agent","sessionId":session,"generation":1,
            "entries":[{"seq":"9","updatedSeq":"10","body":body}]
        }})
    };
    mailbox.apply(&frame("test-session"), true);
    assert_eq!(
        mailbox.updates.inline_replies[0].message.text,
        "Synthetic inline reply"
    );
    mailbox.select(Some(("test-agent".into(), "second-session".into())));
    mailbox.apply(&frame("test-session"), true);
    assert!(mailbox.updates.inline_replies.is_empty());
    mailbox.apply(&frame("second-session"), true);
    assert_eq!(mailbox.updates.inline_replies.len(), 1);
    mailbox.apply(
        &json!({"cleared":{"agentId":"test-agent","sessionId":"second-session"}}),
        true,
    );
    assert!(mailbox.updates.reset_transcript);
    assert!(mailbox.updates.inline_replies.is_empty());
}

#[test]
fn selected_rows_reconcile_once_per_generation_and_updated_sequence() {
    let mut mailbox = selected();
    let rows = |session, generation, updated| {
        json!({"rows":{
            "agentId":"test-agent","sessionId":session,"generation":generation,
            "entries":[{"seq":"10","updatedSeq":updated,"entryKind":"send-message"}]
        }})
    };
    mailbox.apply(&rows("other-session", 1, "10"), true);
    assert!(!mailbox.updates.transcript);
    assert_eq!(mailbox.updates.data_frames, 1);
    assert_eq!(mailbox.updates.selected_frames, 0);
    mailbox.apply(&rows("test-session", 2, "12"), true);
    assert!(mailbox.updates.transcript);
    assert_eq!(mailbox.updates.selected_frames, 1);
    assert_eq!(mailbox.updates.reply_updates, 1);
    mailbox.updates = Updates::default();
    mailbox.apply(&rows("test-session", 2, "12"), true);
    mailbox.apply(&rows("test-session", 1, "20"), true);
    assert!(!mailbox.updates.transcript);
    mailbox.apply(&rows("test-session", 2, "13"), true);
    assert!(mailbox.updates.transcript);
    assert_eq!(mailbox.updates.reply_updates, 1);
}

#[test]
fn turn_activity_is_selected_timestamped_and_failure_survives_idle() {
    let mut mailbox = selected();
    let activity = |session, at, working| {
        json!({"agentState":{"live":[{
            "agentId":"test-agent","sessionId":session,
            "updatedAtMs":at,"isComposingMessage":working
        }]}})
    };
    mailbox.apply(&activity("test-session", "11", true), true);
    assert_eq!(mailbox.updates.turn, Some(Some(TurnState::Composing)));
    mailbox.apply(&activity("test-session", "10", false), true);
    mailbox.apply(&activity("other-session", "12", false), true);
    assert_eq!(mailbox.updates.turn, Some(Some(TurnState::Composing)));

    let failure = json!({"turnFailed":{
        "agentId":"test-agent","sessionId":"test-session",
        "turnId":"test-turn","failedAtMs":"12","summary":"Synthetic failure"
    }});
    mailbox.apply(&failure, true);
    mailbox.apply(&failure, true);
    mailbox.apply(&json!({"agentState":{"snapshot":true}}), true);
    assert!(matches!(
        mailbox.updates.turn,
        Some(Some(TurnState::Failed { .. }))
    ));
    assert_eq!(mailbox.updates.turn_failures, 1);
}

#[test]
fn reconnect_and_cursor_reset_reconcile_without_the_old_stream() {
    let mut mailbox = selected();
    mailbox.watermark = Some((1, 42));
    mailbox.apply(
        &json!({"cursorTooOld":{"agentId":"test-agent","sessionId":"test-session"}}),
        true,
    );
    assert!(mailbox.updates.transcript);
    assert!(mailbox.watermark.is_none());
    mailbox.updates = Updates::default();
    mailbox.apply(&json!({"connected":{"streamId":"test-stream"}}), true);
    mailbox.apply(&json!({"heartbeat":{"serverTimeMs":"42"}}), true);
    assert_eq!(mailbox.updates.connected, Some(true));
    assert_eq!(mailbox.updates.connections, 1);
    assert_eq!(mailbox.updates.scoped_connections, 1);
    assert_eq!(mailbox.updates.frames, 2);
    assert_eq!(mailbox.updates.data_frames, 0);
    assert!(mailbox.updates.roster && mailbox.updates.transcript);
}

#[test]
fn inline_reply_survives_reconnect_until_snapshot_contains_its_row() {
    let mut live = LiveReplies::default();
    let mut visible = Vec::new();
    live.reconcile(4, 10, &mut visible);
    live.apply(reply(4, 8, 11, "Fresh reply"), &mut visible);
    live.reconnect();
    let mut stale = Vec::new();
    live.reconcile(0, 12, &mut stale);
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].text, "Fresh reply");
    let mut persisted = vec![reply(4, 8, 12, "Fresh reply").message];
    live.reconcile(4, 12, &mut persisted);
    assert_eq!(persisted.len(), 1);
    assert!(live.pending.is_empty());
}

#[test]
fn advanced_watermark_without_reply_body_cannot_remove_visible_reply() {
    let mut live = LiveReplies::default();
    let mut visible = Vec::new();
    live.reconcile(2, 10, &mut visible);
    live.apply(reply(2, 8, 11, "Fresh reply"), &mut visible);
    let mut missing = Vec::new();
    live.reconcile(2, 20, &mut missing);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].text, "Fresh reply");
    let mut new_generation = Vec::new();
    live.reconcile(3, 1, &mut new_generation);
    assert!(new_generation.is_empty());
    assert!(live.pending.is_empty());
}

#[test]
fn per_row_revision_prevents_unrelated_watermark_from_acknowledging_old_body() {
    let mut live = LiveReplies::default();
    let mut visible = vec![reply(2, 9, 10, "Old body").message];
    live.reconcile_snapshot(2, 10, &[(9, 10)], &mut visible);
    live.apply(reply(2, 9, 20, "New body"), &mut visible);
    let mut stale = vec![
        reply(2, 9, 10, "Old body").message,
        reply(2, 10, 21, "Other row").message,
    ];
    live.reconcile_snapshot(2, 21, &[(9, 10), (10, 21)], &mut stale);
    assert_eq!(stale[0].text, "New body");
    assert_eq!(live.pending.len(), 1);
    let mut authoritative = vec![reply(2, 9, 22, "Later server edit").message];
    live.reconcile_snapshot(2, 22, &[(9, 22)], &mut authoritative);
    assert_eq!(authoritative[0].text, "Later server edit");
    assert!(live.pending.is_empty());
}
