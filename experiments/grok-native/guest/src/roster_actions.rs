//! Native sidebar menu actions and group dialogs.

use alloc::{format, string::String, vec};
use vibe_ui::{Align, Icon, MenuItem, Point, Tone, Ui, WidgetId};

use crate::{
    model::{AppState, Command},
    roster_settings::{SidebarChange, agent_id, group_name},
    ui::Msg,
};

use super::{Entry, Roster, display_title};

#[derive(Clone, Debug)]
pub(crate) enum RosterAction {
    Select(usize),
    Open(usize),
    OpenPinned(String),
    Activate(usize),
    Context(usize),
    SearchSubmit,
    Menu,
    Edit(GroupEdit),
    CommitGroup,
    CloseGroup,
    ChooseGroup(String),
    Change(SidebarChange),
}

#[derive(Clone, Debug)]
pub(crate) enum GroupEdit {
    Create(Option<String>),
    Rename(String),
    Remove(String),
}

pub(super) struct GroupDialog {
    edit: GroupEdit,
    input: WidgetId,
    error: WidgetId,
}

impl Roster {
    pub(crate) fn action(
        &mut self,
        ui: &mut Ui<Msg>,
        state: &AppState,
        action: RosterAction,
    ) -> Result<Option<Command>, String> {
        match action {
            RosterAction::Select(index) if self.id_at(index).is_some() => {
                // Settle the list's Context action first. A right click also selects a row.
                ui.post(Msg::Roster(RosterAction::Open(index)));
            }
            RosterAction::Open(index) if !ui.popup_open() => {
                ui.post(Msg::SelectConversation(index));
            }
            RosterAction::OpenPinned(id) => return Ok(self.open_pin(state, &id)),
            RosterAction::Activate(index) => {
                ui.post(Msg::SelectConversation(index));
            }
            RosterAction::Context(index) => self.show_menu(ui, state, Some(index)),
            RosterAction::SearchSubmit => {
                if let Some(conversation) = self.pinned.first() {
                    return Ok(self.open_pin(state, &conversation.id));
                }
                if let Some(index) = self
                    .rows
                    .iter()
                    .position(|entry| entry.conversation_id().is_some())
                {
                    ui.post(Msg::SelectConversation(index));
                }
            }
            RosterAction::Menu => self.show_menu(ui, state, None),
            RosterAction::Edit(edit) if !state.busy => self.open_group_editor(ui, state, edit),
            RosterAction::CommitGroup if !state.busy => return Ok(self.commit_group(ui)),
            RosterAction::CloseGroup => {
                self.edit = None;
                ui.close_modal();
            }
            RosterAction::ChooseGroup(agent) if !state.busy => {
                Self::open_group_picker(ui, state, &agent);
            }
            RosterAction::Change(change) if !state.busy && state.sidebar.is_some() => {
                if matches!(&change, SidebarChange::MoveBot { .. }) && ui.modal_open() {
                    ui.close_modal();
                }
                return Ok(Some(Command::OrganizeSidebar(change)));
            }
            _ => {}
        }
        Ok(None)
    }

    fn open_pin(&self, state: &AppState, id: &str) -> Option<Command> {
        if state.selected_conversation.as_deref() == Some(id)
            || !self.pinned.iter().any(|conversation| conversation.id == id)
        {
            return None;
        }
        Some(Command::SelectConversation {
            id: id.into(),
            request_id: 0,
        })
    }

    fn show_menu(&self, ui: &mut Ui<Msg>, state: &AppState, index: Option<usize>) {
        let Some(settings) = state.sidebar.as_ref().filter(|_| !state.busy) else {
            return;
        };
        let mut items = vec![menu_item(
            "New group…",
            Icon::Plus,
            RosterAction::Edit(GroupEdit::Create(None)),
        )];
        let entry = index.and_then(|index| self.rows.get(index));
        match entry {
            Some(Entry::Group { id, .. }) => {
                items.insert(
                    0,
                    menu_item(
                        "Rename group…",
                        Icon::Edit,
                        RosterAction::Edit(GroupEdit::Rename(id.clone())),
                    ),
                );
                items.insert(
                    1,
                    menu_item(
                        "Remove group…",
                        Icon::Trash,
                        RosterAction::Edit(GroupEdit::Remove(id.clone())),
                    ),
                );
                items.insert(2, MenuItem::separator());
            }
            _ => {
                let agent = match entry {
                    Some(Entry::Bot { agent, .. }) => agent.clone(),
                    None => state.selected_conversation.as_deref().and_then(agent_id),
                    _ => None,
                };
                if let Some(agent) = agent {
                    let pinned = settings.pinned_agent_ids.contains(&agent);
                    items.insert(
                        0,
                        menu_item(
                            if pinned {
                                "Unpin conversation"
                            } else {
                                "Pin conversation"
                            },
                            Icon::Star,
                            RosterAction::Change(SidebarChange::SetPinned {
                                agent_id: agent.clone(),
                                pinned: !pinned,
                            }),
                        ),
                    );
                    if !settings.sections.is_empty() {
                        items.insert(
                            1,
                            menu_item(
                                "Move to group…",
                                Icon::Folder,
                                RosterAction::ChooseGroup(agent.clone()),
                            ),
                        );
                    }
                    items.push(menu_item(
                        "New group with this conversation…",
                        Icon::Folder,
                        RosterAction::Edit(GroupEdit::Create(Some(agent))),
                    ));
                }
            }
        }
        let anchor = if index.is_some() {
            ui.pointer().unwrap_or_else(|| ui.rect(self.list).origin())
        } else {
            let button = ui.rect(self.menu);
            Point::new(button.x, button.bottom())
        };
        ui.popup_menu(anchor, items, None);
    }

    fn open_group_editor(&mut self, ui: &mut Ui<Msg>, state: &AppState, edit: GroupEdit) {
        let Some(settings) = &state.sidebar else {
            return;
        };
        let (title, confirm, name, deleting) = match &edit {
            GroupEdit::Create(_) => ("New group", "Create group", String::new(), false),
            GroupEdit::Rename(id) | GroupEdit::Remove(id) => {
                let Some(section) = settings.sections.iter().find(|group| group.id == *id) else {
                    return;
                };
                let removing = matches!(edit, GroupEdit::Remove(_));
                let title = if removing {
                    "Remove group"
                } else {
                    "Rename group"
                };
                (title, title, section.name.clone(), removing)
            }
        };
        let mut input = WidgetId::NONE;
        let mut error = WidgetId::NONE;
        ui.open_modal(|b| {
            b.card().width(340).children(|b| {
                b.heading(title);
                if deleting {
                    b.label(&format!(
                        "Remove “{}”? Its conversations will stay in your sidebar.",
                        display_title(&name)
                    ))
                    .wrap();
                } else {
                    b.label("Group name");
                    b.text_field(&name)
                        .on_submit(Msg::Roster(RosterAction::CommitGroup))
                        .bind(&mut input);
                    b.caption("")
                        .tone(Tone::Danger)
                        .visible(false)
                        .wrap()
                        .bind(&mut error);
                }
                b.row().spacing(8).children(|b| {
                    b.spacer();
                    b.button("Cancel")
                        .cancel_button()
                        .on_click(Msg::Roster(RosterAction::CloseGroup));
                    let button = b
                        .button(confirm)
                        .on_click(Msg::Roster(RosterAction::CommitGroup));
                    if deleting {
                        button.destructive();
                    } else {
                        button.primary().default_button();
                    }
                });
            });
        });
        if !deleting {
            ui.focus(input);
            ui.select_text(input, 0..name.len());
        }
        self.edit = Some(GroupDialog { edit, input, error });
    }

    fn commit_group(&mut self, ui: &mut Ui<Msg>) -> Option<Command> {
        let dialog = self.edit.as_ref()?;
        let name = if matches!(dialog.edit, GroupEdit::Remove(_)) {
            String::new()
        } else {
            match group_name(ui.text(dialog.input)) {
                Ok(name) => name,
                Err(error) => {
                    ui.set_text(dialog.error, &error);
                    ui.set_visible(dialog.error, true);
                    return None;
                }
            }
        };
        let change = match &dialog.edit {
            GroupEdit::Create(agent_id) => SidebarChange::CreateGroup {
                name,
                agent_id: agent_id.clone(),
            },
            GroupEdit::Rename(id) => SidebarChange::RenameGroup {
                id: id.clone(),
                name,
            },
            GroupEdit::Remove(id) => SidebarChange::RemoveGroup { id: id.clone() },
        };
        self.edit = None;
        ui.close_modal();
        Some(Command::OrganizeSidebar(change))
    }

    fn open_group_picker(ui: &mut Ui<Msg>, state: &AppState, agent: &str) {
        let Some(settings) = &state.sidebar else {
            return;
        };
        let grouped = settings
            .sections
            .iter()
            .any(|section| section.agent_ids.iter().any(|id| id == agent));
        ui.open_modal(|b| {
            b.card().width(340).children(|b| {
                b.heading("Move to group");
                let items = settings.sections.len() + usize::from(grouped);
                let height = 40 * items.clamp(1, 5) as i32;
                b.scroll().height(height).spacing(4).children(|b| {
                    for section in &settings.sections {
                        let active = section.agent_ids.iter().any(|id| id == agent);
                        b.button(&display_title(&section.name))
                            .icon(if active { Icon::Check } else { Icon::Folder })
                            .enabled(!active)
                            .on_click(move_bot(agent, Some(section.id.clone())));
                    }
                    if grouped {
                        b.button("Remove from group")
                            .on_click(move_bot(agent, None));
                    }
                });
                b.button("Cancel")
                    .align(Align::End)
                    .cancel_button()
                    .on_click(Msg::Roster(RosterAction::CloseGroup));
            });
        });
    }
}

fn menu_item(label: &str, icon: Icon, action: RosterAction) -> MenuItem<Msg> {
    MenuItem::new(label, Msg::Roster(action)).icon(icon)
}

fn move_bot(agent: &str, group_id: Option<String>) -> Msg {
    Msg::Roster(RosterAction::Change(SidebarChange::MoveBot {
        agent_id: agent.into(),
        group_id,
    }))
}
