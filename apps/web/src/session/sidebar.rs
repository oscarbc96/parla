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
            true,
            &BTreeSet::new(),
        )
    }

    fn open(&mut self, id: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WebSession::open(s, id, cx));
    }

    fn workspace_name(&self, _cx: &App) -> Option<SharedString> {
        let n = self.state.name.as_ref();
        (!n.is_empty()).then(|| SharedString::from(n.to_owned()))
    }

    fn connection(&self, _cx: &App) -> Option<domain::Connection> {
        Some(self.state.connection)
    }
}
