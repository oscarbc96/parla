//! A scrolled sidebar list stays under its pinned rows (PAR-127): the rows
//! scrolled past the top of the list are clipped at the list's edge and never
//! drawn over People or Files, and a hairline under the pinned rows marks that
//! edge, so a half-cut row does not read as tucked under Files.

use crate::common;

use std::collections::HashSet;
use std::sync::Arc;

use components::{Sidebar, SidebarRow, SidebarSource, build_rows};
use domain::{Conversation, ConversationId, ConversationKind, ProviderExt, WorkspaceState};
use gpui::{
    App, AppContext as _, Background, Bounds, Modifiers, ScrollDelta, ScrollEvent, ScrollSource,
    TestAppContext, TouchPhase, point, px,
};
use settings::{SidebarSettings, WorkspaceKey};
use themes::{ActiveTheme as _, parla_tokens};

struct Src {
    rows: Vec<SidebarRow>,
}

impl SidebarSource for Src {
    fn rows(&self, _cx: &App) -> Vec<SidebarRow> {
        self.rows.clone()
    }
    fn open(&mut self, _id: ConversationId, _cx: &mut App) {}
    fn toggle_direct_messages(&mut self, _cx: &mut App) {}
    fn people_entry(&self) -> bool {
        true
    }
    fn files_entry(&self) -> bool {
        true
    }
}

fn conv(i: usize) -> Conversation {
    Conversation {
        id: ConversationId(Arc::from(format!("C{i:05}"))),
        kind: ConversationKind::Channel,
        name: Arc::from(format!("chan{i:05}")),
        peer: None,
        is_member: true,
        is_archived: false,
        is_open: true,
        is_muted: false,
        last_read: None,
        latest: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
        participants: Arc::from([]),
        member_ids: Arc::from([]),
        topic: Default::default(),
        member_count: None,
        purpose: Default::default(),
        ext: ProviderExt::none(),
        external: false,
    }
}

/// Where a quad shows: its bounds cut by its content mask, in logical pixels.
fn shown(q: &gpui::Quad, scale: f32) -> Bounds<gpui::Pixels> {
    let b = q.bounds.intersect(&q.content_mask.bounds);
    Bounds {
        origin: point(px(b.origin.x.0 / scale), px(b.origin.y.0 / scale)),
        size: gpui::size(px(b.size.width.0 / scale), px(b.size.height.0 / scale)),
    }
}

/// A sidebar of 200 channels with People and Files pinned, C00010 selected.
fn open(cx: &mut TestAppContext) -> &mut gpui::VisualTestContext {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    for c in (0..200).map(conv) {
        s.conversations.insert(c.id.clone(), c);
    }
    // The selected row (its ground is `sidebar_active`) opens at the list's
    // top; the scrolls below move it up under the pinned rows.
    let selected = ConversationId(Arc::from("C00010"));
    let rows = build_rows(
        &s,
        Some(&selected),
        &SidebarSettings::default(),
        &HashSet::new(),
        &common::en(),
    );
    let src = cx.new(|_| Src { rows });
    let (_view, vcx) = cx.add_window_view(move |_w, cx| Sidebar::new(src, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx
}

#[gpui::test]
fn the_pinned_rows_end_in_a_hairline_above_the_list(cx: &mut TestAppContext) {
    let vcx = open(cx);
    let pinned = vcx
        .debug_bounds("sidebar-pinned")
        .expect("pinned rows painted");
    let files = vcx.debug_bounds("sidebar-files").expect("Files painted");
    assert!(
        pinned.bottom() >= files.bottom(),
        "Files {files:?} sits in {pinned:?}"
    );
    // The list starts below the pinned block, which ends in a padding and a
    // one-pixel `sidebar_border` hairline: a row cut at the list's top edge
    // no longer butts against Files (the colour is checked by the
    // `sidebar_pinned_scrolled` visual baseline).
    let list = vcx.debug_bounds("sidebar-list").expect("list painted");
    assert!(
        list.top() >= pinned.bottom(),
        "the list {list:?} starts inside the pinned rows {pinned:?}"
    );
    let gap = list.top() - files.bottom();
    assert!(
        gap >= themes::metrics::SPACE_3 + px(1.0),
        "only {gap:?} between Files {files:?} and the list {list:?}"
    );
}

#[gpui::test]
fn scrolled_rows_never_draw_over_the_pinned_rows(cx: &mut TestAppContext) {
    let vcx = open(cx);
    let active = vcx.update(|_, cx| Background::from(parla_tokens(cx.theme()).sidebar_active));
    let files = vcx.debug_bounds("sidebar-files").expect("Files painted");
    let people = vcx.debug_bounds("sidebar-people").expect("People painted");
    let under = Bounds::from_corners(
        point(files.left(), files.bottom() - px(200.0)),
        point(files.right(), files.bottom() + px(200.0)),
    );
    for step in 0..12 {
        vcx.simulate_event(ScrollEvent {
            position: point(files.center().x, files.bottom() + px(120.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-6.0))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
        let selected_quads: Vec<_> = quads
            .iter()
            .filter(|q| q.background == active)
            .map(|q| shown(q, scale))
            .filter(|b| b.size.height > px(0.0) && b.intersects(&under))
            .collect();
        for b in &selected_quads {
            assert!(
                !b.intersects(&files) && !b.intersects(&people),
                "step {step}: the selected row {b:?} draws over Files {files:?} or People {people:?}"
            );
        }
    }
}
