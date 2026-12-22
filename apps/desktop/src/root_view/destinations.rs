//! What ⌘K lists besides conversations: screens, Settings pages and their
//! sections, loaded threads, saved items, plugin panels and actions, and the
//! other workspaces. Built from what the sessions already hold.

use std::collections::HashSet;

use components::quick_switcher::{Destination, destination_item, thread_item};
use components::sidebar::SidebarSource;
use components::{CollectionsSource, IconName, SidebarView, SwitchItem, SwitchKind, SwitchTarget};
use domain::{Message, MessageId};
use gpui::{App, Context, SharedString, Window};
use settings::WorkspaceKey;

use super::{RightPanel, RootView};
use crate::session::WorkspaceSession;
use crate::settings_window::Page;

/// Most loaded threads listed per workspace.
const MAX_THREADS: usize = 200;
/// Words of a saved message shown as its row's name.
const SAVED_WORDS: usize = 10;

impl RootView {
    /// The destination rows, built once when the switcher opens.
    pub(super) fn destination_items(&self, cx: &App) -> Vec<SwitchItem> {
        let l = i18n::gpui::localizer(cx);
        let w = self.workspaces.read(cx);
        let Some(active) = w.shown_in(self.window_id).cloned() else {
            return Vec::new();
        };
        let several = w.accounts().len() > 1;
        let account_name = |ws: &WorkspaceKey| -> SharedString {
            w.accounts()
                .iter()
                .find(|a| several && &a.key == ws)
                .map(|a| a.name.to_string().into())
                .unwrap_or_default()
        };
        let mut items = Vec::new();
        let row = |d: Destination, label: String, icon, context| {
            destination_item(
                active.clone(),
                account_name(&active),
                SwitchTarget::Go(d),
                label,
                icon,
                context,
                "",
            )
        };
        if let Some(session) = w.session(&active) {
            let s = session.read(cx);
            for view in SidebarView::ALL {
                let held = view == SidebarView::Scheduled && s.scheduled_entry().is_some();
                if view.available(&s.state().caps) || held {
                    let label = view.label(&l).to_string();
                    items.push(row(Destination::Screen(view), label, view.icon(), None));
                }
            }
        }
        items.push(row(
            Destination::AdvancedSearch,
            t!(l, "switcher-advanced-search").into_owned(),
            IconName::Search,
            None,
        ));
        let settings: SharedString = t!(l, "switcher-settings").into_owned().into();
        for page in Page::ALL {
            let name = page.label(&l);
            items.push(row(
                Destination::SettingsPage(page.id()),
                name.clone(),
                page.icon(),
                Some(settings.clone()),
            ));
            let context: SharedString = format!("{settings} \u{b7} {name}").into();
            for &key in page.sections() {
                if Page::section_available(key) {
                    items.push(row(
                        Destination::SettingsSection(page.id(), key),
                        Page::section_label(key, &l),
                        page.icon(),
                        Some(context.clone()),
                    ));
                }
            }
        }
        for action in self.app_shortcut_items(cx) {
            items.push(row(
                Destination::Shortcut(action.name.to_string().into()),
                action.title.to_string(),
                IconName::Plug,
                None,
            ));
        }
        if let Some(handle) = cx.try_global::<crate::plugins::ui::PluginUiHandle>() {
            for (view, title) in handle.0.read(cx).open_panels(cx) {
                items.push(row(
                    Destination::Panel(view.into()),
                    title.to_string(),
                    IconName::Plug,
                    None,
                ));
            }
        }
        let switch: SharedString = t!(l, "switcher-workspace-switch").into_owned().into();
        for a in w.accounts().iter().filter(|a| a.key != active) {
            items.push(destination_item(
                a.key.clone(),
                SharedString::default(),
                SwitchTarget::Go(Destination::Workspace),
                a.name.to_string(),
                IconName::Layers,
                Some(switch.clone()),
                "",
            ));
        }
        let recent: HashSet<(WorkspaceKey, MessageId)> = self
            .nav
            .recent()
            .into_iter()
            .filter_map(|(ws, target)| match target {
                SwitchTarget::Thread(root) => Some((ws, root)),
                _ => None,
            })
            .collect();
        for a in w.accounts() {
            let Some(session) = w.session(&a.key) else {
                continue;
            };
            let s: &WorkspaceSession = session.read(cx);
            let state = s.state();
            let parser = CollectionsSource::content(s);
            let text = |m: &Message| {
                components::message_row::preview_text(&*parser, m, &state.user_groups)
            };
            let place = |id: &MessageId| {
                state.conversations.get(&id.conversation).map(|c| {
                    components::media_viewer::place_label(
                        &c.kind,
                        &components::sidebar::conversation_label(
                            state,
                            &components::MemberIndex::default(),
                            c,
                            &l,
                        ),
                    )
                })
            };
            for saved in state.saved.iter().flat_map(|p| p.items.iter()) {
                let Some(m) = CollectionsSource::referenced(s, &saved.message) else {
                    continue;
                };
                let full = text(m);
                let mut words = full.split_whitespace();
                let mut label = words
                    .by_ref()
                    .take(SAVED_WORDS)
                    .collect::<Vec<_>>()
                    .join(" ");
                if label.is_empty() {
                    continue;
                }
                if words.next().is_some() {
                    label.push('\u{2026}');
                }
                items.push(destination_item(
                    a.key.clone(),
                    account_name(&a.key),
                    SwitchTarget::Go(Destination::Saved(saved.message.clone())),
                    label,
                    IconName::Bookmark,
                    place(&saved.message).map(|p| p.to_string().into()),
                    &full,
                ));
            }
            let roots = state.threads.values().filter_map(|t| t.root.as_ref());
            let replied = state
                .windows
                .values()
                .flat_map(|w| w.messages().iter())
                .filter(|m| m.reply_count > 0);
            let mut seen = HashSet::new();
            for m in roots
                .chain(replied)
                .filter(|m| !recent.contains(&(a.key.clone(), m.id.clone())))
                .filter(|m| seen.insert(m.id.clone()))
                .take(MAX_THREADS)
            {
                let Some(place) = place(&m.id) else {
                    continue;
                };
                let full = text(m);
                let mut item = thread_item(
                    a.key.clone(),
                    account_name(&a.key),
                    m.id.clone(),
                    place.as_ref(),
                    Some(&full),
                    &l,
                );
                item.kind = SwitchKind::Icon(IconName::Threads);
                item.keywords = full.to_lowercase().into();
                items.push(item);
            }
        }
        items
    }

    /// Goes where a destination row of workspace `ws` leads.
    pub(super) fn go_to_destination(
        &mut self,
        ws: WorkspaceKey,
        to: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(to, Destination::Search(_)) {
            self.nav
                .opened_destination(ws.clone(), SwitchTarget::Go(to.clone()));
        }
        match to {
            Destination::SettingsPage(id) | Destination::SettingsSection(id, _) => {
                // The window has no scroll handle: a section opens its page.
                if let Some(page) = Page::ALL.into_iter().find(|p| p.id() == id) {
                    crate::app_state::open_settings_page(cx, page);
                }
            }
            Destination::AdvancedSearch => self.in_workspace(ws, window, cx, |this, window, cx| {
                this.open_search(window, cx)
            }),
            Destination::Search(query) => {
                self.open_search(window, cx);
                if let Some(panel) = self.search_panel().cloned() {
                    panel.update(cx, |p, cx| p.set_query(&*query, cx));
                }
            }
            Destination::Shortcut(name) => {
                self.run_app_shortcut(&name, cx);
            }
            Destination::Panel(view) => {
                let view = view.to_string();
                let docked = self.ready.as_ref().is_some_and(|r| {
                    matches!(&r.right, Some(RightPanel::Plugin(p)) if p.panel.read(cx).view_id() == &view)
                });
                if !docked {
                    self.pop_out_plugin(&view, cx);
                }
            }
            Destination::Screen(screen) => self.in_workspace(ws, window, cx, move |this, _, cx| {
                if let Some(ready) = this.ready.as_ref() {
                    ready.session.update(cx, |s, cx| screen.open(s, cx));
                }
            }),
            Destination::Saved(id) => self.in_workspace(ws, window, cx, move |this, _, cx| {
                this.open_hit(id, cx);
            }),
            Destination::Workspace => self.in_workspace(ws, window, cx, |_, _, _| {}),
        }
    }

    /// Runs `then` with `ws` shown: at once when it is, else once the switch
    /// has settled.
    fn in_workspace(
        &mut self,
        ws: WorkspaceKey,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.workspaces.read(cx).shown_in(self.window_id) == Some(&ws) {
            then(self, window, cx);
        } else {
            self.show_here(&ws, cx);
            cx.defer_in(window, then);
        }
    }
}
