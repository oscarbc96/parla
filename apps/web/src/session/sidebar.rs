//! What the sidebar reads.

use super::*;

impl SidebarSource for WebSession {
    fn synced(&self) -> bool {
        self.synced
    }

    fn rows(&self, cx: &App) -> Vec<SidebarRow> {
        build_rows_sections(
            &self.state,
            &MemberIndex::build(&self.state),
            self.selected.as_ref(),
            None,
            &self.sidebar,
            &HashSet::new(),
            &i18n::gpui::localizer(cx),
            self.dms_expanded,
            &self.collapsed,
        )
    }

    fn open(&mut self, id: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WebSession::open(s, id, cx));
    }

    fn toggle_direct_messages(&mut self, cx: &mut App) {
        self.defer_to(cx, |s, cx| {
            s.dms_expanded = !s.dms_expanded;
            cx.notify();
        });
    }

    fn toggle_section(&mut self, section: SidebarSection, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.fold_section(section, cx));
    }

    /// The browser app has no workspace menu yet: the name is a heading.
    fn workspace_menu(&self) -> bool {
        false
    }

    /// Nor a menu on a conversation row.
    fn row_menu(&self) -> bool {
        false
    }

    fn workspace_name(&self, _cx: &App) -> Option<SharedString> {
        let n = self.state.name.as_ref();
        (!n.is_empty()).then(|| SharedString::from(n.to_owned()))
    }

    fn connection(&self, _cx: &App) -> Option<domain::Connection> {
        Some(self.state.connection)
    }
}
