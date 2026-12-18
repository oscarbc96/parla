#if DEBUG
    import Foundation
    import ParlaKit

    /// A fixed fake session for screenshots (`-ParlaStartRoute sidebar`): a
    /// static sidebar with every row variant. Titles and "show more" come from
    /// the core's catalog like the real ones. Debug builds only.
    final class SidebarFixture: SessionProtocol, @unchecked Sendable {
        private let strings: Strings
        private(set) var ended = 0

        init(strings: Strings) { self.strings = strings }

        @MainActor
        static func model(strings: Strings) -> SessionModel {
            let fixture = SidebarFixture(strings: strings)
            return SessionModel(
                title: "Northwind",
                open: { listener in
                    listener.onReady()
                    return fixture
                }, failureText: { "\($0)" })
        }

        func key() -> String { "fixture/north" }
        func firstSync() -> FirstSyncView {
            FirstSyncView(
                title: "Northwind", body: "", percent: 100, percentText: "100%", steps: [], done: true,
                failedText: nil)
        }
        func select(request: SidebarRequest, id: String) -> SidebarRequest {
            // The core's rule, in miniature: opening what is shown changes nothing; an
            // unread row stays pinned in "Unreads" while it is open.
            guard request.selected != id else { return request }
            var next = request
            next.selected = id
            next.pinned = ["general", "ada"].contains(id) ? id : nil
            return next
        }
        func retry() {}
        func pause() {}
        func resume() {}
        func end() { ended += 1 }

        private func row(
            _ id: String, _ label: String, _ kind: SidebarKind, key: String? = nil, unread: Bool = false,
            mentions: Int32 = 0, muted: Bool = false, presence: SidebarPresence? = nil,
            liveCall: Int32? = nil, external: Bool = false, status: SidebarStatus? = nil
        ) -> SidebarRowView {
            SidebarRowView(
                key: key ?? id, id: id, label: label, kind: kind, unread: unread, mentions: mentions, muted: muted,
                level: .default, presence: presence, members: 0, liveCall: liveCall,
                external: external, peer: nil, status: status,
                accessibilityLabel: [label, unread ? "unread" : nil, muted ? "muted" : nil]
                    .compactMap { $0 }.joined(separator: ", "))
        }

        func sidebar(request: SidebarRequest) -> SidebarView {
            let rows = (
                unread: [
                    row("general", "general", .channel, key: "unreads/general", unread: true, mentions: 3),
                    row(
                        "ada", "Ada Lovelace", .direct, unread: true, presence: .active,
                        status: SidebarStatus(
                            glyph: "\u{1F3A7}", text: "Heads down", label: "Heads down", expires: nil)),
                ],
                channels: [
                    row("general", "general", .channel, key: "channels/general", unread: true, mentions: 3),
                    row("design", "design", .channel, liveCall: 4),
                    row("partners", "partners", .channel, external: true),
                    row("random", "random", .channel, muted: true),
                    row("leads", "leads", .privateChannel),
                ],
                dms: [
                    row("grace", "Grace Hopper", .direct, presence: .away),
                    row("trio", "Ada, Grace, Linus", .group),
                ] + (request.dmsExpanded ? [row("linus", "Linus Torvalds", .direct)] : [])
            )
            let collapsed = request.collapsed.contains(.starred)
            return SidebarView(sections: [
                SidebarSectionView(
                    key: .unreads, title: strings("sidebar-unreads"), collapsed: false,
                    collapsible: false, rows: rows.unread, more: nil),
                SidebarSectionView(
                    key: .starred, title: strings("sidebar-starred"), collapsed: collapsed,
                    collapsible: true, rows: collapsed ? [] : [row("star", "roadmap", .channel)],
                    more: nil),
                SidebarSectionView(
                    key: .channels, title: strings("sidebar-channels"), collapsed: false,
                    collapsible: true, rows: rows.channels, more: nil),
                SidebarSectionView(
                    key: .directMessages, title: strings("sidebar-direct-messages"),
                    collapsed: false, collapsible: true, rows: rows.dms,
                    more: SidebarShowMore(
                        hidden: request.dmsExpanded ? 0 : 3, expanded: request.dmsExpanded,
                        label: request.dmsExpanded
                            ? strings("sidebar-show-fewer")
                            : strings("sidebar-show-more", ["count": "3"]))),
            ])
        }
    }
#endif
