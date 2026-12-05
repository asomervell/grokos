//! Native message rows and transcript scroll anchoring.

use alloc::{format, string::String, vec::Vec};
use vibe_app::format::Clock;
use vibe_rt::time::DateTime;
use vibe_ui::{Align, Builder, Icon, Insets, PanelStyle, TextAlign, TextRole, Tone, Ui, WidgetId};

use crate::{Message, ui::Msg};

const MESSAGE_WIDTH: i32 = 660;
const TAIL_DISTANCE: i32 = 24;
const TIME_GROUP_GAP_MS: u64 = 5 * 60 * 1_000;

#[derive(Default)]
pub(super) struct Feed {
    rows: Vec<WidgetId>,
    clock: Clock,
    last_stamp: Option<StampBoundary>,
}

pub(super) struct Viewport {
    offset: i32,
    anchor: Option<(usize, i32)>,
    following: bool,
}

impl Feed {
    pub(super) fn capture(&self, ui: &mut Ui<Msg>, history: WidgetId) -> Viewport {
        let (offset, max) = ui.scroll_position(history).unwrap_or_default();
        let top = ui.rect(history).y;
        let anchor = self.rows.iter().enumerate().find_map(|(index, &row)| {
            let rect = ui.rect(row);
            (rect.bottom() > top).then_some((index, top - rect.y))
        });
        Viewport {
            offset,
            anchor,
            following: max - offset <= ui.px(TAIL_DISTANCE),
        }
    }

    pub(super) fn update(
        &mut self,
        ui: &mut Ui<Msg>,
        history: WidgetId,
        old: &[Message],
        new: &[Message],
        switched: bool,
        viewport: Viewport,
    ) {
        if switched || old != new {
            if !switched && new.starts_with(old) {
                ui.append(history, |b| self.add_rows(b, &new[old.len()..]));
            } else if !switched && can_patch_reply(old, new) {
                let last = new.last().expect("a revised reply exists");
                let stamp = last
                    .timestamp_ms
                    .and_then(|ms| LocalStamp::new(self.clock, ms));
                if let Some(&row) = self.rows.last() {
                    ui.rebuild(row, |b| message_contents(b, last, stamp.as_ref()));
                }
            } else {
                self.rebuild_rows(ui, history, new);
            }
        }
        self.restore_viewport(ui, history, viewport, switched, |index| {
            if new.starts_with(old) {
                Some(index)
            } else {
                matching_row(old, new, index)
            }
        });
    }

    pub(super) fn set_clock(
        &mut self,
        ui: &mut Ui<Msg>,
        history: WidgetId,
        messages: &[Message],
        clock: Clock,
    ) {
        if (self.clock.tz_s, self.clock.h24) == (clock.tz_s, clock.h24) {
            return;
        }
        let viewport = self.capture(ui, history);
        self.clock = clock;
        self.rebuild_rows(ui, history, messages);
        self.restore_viewport(ui, history, viewport, false, Some);
    }

    fn restore_viewport(
        &self,
        ui: &mut Ui<Msg>,
        history: WidgetId,
        viewport: Viewport,
        switched: bool,
        row_index: impl FnOnce(usize) -> Option<usize>,
    ) {
        if switched || viewport.following {
            jump(ui, history);
            return;
        }
        let anchor = viewport.anchor.and_then(|(index, inset)| {
            let row = self.rows.get(row_index(index)?)?;
            let (offset, _) = ui.scroll_position(history)?;
            Some(offset + ui.rect(*row).y - ui.rect(history).y + inset)
        });
        ui.scroll_to(history, anchor.unwrap_or(viewport.offset));
    }

    fn rebuild_rows(&mut self, ui: &mut Ui<Msg>, history: WidgetId, messages: &[Message]) {
        self.rows.clear();
        self.last_stamp = None;
        ui.rebuild(history, |b| self.add_rows(b, messages));
    }

    fn add_rows(&mut self, b: &mut Builder<'_, Msg>, messages: &[Message]) {
        for message in messages {
            let stamp = message
                .timestamp_ms
                .and_then(|milliseconds| LocalStamp::new(self.clock, milliseconds));
            if let Some(stamp) = &stamp {
                if let Some(separator) = stamp.boundary.separator_after(self.last_stamp) {
                    let label = match separator {
                        Separator::Day => format!("{} · {}", stamp.date_label(), stamp.time_label),
                        Separator::Time => stamp.time_label.clone(),
                    };
                    b.caption(&label).text_align(TextAlign::Center);
                }
                self.last_stamp = Some(stamp.boundary);
            }
            self.rows
                .push(render_message_row(b, message, stamp.as_ref()));
        }
    }
}

fn can_patch_reply(old: &[Message], new: &[Message]) -> bool {
    let (Some(before), Some(after)) = (old.last(), new.last()) else {
        return false;
    };
    old.len() == new.len()
        && old[..old.len() - 1] == new[..new.len() - 1]
        && before.role == "assistant"
        && after.role == "assistant"
        && before.sequence.is_some()
        && before.sequence == after.sequence
        && before.timestamp_ms == after.timestamp_ms
}

#[derive(Clone, Copy, Debug)]
struct StampBoundary {
    day: u64,
    milliseconds: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Separator {
    Day,
    Time,
}

impl StampBoundary {
    fn separator_after(self, previous: Option<Self>) -> Option<Separator> {
        let Some(previous) = previous.filter(|stamp| stamp.day == self.day) else {
            return Some(Separator::Day);
        };
        (self.milliseconds.abs_diff(previous.milliseconds) >= TIME_GROUP_GAP_MS)
            .then_some(Separator::Time)
    }
}

#[derive(Debug)]
struct LocalStamp {
    boundary: StampBoundary,
    local: DateTime,
    time_label: String,
    full_label: String,
}

impl LocalStamp {
    fn new(clock: Clock, milliseconds: u64) -> Option<Self> {
        const NS_PER_SECOND: u64 = 1_000_000_000;
        let utc_ns = milliseconds.checked_mul(1_000_000)?;
        let offset_ns = clock.tz_s.checked_mul(NS_PER_SECOND as i64)?;
        let local_ns = utc_ns.checked_add_signed(offset_ns)?;
        let local = DateTime::from_unix_ns(local_ns);
        let time_label = if clock.h24 {
            format!("{:02}:{:02}", local.hour, local.minute)
        } else {
            let hour = (local.hour + 11) % 12 + 1;
            let period = if local.hour < 12 { "AM" } else { "PM" };
            format!("{hour}:{:02} {period}", local.minute)
        };
        Some(Self {
            boundary: StampBoundary {
                day: local_ns / NS_PER_SECOND / 86_400,
                milliseconds,
            },
            local,
            time_label,
            full_label: clock.long(utc_ns),
        })
    }

    fn date_label(&self) -> String {
        format!(
            "{} {} {}, {}",
            self.local.weekday_name(),
            self.local.day,
            self.local.month_name(),
            self.local.year
        )
    }
}

/// Servers retain a fixed-sized latest page. Match the surviving run when the start
/// advances, preferring its position to text matching alone (messages can repeat).
fn matching_row(old: &[Message], new: &[Message], index: usize) -> Option<usize> {
    if let Some(sequence) = old.get(index)?.sequence {
        return new
            .iter()
            .position(|item| item.sequence.is_some_and(|id| id >= sequence));
    }
    let overlap = (1..=old.len().min(new.len()))
        .rev()
        .find(|&count| old[old.len() - count..] == new[..count]);
    if let Some(count) = overlap {
        return index.checked_sub(old.len() - count);
    }
    let message = old.get(index)?;
    new.get(index)
        .filter(|candidate| *candidate == message)
        .map(|_| index)
        .or_else(|| new.iter().position(|candidate| candidate == message))
}

pub(super) fn at_tail(ui: &mut Ui<Msg>, history: WidgetId) -> bool {
    let (offset, max) = ui.scroll_position(history).unwrap_or_default();
    max - offset <= ui.px(TAIL_DISTANCE)
}

pub(super) fn jump(ui: &mut Ui<Msg>, history: WidgetId) {
    ui.scroll_to(history, i32::MAX);
}

#[cfg(test)]
pub(super) fn message_row(b: &mut Builder<'_, Msg>, message: &Message) -> WidgetId {
    render_message_row(b, message, None)
}

fn render_message_row(
    b: &mut Builder<'_, Msg>,
    message: &Message,
    timestamp: Option<&LocalStamp>,
) -> WidgetId {
    if matches!(message.role.as_str(), "notice" | "system") {
        return b
            .column()
            .max_width(MESSAGE_WIDTH)
            .spacing(3)
            .children(|b| {
                b.caption(&message.text).wrap();
                files(b, message);
            });
    }

    let outgoing = message.role == "user";
    let side = if outgoing { Align::End } else { Align::Start };
    let width = if outgoing { 460 } else { MESSAGE_WIDTH };
    b.row()
        .max_width(width)
        .align(side)
        .align_items(Align::End)
        .spacing(6)
        .children(|b| message_contents(b, message, timestamp))
}

fn message_contents(b: &mut Builder<'_, Msg>, message: &Message, timestamp: Option<&LocalStamp>) {
    let outgoing = message.role == "user";
    if outgoing {
        copy_button(b, message, timestamp);
    }
    b.column()
        .fill()
        .style(PanelStyle::Bubble { outgoing })
        .insets(Insets::xy(12, 8))
        .spacing(8)
        .children(|b| {
            if outgoing {
                if !message.text.is_empty() {
                    b.label(&message.text)
                        .role(TextRole::Transcript)
                        .tone(Tone::OnAccent)
                        .wrap();
                }
            } else {
                message_body(b, &message.text);
            }
            files(b, message);
        });
    if !outgoing {
        copy_button(b, message, timestamp);
    }
}

fn copy_button(b: &mut Builder<'_, Msg>, message: &Message, timestamp: Option<&LocalStamp>) {
    if !message.text.is_empty() {
        let button = b.icon_button(Icon::Copy).size(24, 24).reveal_on_hover();
        let button = match timestamp {
            Some(stamp) => button.tooltip(&format!("Copy message · {}", stamp.full_label)),
            None => button.tooltip("Copy message"),
        };
        button.on_click(Msg::Copy(message.text.clone()));
    }
}

fn files(b: &mut Builder<'_, Msg>, message: &Message) {
    for file in &message.attachments {
        b.button(&file.name)
            .icon(Icon::Download)
            .align(Align::Start)
            .tooltip("Save attachment")
            .on_click(Msg::Save(file.clone()));
    }
}

// Keep native widget counts bounded even if a transcript contains thousands of
// list items. When the styling budget runs out, the rest remains readable text.
const MAX_STYLED_BLOCKS: usize = 64;

#[derive(Debug, PartialEq, Eq)]
enum Block<'a> {
    Paragraph(&'a str),
    Heading(&'a str),
    List {
        marker: &'a str,
        depth: usize,
        text: &'a str,
    },
    Code(&'a str),
}

fn message_body(b: &mut Builder<'_, Msg>, mut source: &str) {
    for _ in 0..MAX_STYLED_BLOCKS {
        match next_block(&mut source) {
            Some(Block::Paragraph(text)) => {
                b.label(text).role(TextRole::Transcript).wrap();
            }
            Some(Block::Heading(text)) => {
                b.heading(text).wrap();
            }
            Some(Block::List {
                marker,
                depth,
                text,
            }) => list_item(b, marker, depth, text),
            Some(Block::Code(code)) => code_block(b, code),
            None => return,
        }
    }
    if !source.trim().is_empty() {
        b.label(source).role(TextRole::Transcript).wrap();
    }
}

fn list_item(b: &mut Builder<'_, Msg>, marker: &str, depth: usize, text: &str) {
    b.row()
        .align_items(Align::Start)
        .insets(Insets::new(depth.min(4) as i32 * 12, 0, 0, 0))
        .spacing(6)
        .children(|b| {
            let bullet = matches!(marker, "-" | "*" | "+");
            b.label(if bullet { "•" } else { marker })
                .role(TextRole::Transcript)
                .dim();
            b.label(text).role(TextRole::Transcript).wrap().fill();
        });
}

fn code_block(b: &mut Builder<'_, Msg>, text: &str) {
    b.column().padding(8).style(PanelStyle::Card).children(|b| {
        b.label(text).mono().wrap();
    });
}

fn next_block<'a>(source: &mut &'a str) -> Option<Block<'a>> {
    while !source.is_empty() {
        let original = *source;
        let (line, tail) = take_line(original);
        *source = tail;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(fence) = fence_start(line) {
            return Some(Block::Code(take_fence_body(source, fence)));
        }
        if let Some(heading) = heading(line) {
            return Some(Block::Heading(heading));
        }
        if let Some((marker, depth, text)) = list_prefix(line) {
            take_paragraph_tail(source);
            let body_start = line.len() - text.len();
            let body_end = original.len() - source.len();
            let text = original[body_start..body_end].trim_end();
            return Some(Block::List {
                marker,
                depth,
                text,
            });
        }
        take_paragraph_tail(source);
        let end = original.len() - source.len();
        return Some(Block::Paragraph(original[..end].trim_end()));
    }
    None
}

fn take_line(source: &str) -> (&str, &str) {
    source.split_once('\n').unwrap_or((source, ""))
}

fn take_paragraph_tail(source: &mut &str) {
    while !source.is_empty() {
        let (line, tail) = take_line(source);
        if line.trim().is_empty()
            || fence_start(line).is_some()
            || heading(line).is_some()
            || list_prefix(line).is_some()
        {
            break;
        }
        *source = tail;
    }
}

fn fence_start(line: &str) -> Option<(u8, usize)> {
    let bytes = line.trim_start().as_bytes();
    let marker = *bytes.first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let count = bytes.iter().take_while(|&&byte| byte == marker).count();
    (count >= 3).then_some((marker, count))
}

fn take_fence_body<'a>(source: &mut &'a str, (marker, count): (u8, usize)) -> &'a str {
    let body = *source;
    while !source.is_empty() {
        let (line, tail) = take_line(source);
        let trimmed = line.trim();
        if trimmed.len() >= count && trimmed.bytes().all(|byte| byte == marker) {
            let end = body.len() - source.len();
            *source = tail;
            return body[..end].trim_end_matches(['\r', '\n']);
        }
        *source = tail;
    }
    body.trim_end_matches(['\r', '\n'])
}

fn heading(line: &str) -> Option<&str> {
    let line = line.trim();
    let hashes = line.bytes().take_while(|&byte| byte == b'#').count();
    let title = if (1..=6).contains(&hashes) && line[hashes..].starts_with([' ', '\t']) {
        let text = line[hashes..].trim();
        let without_suffix = text.trim_end_matches('#');
        if without_suffix.ends_with([' ', '\t']) {
            without_suffix.trim_end()
        } else {
            text
        }
    } else {
        ["**", "__"].into_iter().find_map(|marker| {
            line.strip_prefix(marker)?
                .strip_suffix(marker)
                .filter(|text| !text.contains(marker))
                .map(str::trim)
        })?
    };
    (!title.is_empty()).then_some(title)
}

fn list_prefix(line: &str) -> Option<(&str, usize, &str)> {
    let content = line.trim_start_matches([' ', '\t']);
    let marker_len = match *content.as_bytes().first()? {
        b'-' | b'*' | b'+' => 1,
        b'0'..=b'9' => {
            let digits = content.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 9 || !matches!(content.as_bytes().get(digits), Some(b'.' | b')')) {
                return None;
            }
            digits + 1
        }
        _ => return None,
    };
    let text = &content[marker_len..];
    if !text.starts_with([' ', '\t']) {
        return None;
    }
    let indent = line.len() - content.len();
    let columns = line[..indent]
        .bytes()
        .map(|byte| if byte == b'\t' { 4 } else { 1 })
        .sum::<usize>();
    Some((
        &content[..marker_len],
        columns / 2,
        text.trim_start_matches([' ', '\t']),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use vibe_ui::{Fonts, Size, Theme, leak_font};

    #[test]
    fn rolling_page_keeps_the_correct_occurrence_of_a_repeated_message() {
        let row = |text: &str| Message {
            text: text.into(),
            ..Message::default()
        };
        let old = [row("dropped"), row("hi"), row("other"), row("hi")];
        let new = [row("hi"), row("other"), row("hi"), row("new")];
        assert_eq!(matching_row(&old, &new, 3), Some(2));
        assert_eq!(matching_row(&old, &new, 0), None);
    }

    #[test]
    fn timestamp_uses_local_day_and_desktop_clock_format() {
        let utc_midnight = 1_767_225_600_000;
        let west = Clock::new(0, -480).with_24h(false);
        let local = LocalStamp::new(west, utc_midnight).expect("local timestamp");
        assert_eq!(local.date_label(), "Wed 31 Dec, 2025");
        assert_eq!(local.time_label, "4:00 PM");
        let utc = LocalStamp::new(Clock::default(), utc_midnight).expect("UTC timestamp");
        assert_eq!(utc.date_label(), "Thu 1 Jan, 2026");
        assert_eq!(utc.time_label, "00:00");
        assert_ne!(local.boundary.day, utc.boundary.day);
        assert!(LocalStamp::new(west, u64::MAX).is_none());
    }

    #[test]
    fn time_separators_follow_day_boundaries_and_five_minute_gaps() {
        let first = StampBoundary {
            day: 10,
            milliseconds: 3_000_000,
        };
        let next = |day, gap| StampBoundary {
            day,
            milliseconds: first.milliseconds + gap,
        };
        assert_eq!(first.separator_after(None), Some(Separator::Day));
        assert_eq!(
            next(10, TIME_GROUP_GAP_MS - 1).separator_after(Some(first)),
            None
        );
        assert_eq!(
            next(10, TIME_GROUP_GAP_MS).separator_after(Some(first)),
            Some(Separator::Time)
        );
        assert_eq!(
            next(11, 1).separator_after(Some(first)),
            Some(Separator::Day)
        );
    }

    #[test]
    fn growing_reply_retains_existing_row_handles_and_follows_tail() {
        let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
            .expect("bundled font parses");
        let mut ui = Ui::new(
            Theme::light(Fonts {
                ui: font,
                light: font,
                mono: font,
            }),
            Size::new(400, 230),
        );
        let mut history = WidgetId::NONE;
        ui.build(|b| {
            b.scroll().fill().bind(&mut history);
        });
        let mut messages = vec![
            Message {
                sequence: Some(1),
                role: "user".into(),
                text: "Explain".into(),
                ..Message::default()
            },
            Message {
                sequence: Some(2),
                role: "assistant".into(),
                text: "One".into(),
                ..Message::default()
            },
        ];
        let mut feed = Feed::default();
        let viewport = feed.capture(&mut ui, history);
        feed.update(&mut ui, history, &[], &messages, true, viewport);
        let rows = feed.rows.clone();
        let previous = messages.clone();
        messages[1].text = "One more paragraph. ".repeat(30);
        let viewport = feed.capture(&mut ui, history);
        feed.update(&mut ui, history, &previous, &messages, false, viewport);
        assert_eq!(feed.rows, rows);
        assert!(at_tail(&mut ui, history));
        messages[1].timestamp_ms = Some(1_767_225_360_000);
        assert!(!can_patch_reply(&previous, &messages));
    }

    #[test]
    fn timezone_changes_keep_the_current_message_anchored() {
        let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
            .expect("bundled desktop font parses");
        let mut ui = Ui::new(
            Theme::light(Fonts {
                ui: font,
                light: font,
                mono: font,
            }),
            Size::new(400, 230),
        );
        let mut history = WidgetId::NONE;
        ui.build(|b| {
            b.scroll().fill().spacing(12).bind(&mut history);
        });
        let messages: Vec<_> = (0..18)
            .map(|index| Message {
                timestamp_ms: Some(1_767_225_360_000 + index * 60_000),
                text: format!("Message {index}"),
                role: "assistant".into(),
                ..Message::default()
            })
            .collect();
        let mut feed = Feed::default();
        let empty = feed.capture(&mut ui, history);
        feed.update(&mut ui, history, &[], &messages, true, empty);

        let current = ui.scroll_position(history).expect("history scroll").0;
        let top = ui.rect(history).y;
        let target = ui.rect(feed.rows[6]).y;
        ui.scroll_to(history, current + target - top + 5);
        let before = feed.capture(&mut ui, history);
        assert_eq!(before.anchor, Some((6, 5)));
        assert!(!before.following);

        feed.set_clock(&mut ui, history, &messages, Clock::new(0, -480));
        let after = feed.capture(&mut ui, history);
        assert_eq!(after.anchor, before.anchor);
        assert!(!after.following);
        assert!(
            after.offset < before.offset,
            "the local date boundary moved"
        );
    }

    #[test]
    fn markdown_recognizes_headings_lists_and_incomplete_fences() {
        let mut text = "Hi.
Second line.

**Hamster**
- First
  + Nested
12) Ordered
## Details ##
```rust
let x = 1;
```
Again
~~~
last";
        let blocks: Vec<_> = core::iter::from_fn(|| next_block(&mut text)).collect();
        assert_eq!(
            blocks,
            vec![
                Block::Paragraph(
                    "Hi.
Second line."
                ),
                Block::Heading("Hamster"),
                Block::List {
                    marker: "-",
                    depth: 0,
                    text: "First"
                },
                Block::List {
                    marker: "+",
                    depth: 1,
                    text: "Nested"
                },
                Block::List {
                    marker: "12)",
                    depth: 0,
                    text: "Ordered"
                },
                Block::Heading("Details"),
                Block::Code("let x = 1;"),
                Block::Paragraph("Again"),
                Block::Code("last"),
            ]
        );
    }

    #[test]
    fn literal_punctuation_and_code_remain_visible() {
        let mut text = "#hashtag
12.5 °C
**Unfinished

````text
- literal
```
````";
        assert_eq!(
            next_block(&mut text),
            Some(Block::Paragraph(
                "#hashtag
12.5 °C
**Unfinished"
            ))
        );
        assert_eq!(
            next_block(&mut text),
            Some(Block::Code(
                "- literal
```"
            ))
        );
        assert_eq!(next_block(&mut text), None);
    }
}
