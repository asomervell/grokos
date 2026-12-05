//! The text area as an editor: incremental repaint on big documents, indentation keys,
//! undo grouping and revisions, verbatim loading, mouse selection modes and autoscroll,
//! read-only mode, window key hooks and the modal layer — all through the public API.

use vibe_gfx::Surface;
use vibe_ui::*;

#[path = "../examples/common/harness.rs"]
mod harness;

#[derive(Clone, Debug, PartialEq)]
enum Msg {
    Changed,
    Cursor(usize),
    Context(usize),
    Key(char),
    Ok,
    Cancel,
}

struct Env {
    ui: Ui<Msg>,
    surface: Surface<'static>,
    now: u64,
    msgs: Vec<Msg>,
    area: WidgetId,
}

impl Env {
    fn new(w: i32, h: i32, text: &str, opts: TextAreaOptions) -> Env {
        let mut ui = Ui::new(Theme::light(harness::fonts()), Size::new(w, h));
        let mut area = WidgetId::NONE;
        ui.build(|b| {
            b.text_area("").mono().options(opts).fill().on_change(Msg::Changed).on_select(Msg::Cursor).on_context_menu(Msg::Context).bind(&mut area);
        });
        ui.load_text(area, text.to_string());
        ui.focus(area);
        let mut e = Env { ui, surface: Surface::new(w, h), now: 1000, msgs: Vec::new(), area };
        e.ev(Event::Tick);
        e.paint();
        e
    }

    fn ev(&mut self, ev: Event) {
        self.now += 20;
        self.ui.handle_event(ev, self.now);
        while let Some(m) = self.ui.next_message() {
            self.msgs.push(m);
        }
    }

    fn key(&mut self, k: Key, m: Modifiers) {
        self.ev(Event::KeyDown { key: k, mods: m });
        self.ev(Event::KeyUp { key: k, mods: m });
    }

    fn typ(&mut self, s: &str) {
        for c in s.chars() {
            self.ev(Event::KeyDown { key: Key::Char(c.to_ascii_lowercase()), mods: Modifiers::NONE });
            self.ev(Event::Text(c));
        }
    }

    fn paint(&mut self) -> Region {
        self.ui.paint(&mut self.surface.canvas())
    }

    fn text(&self) -> &str {
        self.ui.text(self.area)
    }

    fn click(&mut self, p: Point, clicks: u32) {
        for _ in 0..clicks {
            self.ev(Event::PointerDown { pos: p, button: MouseButton::Left, mods: Modifiers::NONE });
            self.ev(Event::PointerUp { pos: p, button: MouseButton::Left });
        }
    }
}

fn editor_opts() -> TextAreaOptions {
    TextAreaOptions { line_numbers: true, highlight_line: true, tab_indents: true, plain: true, ..TextAreaOptions::default() }
}

#[test]
fn embedded_composer_keeps_one_surface_through_focus_and_edits() {
    for theme in [Theme::light(harness::fonts()), Theme::dark(harness::fonts())] {
        let mut ui = Ui::<Msg>::new(theme, Size::new(240, 80));
        let mut area = WidgetId::NONE;
        ui.build(|b| {
            b.column().style(PanelStyle::Composer).padding(8).fill().children(|b| {
                b.text_area("").embedded().fill().bind(&mut area);
            });
        });
        let mut surface = Surface::new(240, 80);
        ui.paint(&mut surface.canvas());
        let r = ui.rect(area);
        let sample = Point::new(r.right() - 10, r.y + 4);
        assert_eq!(surface.pixel(sample.x, sample.y), Some(theme.colors.control.0));
        assert_eq!(surface.pixel(r.x - 2, sample.y), surface.pixel(sample.x, sample.y));
        ui.focus(area);
        ui.load_text(area, "Draft".into());
        ui.paint(&mut surface.canvas());
        assert_eq!(surface.pixel(sample.x, sample.y), Some(theme.colors.control.0));
        ui.load_text(area, String::new());
        ui.paint(&mut surface.canvas());
        assert_eq!(surface.pixel(sample.x, sample.y), Some(theme.colors.control.0));
    }
}

#[test]
fn compact_embedded_composer_centers_ink_and_caret_at_every_scale() {
    fn bounds_of(surface: &Surface<'_>, r: Rect, keep: impl Fn(u32) -> bool) -> Rect {
        let mut bounds = Rect::EMPTY;
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                if keep(surface.pixel(x, y).expect("composer pixel")) {
                    bounds = bounds.union(&Rect::new(x, y, 1, 1));
                }
            }
        }
        bounds
    }
    for percent in [100, 125, 150, 175, 200] {
        let scale = Scale::new(percent).expect("supported scale");
        let mut theme = Theme::light(harness::fonts()).scaled(scale);
        theme.colors.accent = Color::hex(0xC02F83);
        let size = Size::new(scale.px(260), scale.px(36));
        let mut ui = Ui::<Msg>::new(theme, size);
        let mut area = WidgetId::NONE;
        ui.build(|b| {
            b.text_area("").placeholder("H").embedded().fill().bind(&mut area);
        });
        let mut surface = Surface::new(size.w, size.h);
        ui.paint(&mut surface.canvas());
        let r = ui.rect(area);
        let ink = bounds_of(&surface, r, |pixel| pixel != theme.colors.control.0);
        assert!((ink.y + ink.bottom() - r.y - r.bottom()).abs() <= 2,
            "{percent}% placeholder should visually center: {ink:?}, {r:?}");
        ui.handle_event(Event::Tick, 10);
        ui.focus(area);
        ui.paint(&mut surface.canvas());
        let caret = bounds_of(&surface, r, |pixel| pixel == theme.colors.accent.0);
        assert_eq!(caret.x - r.x, scale.px(4), "compact leading inset");
        assert!((caret.y + caret.bottom() - r.y - r.bottom()).abs() <= 1,
            "{percent}% caret should center: {caret:?}, {r:?}");
        assert_eq!(caret.h, TextRole::Body.line_height(&theme));

        for (i, c) in ['H', '\n', 'H', '\n', 'H'].into_iter().enumerate() {
            let now = 20 + i as u64 * 2;
            if c == '\n' {
                ui.handle_event(Event::KeyDown { key: Key::Enter, mods: Modifiers::NONE }, now);
                ui.handle_event(Event::KeyUp { key: Key::Enter, mods: Modifiers::NONE }, now + 1);
            } else {
                ui.handle_event(Event::Text(c), now);
            }
        }
        assert_eq!(ui.text(area), "H\nH\nH");
        ui.paint(&mut surface.canvas());
        let last = bounds_of(&surface, r, |pixel| pixel == theme.colors.accent.0);
        assert!((last.y - caret.y).abs() <= 1, "last row stays centered after scrolling");
        for offset in [0, ui.text(area).len(), 0, ui.text(area).len()] {
            ui.select_text(area, offset..offset);
            ui.paint(&mut surface.canvas());
            let visible = bounds_of(&surface, r, |pixel| pixel == theme.colors.accent.0);
            assert!((visible.y - caret.y).abs() <= 1, "scrolling between first and last row stays stable");
            assert_eq!(visible.h, caret.h);
        }
    }
}

fn big_doc() -> String {
    (0..20_000).map(|i| format!("{i:05} the quick brown fox jumps over the lazy dog\n")).collect()
}

#[test]
fn typing_in_a_big_document_repaints_one_row() {
    for wrap in [true, false] {
        let mut e = Env::new(900, 600, &big_doc(), TextAreaOptions { wrap, ..editor_opts() });
        // Bring line 10 010 to the bottom of the view, then put the caret 10 lines above.
        let below = e.ui.line_offset(e.area, 10_010);
        e.ui.select_text(e.area, below..below);
        let off = e.ui.line_offset(e.area, 10_000);
        e.ui.select_text(e.area, off + 6..off + 6);
        e.paint();
        e.typ("x");
        let d = e.paint();
        assert!(d.area() <= 900 * 40, "wrap {wrap}: typing repainted {} px ({:?})", d.area(), d.bounds());
        assert!(e.text()[off..].starts_with("10000 xthe"));
        // The caret blink repaints the caret only.
        e.now += 600;
        e.ev(Event::Tick);
        let d = e.paint();
        assert!(d.area() > 0 && d.area() <= 2 * 30, "blink repainted {} px", d.area());
        // Enter moves the rows below: everything under the caret, nothing above.
        e.key(Key::Enter, Modifiers::NONE);
        let d = e.paint();
        let r = e.ui.rect(e.area);
        // (The scrollbar track is repainted too: the thumb got smaller.)
        assert!(!d.iter().any(|q| q.contains(Point::new(r.x + 100, r.y + 30))), "{:?}", d.bounds());
        assert!(d.area() < (r.w * r.h * 6 / 10) as u64, "{}", d.area());
        assert_eq!(e.ui.text_position(e.area).lines, 20_002);
        // Undo restores the text and the line count.
        e.key(Key::Char('z'), Modifiers::CTRL);
        e.key(Key::Char('z'), Modifiers::CTRL);
        assert_eq!(e.text(), big_doc());
        assert_eq!(e.ui.text_position(e.area).lines, 20_001);
        let st = e.ui.text_stats(e.area);
        assert!(st.history_bytes < 4096, "{st:?}");
        assert!(st.index_bytes < 20_002 * 16 * 3 / 2, "{st:?}");
    }
}

#[test]
fn indentation_keys() {
    let mut e = Env::new(600, 400, "fn f() {\n    one\n    two\n}\n", editor_opts());
    // Enter keeps the indentation of the line.
    let p = e.text().find("one").unwrap() + 3;
    e.ui.select_text(e.area, p..p);
    e.key(Key::Enter, Modifiers::NONE);
    e.typ("new");
    assert_eq!(e.text(), "fn f() {\n    one\n    new\n    two\n}\n");
    // Smart Home: first non-blank, then column 0, then back.
    e.key(Key::Home, Modifiers::NONE);
    assert_eq!(e.ui.text_position(e.area).column, 4);
    e.key(Key::Home, Modifiers::NONE);
    assert_eq!(e.ui.text_position(e.area).column, 0);
    e.key(Key::Home, Modifiers::NONE);
    assert_eq!(e.ui.text_position(e.area).column, 4);
    // Tab inserts spaces to the next stop; Shift+Tab outdents the line.
    e.key(Key::Tab, Modifiers::NONE);
    assert!(e.text().contains("\n        new"));
    e.key(Key::Tab, Modifiers::SHIFT);
    e.key(Key::Tab, Modifiers::SHIFT);
    assert!(e.text().contains("\nnew\n"));
    // A multi-line selection indents every line, as one undo step.
    e.key(Key::Home, Modifiers::CTRL);
    e.key(Key::Down, Modifiers::SHIFT);
    e.key(Key::Down, Modifiers::SHIFT);
    e.key(Key::Tab, Modifiers::NONE);
    assert_eq!(e.text(), "    fn f() {\n        one\nnew\n    two\n}\n");
    e.key(Key::Char('z'), Modifiers::CTRL);
    assert_eq!(e.text(), "fn f() {\n    one\nnew\n    two\n}\n");
    // Tab without `tab_indents` moves the focus instead.
    let mut o = e.ui.text_options(e.area);
    o.tab_indents = false;
    e.ui.set_text_options(e.area, o);
    let before = e.text().to_string();
    e.key(Key::Tab, Modifiers::NONE);
    assert_eq!(e.text(), before);
}

#[test]
fn revisions_undo_groups_and_replace_all() {
    let mut e = Env::new(600, 300, "alpha beta alpha", editor_opts());
    let saved = e.ui.text_revision(e.area);
    e.key(Key::End, Modifiers::CTRL);
    e.typ(" gamma delta");
    assert_ne!(e.ui.text_revision(e.area), saved);
    e.key(Key::Char('z'), Modifiers::CTRL);
    assert_eq!(e.text(), "alpha beta alpha gamma ");
    e.key(Key::Char('z'), Modifiers::CTRL);
    e.key(Key::Char('z'), Modifiers::CTRL);
    e.key(Key::Char('z'), Modifiers::CTRL);
    assert_eq!(e.text(), "alpha beta alpha");
    assert_eq!(e.ui.text_revision(e.area), saved, "undo back to the saved text");
    assert_eq!(e.ui.text_history(e.area), (false, true));
    // Replace all is one step.
    let ranges: Vec<_> = e.text().match_indices("alpha").map(|(i, m)| i..i + m.len()).collect();
    assert_eq!(e.ui.replace_ranges(e.area, &ranges, "Ω"), 2);
    assert_eq!(e.text(), "Ω beta Ω");
    assert!(e.ui.text_undo(e.area, false));
    assert_eq!(e.text(), "alpha beta alpha");
    assert!(e.ui.text_undo(e.area, true));
    assert_eq!(e.text(), "Ω beta Ω");
    // Changes and caret moves are reported.
    assert!(e.msgs.contains(&Msg::Changed));
    assert!(e.msgs.iter().any(|m| matches!(m, Msg::Cursor(_))));
}

#[test]
fn verbatim_load_positions_and_lines() {
    let mut e = Env::new(500, 300, "a\r\nb\u{c}\n\nlast", editor_opts());
    assert_eq!(e.text(), "a\r\nb\u{c}\n\nlast", "load_text keeps control characters");
    assert_eq!(e.ui.text_position(e.area), TextPosition { line: 0, column: 0, lines: 4, selected_chars: 0, offset: 0 });
    assert_eq!(e.ui.line_offset(e.area, 3), 7);
    assert_eq!(e.ui.line_offset(e.area, 99), e.text().len());
    e.ui.select_text(e.area, 7..9);
    let p = e.ui.text_position(e.area);
    assert_eq!((p.line, p.column, p.selected_chars), (3, 2, 2));
    // set_text (for simple uses) still filters.
    e.ui.set_text(e.area, "x\r\ny");
    assert_eq!(e.text(), "x\ny");
}

#[test]
fn mouse_selection_modes_and_autoscroll() {
    let text: String = (0..200).map(|i| format!("row {i} word{i} end\n")).collect();
    let mut e = Env::new(600, 300, &text, TextAreaOptions { line_numbers: false, ..editor_opts() });
    let r = e.ui.rect(e.area);
    let p = Point::new(r.x + 60, r.y + 12);
    e.click(p, 2);
    assert_eq!(&e.text()[e.ui.text_selection(e.area)], "word0");
    e.now += 1000;
    e.click(p, 3);
    assert_eq!(&e.text()[e.ui.text_selection(e.area)], "row 0 word0 end\n");
    // Drag below the window and hold: the view scrolls and the selection grows.
    e.now += 1000;
    e.ev(Event::PointerDown { pos: Point::new(r.x + 20, r.y + 12), button: MouseButton::Left, mods: Modifiers::NONE });
    e.ev(Event::PointerMove(Point::new(r.x + 100, r.bottom() + 30)));
    let first = e.ui.text_selection(e.area).end;
    for _ in 0..40 {
        let d = e.ui.next_deadline().expect("autoscroll keeps ticking");
        e.now = d;
        e.ui.handle_event(Event::Tick, d);
        e.paint();
    }
    e.ev(Event::PointerUp { pos: Point::new(r.x + 100, r.bottom() + 30), button: MouseButton::Left });
    let end = e.ui.text_selection(e.area).end;
    assert!(end > first + 500, "selection {first} -> {end}");
    // Right click inside the selection keeps it and reports the context menu.
    e.msgs.clear();
    e.ev(Event::PointerDown { pos: Point::new(r.x + 40, r.y + 40), button: MouseButton::Right, mods: Modifiers::NONE });
    assert!(e.msgs.iter().any(|m| matches!(m, Msg::Context(_))));
}

#[test]
fn read_only_copies_but_does_not_change() {
    let mut e = Env::new(400, 200, "fixed text", TextAreaOptions { read_only: true, ..editor_opts() });
    e.typ("zz");
    e.key(Key::Backspace, Modifiers::NONE);
    e.key(Key::Enter, Modifiers::NONE);
    e.key(Key::Char('a'), Modifiers::CTRL);
    e.key(Key::Char('x'), Modifiers::CTRL);
    assert_eq!(e.text(), "fixed text");
    assert!(e.ui.take_requests().contains(&Request::SetClipboard("fixed text".into())));
    e.ev(Event::Paste("p".into()));
    assert_eq!(e.text(), "fixed text");
}

#[test]
fn key_hook_and_modal_layer() {
    let mut e = Env::new(600, 400, "body", editor_opts());
    e.ui.on_key(|k, m, _| match k {
        Key::Char(c) if m.ctrl && c == 's' => Some(Msg::Key(c)),
        _ => None,
    });
    e.key(Key::Char('s'), Modifiers::CTRL);
    assert!(e.msgs.contains(&Msg::Key('s')));
    let mut field = WidgetId::NONE;
    e.ui.open_modal(|b| {
        b.card().width(300).padding(16).spacing(10).children(|b| {
            b.text_field("name").bind(&mut field);
            b.row().children(|b| {
                b.button("Cancel").cancel_button().on_click(Msg::Cancel);
                b.button("OK").default_button().on_click(Msg::Ok);
            });
        });
    });
    e.ui.focus(field);
    e.paint();
    // The window's shortcuts pause, typing goes to the dialog, clicks outside are swallowed.
    e.msgs.clear();
    e.key(Key::Char('s'), Modifiers::CTRL);
    assert!(!e.msgs.contains(&Msg::Key('s')));
    e.typ("!");
    assert_eq!(e.ui.text(field), "name!");
    assert_eq!(e.text(), "body");
    let r = e.ui.rect(e.area);
    e.click(Point::new(r.x + 5, r.y + 5), 1);
    e.typ("?");
    assert_eq!(e.text(), "body");
    // Tab stays inside, Enter = default button of the dialog.
    for _ in 0..5 {
        e.key(Key::Tab, Modifiers::NONE);
        assert!(e.ui.focused().is_some());
    }
    e.key(Key::Escape, Modifiers::NONE);
    assert!(e.msgs.contains(&Msg::Cancel));
    e.ui.close_modal();
    assert!(!e.ui.modal_open());
    assert_eq!(e.ui.focused(), Some(e.area), "focus comes back");
    let d = e.paint();
    assert_eq!(d.bounds(), Rect::new(0, 0, 600, 400));
    e.ui.post(Msg::Ok);
    assert_eq!(e.ui.next_message(), Some(Msg::Ok));
}
