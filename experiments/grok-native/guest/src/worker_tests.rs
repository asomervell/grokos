use super::*;

#[test]
fn newly_selected_transcript_takes_priority_over_other_due_reads() {
    let mut schedule = SyncSchedule::default();
    let now = Instant::from_nanos(1_000_000);
    schedule.transcript.success(now, TRANSCRIPT_INTERVAL);
    assert!(matches!(schedule.next(true).1, Poll::Roster));
    schedule.transcript = PollSlot::default();
    assert!(matches!(schedule.next(true).1, Poll::Transcript));
    assert!(matches!(schedule.next(false).1, Poll::Roster));
}

#[test]
fn background_snapshot_waits_behind_queued_send_and_selection() {
    let shared = Shared {
        commands: Mutex::new(VecDeque::from([
            Command::Send {
                text: "Synthetic pending send".into(),
            },
            Command::SelectConversation {
                id: "synthetic next conversation".into(),
                request_id: 1,
            },
        ])),
        events: Mutex::new(VecDeque::new()),
    };
    let mut snapshots = 0;
    shared.when_idle(|| snapshots += 1);
    assert_eq!(snapshots, 0);
    shared.commands.lock().pop_front();
    shared.when_idle(|| snapshots += 1);
    assert_eq!(snapshots, 0);
    shared.commands.lock().pop_front();
    shared.when_idle(|| snapshots += 1);
    assert_eq!(snapshots, 1);
}

#[test]
fn removed_selection_clears_and_never_opens_another_automatically() {
    let roster = [crate::Conversation {
        id: "other".into(),
        title: "Other".into(),
        ..Default::default()
    }];
    assert_eq!(
        roster_selection(&roster, None, false),
        RosterSelection::Open("other")
    );
    assert_eq!(
        roster_selection(&roster, Some("other"), true),
        RosterSelection::Keep
    );
    assert_eq!(
        roster_selection(&roster, Some("removed"), true),
        RosterSelection::Clear
    );
    assert_eq!(roster_selection(&roster, None, true), RosterSelection::Keep);
}

#[test]
fn schedule_polls_active_transcript_and_keeps_roster_independent() {
    let now = Instant::from_nanos(1);
    let mut schedule = SyncSchedule::default();
    assert!(matches!(schedule.next(false).1, Poll::Roster));
    schedule.roster.success(now, Duration::from_secs(45));
    schedule.sidebar.success(now, SIDEBAR_INTERVAL);
    assert!(matches!(schedule.next(true).1, Poll::Transcript));
    schedule.reply_until = now + Duration::from_secs(45);
    assert_eq!(
        schedule.interval(Poll::Transcript, now),
        Duration::from_secs(2)
    );
    assert_eq!(
        schedule.interval(Poll::Transcript, schedule.reply_until),
        TRANSCRIPT_INTERVAL
    );
    assert_eq!(
        schedule.interval(Poll::Roster, now),
        Duration::from_secs(45)
    );
}

#[test]
fn polling_failures_back_off_and_recovery_resets_only_its_own_error() {
    let now = Instant::from_nanos(1);
    let mut schedule = SyncSchedule::default();
    schedule.roster.failure(now, "roster offline".into());
    for seconds in [4, 8, 16, 32, 60, 60] {
        schedule
            .transcript
            .failure(now, "transcript offline".into());
        assert_eq!(schedule.transcript.next - now, Duration::from_secs(seconds));
    }
    assert_eq!(schedule.error(), "transcript offline");
    schedule.transcript.success(now, TRANSCRIPT_INTERVAL);
    assert_eq!(schedule.error(), "roster offline");
    schedule
        .transcript
        .failure(now, "transcript offline".into());
    assert_eq!(schedule.transcript.next - now, Duration::from_secs(4));
}
