//! Native chat widgets and composer layout.

use vibe_ui::{Align, Builder, ButtonStyle, Color, Icon, Insets, PanelStyle, Ui, WidgetId};

use super::Msg;
use crate::Attachment;

#[derive(Default)]
pub(super) struct Chat {
    pub(super) title: WidgetId,
    pub(super) privacy: WidgetId,
    pub(super) header: WidgetId,
    pub(super) header_center: WidgetId,
    pub(super) sidebar_toggle: WidgetId,
    pub(super) avatar_canvas: WidgetId,
    pub(super) avatar: crate::avatar::Avatar,
    pub(super) history: WidgetId,
    pub(super) status: WidgetId,
    pub(super) sync_status: WidgetId,
    pub(super) turn_status: WidgetId,
    pub(super) empty: WidgetId,
    pub(super) landing: WidgetId,
    pub(super) login: WidgetId,
    pub(super) composer_card: WidgetId,
    pub(super) composer: WidgetId,
    pub(super) pending: WidgetId,
    pub(super) attach: WidgetId,
    pub(super) send: WidgetId,
    pub(super) microphone: WidgetId,
    pub(super) voice: WidgetId,
    pub(super) jump: WidgetId,
    pub(super) details: WidgetId,
}

impl Chat {
    pub(super) fn build(b: &mut Builder<'_, Msg>) -> Self {
        let mut chat = Self::default();
        b.column().fill().children(|b| {
            chat.header(b);
            chat.body(b);
            chat.composer(b);
        });
        chat
    }

    fn header(&mut self, b: &mut Builder<'_, Msg>) {
        b.row()
            .style(PanelStyle::Window)
            .insets(Insets::xy(16, 8))
            .height(56)
            .bind(&mut self.header)
            .spacing(8)
            .children(|b| {
                b.row().width(120).children(|b| {
                    b.spacer().fill();
                    b.icon_button(Icon::Menu)
                        .flat()
                        .tooltip("Show or hide conversations")
                        .on_click(Msg::ToggleSidebar)
                        .bind(&mut self.sidebar_toggle);
                });
                b.row()
                    .fill()
                    .justify(vibe_ui::Justify::Center)
                    .children(|b| {
                        b.stack()
                            .style(PanelStyle::Capsule)
                            .bind(&mut self.header_center)
                            .children(|b| {
                                b.row()
                                    .spacing(8)
                                    .insets(Insets::xy(12, 6))
                                    .align_items(Align::Center)
                                    .children(|b| {
                                        b.canvas(Color::TRANSPARENT)
                                            .size(24, 24)
                                            .bind(&mut self.avatar_canvas);
                                        b.label("Grok Bot").bind(&mut self.title);
                                    });
                                b.button("")
                                    .flat()
                                    .on_click(Msg::ToggleDetails)
                                    .tooltip("Conversation details")
                                    .bind(&mut self.details);
                            });
                    });
                b.icon_button(Icon::ArrowDown)
                    .tooltip("Jump to latest")
                    .on_click(Msg::Jump)
                    .visible(false)
                    .bind(&mut self.jump);
                b.row().width(120).children(|b| {
                    b.spacer().fill();
                    b.row()
                        .style(PanelStyle::Capsule)
                        .visible(false)
                        .bind(&mut self.privacy)
                        .insets(Insets::xy(12, 8))
                        .spacing(7)
                        .children(|b| {
                            b.icon(Icon::Lock, 15);
                            b.label("Private");
                        });
                });
            });
    }

    fn body(&mut self, b: &mut Builder<'_, Msg>) {
        b.stack().fill().children(|b| {
            b.scroll()
                .fill()
                .spacing(10)
                .insets(Insets::new(18, 18, 22, 18))
                .on_scroll(Msg::Scroll)
                .bind(&mut self.history);
            b.caption("")
                .align(Align::Center)
                .visible(false)
                .bind(&mut self.empty);
            b.column()
                .spacing(14)
                .align(Align::Center)
                .align_items(Align::Center)
                .bind(&mut self.landing)
                .children(|b| {
                    b.icon(Icon::Grok, 44);
                    b.title("Grok Bot");
                    b.button("Sign in")
                        .primary()
                        .on_click(Msg::Login)
                        .bind(&mut self.login);
                });
        });
    }

    fn composer(&mut self, b: &mut Builder<'_, Msg>) {
        b.column()
            .spacing(5)
            .insets(Insets::new(16, 2, 16, 14))
            .children(|b| {
                b.caption("")
                    .wrap()
                    .visible(false)
                    .bind(&mut self.sync_status);
                b.caption("")
                    .max_lines(2)
                    .visible(false)
                    .bind(&mut self.status);
                b.caption("")
                    .max_lines(2)
                    .visible(false)
                    .bind(&mut self.turn_status);
                b.column()
                    .padding(8)
                    .spacing(5)
                    .style(PanelStyle::Composer)
                    .visible(false)
                    .bind(&mut self.composer_card)
                    .children(|b| {
                        b.column().visible(false).bind(&mut self.pending);
                        b.row().align_items(Align::Center).spacing(4).children(|b| {
                            b.icon_button(Icon::Plus)
                                .style(ButtonStyle::Secondary)
                                .size(28, 28)
                                .tooltip("Attach file")
                                .on_click(Msg::Attach)
                                .bind(&mut self.attach);
                            b.text_area("")
                                .placeholder("Message")
                                .embedded()
                                .fill()
                                .auto_grow(28, 5)
                                .on_change(Msg::DraftChanged)
                                .on_submit(Msg::Send)
                                .bind(&mut self.composer);
                            b.row().spacing(8).children(|b| {
                                b.icon_button(Icon::Microphone)
                                    .style(ButtonStyle::Secondary)
                                    .size(28, 28)
                                    .enabled(false)
                                    .tooltip("Dictation is not available in the native app yet")
                                    .bind(&mut self.microphone);
                                b.icon_button(Icon::VoiceWave)
                                    .size(28, 28)
                                    .primary()
                                    .enabled(false)
                                    .tooltip("Voice chat is not available in the native app yet")
                                    .bind(&mut self.voice);
                                b.icon_button(Icon::ArrowUp)
                                    .size(28, 28)
                                    .primary()
                                    .visible(false)
                                    .tooltip("Send message")
                                    .on_click(Msg::Send)
                                    .bind(&mut self.send);
                            });
                        });
                    });
            });
    }

    pub(super) fn render_pending(&self, ui: &mut Ui<Msg>, pending: &[Attachment]) {
        ui.set_visible(self.pending, !pending.is_empty());
        ui.rebuild(self.pending, |b| {
            if pending.is_empty() {
                return;
            }
            b.scroll()
                .height(30 * pending.len().min(3) as i32)
                .children(|b| {
                    for attachment in pending {
                        b.row().height(30).spacing(6).children(|b| {
                            b.icon(Icon::File, 15);
                            b.label(&attachment.name).fill();
                            b.icon_button(Icon::Close)
                                .size(28, 28)
                                .tooltip("Remove attachment")
                                .on_click(Msg::RemoveAttachment(attachment.id.clone()));
                        });
                    }
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_ui::{Fonts, Scale, Size, Theme, leak_font};

    #[test]
    fn composer_uses_compact_reference_geometry_at_every_scale() {
        let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
            .expect("bundled font parses");
        let fonts = Fonts {
            ui: font,
            light: font,
            mono: font,
        };
        for percent in [100, 125, 200] {
            let scale = Scale::new(percent).expect("supported scale");
            let mut ui = Ui::<Msg>::new(
                Theme::dark(fonts).scaled(scale),
                Size::new(scale.px(560), scale.px(360)),
            );
            let mut chat = Chat::default();
            ui.build(|b| chat = Chat::build(b));
            ui.set_visible(chat.landing, false);
            ui.set_visible(chat.composer_card, true);
            let card = ui.rect(chat.composer_card);
            let attach = ui.rect(chat.attach);
            assert_eq!(
                card.h,
                scale.px(44),
                "reference composer height at {percent}%"
            );
            assert_eq!(attach.w, scale.px(28));
            assert_eq!(attach.h, scale.px(28));
            assert_eq!(attach.x - card.x, scale.px(8));
            assert_eq!(attach.y - card.y, scale.px(8));
        }
    }
}
