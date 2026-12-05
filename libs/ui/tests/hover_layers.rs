//! Context actions belong only to the active input layer.

use vibe_gfx::Surface;
use vibe_ui::{Builder, Event, Icon, Modifiers, MouseButton, Point, Size, Theme, Ui, WidgetId};

#[path = "../examples/common/harness.rs"]
mod harness;

#[derive(Clone, Debug, PartialEq)]
enum Msg {
    Copy,
}

struct Scene {
    ui: Ui<Msg>,
    pixels: Surface<'static>,
    action: WidgetId,
    row: WidgetId,
    menu: WidgetId,
}

impl Scene {
    fn new() -> Self {
        let mut scene = Self {
            ui: Ui::new(Theme::dark(harness::fonts()), Size::new(300, 240)),
            pixels: Surface::new(300, 240),
            action: WidgetId::NONE,
            row: WidgetId::NONE,
            menu: WidgetId::NONE,
        };
        scene.ui.build(|b: &mut Builder<'_, Msg>| {
            b.row()
                .width(300)
                .height(48)
                .bind(&mut scene.row)
                .children(|b| {
                    b.label("Message").fill();
                    b.icon_button(Icon::Copy)
                        .reveal_on_hover()
                        .on_click(Msg::Copy)
                        .bind(&mut scene.action);
                });
            b.dropdown(&["One", "Two"], 0)
                .width(100)
                .bind(&mut scene.menu);
        });
        scene.paint();
        scene
    }
    fn event(&mut self, event: Event) {
        self.ui.handle_event(event, 1000);
    }
    fn paint(&mut self) {
        self.ui.paint(&mut self.pixels.canvas());
    }
    fn action_pixels(&mut self) -> Vec<u32> {
        let r = self.ui.rect(self.action);
        let pixels = &self.pixels;
        (r.y..r.bottom())
            .flat_map(|y| (r.x..r.right()).map(move |x| pixels.pixel(x, y).unwrap()))
            .collect()
    }
    fn click(&mut self, p: Point) {
        self.event(Event::PointerDown {
            pos: p,
            button: MouseButton::Left,
            mods: Modifiers::NONE,
        });
        self.event(Event::PointerUp {
            pos: p,
            button: MouseButton::Left,
        });
    }
}

#[test]
fn modal_blocks_underlying_context_action_paint_and_input_then_restores_it() {
    let mut scene = Scene::new();
    scene.ui.open_modal(|b| {
        b.column().size(120, 70).children(|b| {
            b.label("Account settings");
        });
    });
    scene.event(Event::PointerLeave);
    scene.paint();
    let hidden = scene.action_pixels();
    scene.event(Event::PointerMove(Point::new(20, 20)));
    scene.paint();
    assert_eq!(
        scene.action_pixels(),
        hidden,
        "the modal scrim must not gain a message action under the pointer"
    );
    let r = scene.ui.rect(scene.action);
    scene.click(Point::new(r.x + r.w / 2, r.y + r.h / 2));
    assert_eq!(
        scene.ui.next_message(),
        None,
        "underlying message actions cannot receive modal input"
    );
    scene.ui.close_modal();
    scene.event(Event::PointerLeave);
    scene.paint();
    let idle = scene.action_pixels();
    scene.event(Event::PointerMove(Point::new(20, 20)));
    scene.paint();
    assert_ne!(
        scene.action_pixels(),
        idle,
        "closing settings restores normal row hover behavior"
    );
}

#[test]
fn popup_blocks_unrelated_context_action_reveal() {
    let mut scene = Scene::new();
    let r = scene.ui.rect(scene.menu);
    scene.click(Point::new(r.x + r.w / 2, r.y + r.h / 2));
    assert!(scene.ui.popup_open());
    scene.event(Event::PointerLeave);
    scene.paint();
    let hidden = scene.action_pixels();
    scene.event(Event::PointerMove(Point::new(20, 20)));
    scene.paint();
    assert_eq!(
        scene.action_pixels(),
        hidden,
        "a popup owns the pointer even outside its own bounds"
    );
}

#[test]
fn disabled_ancestors_do_not_reveal_context_actions() {
    let mut scene = Scene::new();
    scene.ui.set_enabled(scene.row, false);
    scene.event(Event::PointerLeave);
    scene.paint();
    let hidden = scene.action_pixels();
    scene.event(Event::PointerMove(Point::new(20, 20)));
    scene.paint();
    assert_eq!(
        scene.action_pixels(),
        hidden,
        "disabled rows must not expose enabled-looking actions"
    );
}
