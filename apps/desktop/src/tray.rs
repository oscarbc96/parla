//! The menu-bar (tray) icon: Parla's own template glyph, a dot and the mention
//! count when something needs you, and a menu with one entry per workspace.
//! The model is platform neutral; macOS and Windows draw it with `tray-icon`,
//! Linux hands it to the desktop's status notifier host (`sni` below).
//!
//! Event driven, like the dock badge: a change of any workspace (a conversation
//! list, a pause, an expired session, a workspace added or activated) asks for
//! a rebuild with [`Tray::request`]. Requests coalesce into one rebuild a frame
//! later through a one-shot timer, so a burst of messages rebuilds once and an
//! idle app has no timer at all. The real status item is created on
//! the main thread after GPUI starts; creating it earlier fails.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use components::NotifyControls as _;
use gpui::{App, Global, QuitMode, SharedString, Window};
use jiff::tz::TimeZone;
use settings::{SettingsStore, WorkspaceKey};

use crate::workspaces::WorkspacesHandle;

/// One frame at 60 Hz: how long requests are held to coalesce.
const FRAME: Duration = Duration::from_millis(16);

/// One line of the tray menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayEntry {
    /// Unread conversations and mentions over every workspace; a title, not a
    /// command.
    Header {
        unread: u32,
        mentions: u32,
    },
    /// `index` is the position in [`TrayView::keys`]; `unread` counts its
    /// unread conversations (the right-hand count).
    Workspace {
        name: SharedString,
        mentions: u32,
        unread: u32,
        expired: bool,
        index: usize,
    },
    /// A submenu of [`TrayView::pause_items`].
    PauseNotifications,
    Resume,
    SetStatus,
    Settings,
    Open,
    Quit,
    Separator,
}

/// What a click on a menu entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Workspace(usize),
    /// Pause the active workspace's notifications for this many minutes.
    PauseMinutes(u32),
    /// Until tomorrow morning, counted from the click.
    PauseTomorrow,
    /// Opens the pause menu of the window, which has the duration field.
    PauseCustom,
    Resume,
    SetStatus,
    Settings,
    Open,
    Quit,
}

/// The menu-bar glyphs: black-on-transparent PNGs drawn at 2x. The status item
/// scales an image taller than 22 pt down to 22 pt, so they are 44 px canvases
/// with the bubble inside padding (about 16 pt), the weight of the system's own
/// items. They are set as template images (`with_icon_templated`: only the
/// alpha is drawn, tinted for light and dark menu bars). Regenerate with `mise run assets:tray`.
const GLYPH_PLAIN: &[u8] = include_bytes!("../../../assets/icons/tray/tray.png");
const GLYPH_DOT: &[u8] = include_bytes!("../../../assets/icons/tray/tray-dot.png");

/// The glyph PNG for `badge` unread mentions (a dot while there are some).
pub fn glyph_png(badge: u32) -> &'static [u8] {
    if badge > 0 { GLYPH_DOT } else { GLYPH_PLAIN }
}

/// One workspace of the tray menu: name, mentions, unread conversations and
/// whether its session expired.
pub type TrayWorkspace = (SharedString, u32, u32, bool);

/// The menu for `ws` with `unread` unread conversations over all of them, in
/// order: the header, the workspaces, pause and status, then Open, Settings
/// and Quit at the foot (board SystemSurfaces). Pure.
pub fn tray_menu_model(ws: &[TrayWorkspace], unread: u32, paused: bool) -> Vec<TrayEntry> {
    let mut out = Vec::new();
    if !ws.is_empty() {
        out.push(TrayEntry::Header {
            unread,
            mentions: ws.iter().map(|w| w.1).sum(),
        });
        out.push(TrayEntry::Separator);
    }
    out.extend(
        ws.iter()
            .enumerate()
            .map(
                |(index, (name, mentions, unread, expired))| TrayEntry::Workspace {
                    name: name.clone(),
                    mentions: *mentions,
                    unread: *unread,
                    expired: *expired,
                    index,
                },
            ),
    );
    if !ws.is_empty() {
        out.push(TrayEntry::Separator);
        out.push(if paused {
            TrayEntry::Resume
        } else {
            TrayEntry::PauseNotifications
        });
        out.push(TrayEntry::SetStatus);
        out.push(TrayEntry::Separator);
    }
    out.push(TrayEntry::Open);
    out.push(TrayEntry::Settings);
    out.push(TrayEntry::Quit);
    out
}

/// A key equivalent of the tray menu: Command (Control off macOS) plus a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayKey {
    /// ⌘O: Open.
    O,
    /// ⌘,: Settings.
    Comma,
    /// ⌘Q: Quit.
    Q,
}

/// The key equivalent shown beside an entry (board SystemSurfaces: ⌘O, ⌘, and
/// ⌘Q). The Windows notification-area menu shows none, as on the board.
pub fn key_of(entry: &TrayEntry, windows: bool) -> Option<TrayKey> {
    if windows {
        return None;
    }
    match entry {
        TrayEntry::Open => Some(TrayKey::O),
        TrayEntry::Settings => Some(TrayKey::Comma),
        TrayEntry::Quit => Some(TrayKey::Q),
        _ => None,
    }
}

/// The text of a workspace row with unread conversations: the name, then the
/// count in the menu's right-hand column. Windows menus right-align what
/// follows a tab; macOS draws the tab as a gap. No count when nothing is unread.
pub fn workspace_label(name: &str, unread: u32) -> String {
    if unread == 0 {
        name.to_string()
    } else {
        format!("{name}\t{unread}")
    }
}

/// Side of a workspace swatch image in pixels: 16 pt at 2x plus a 1 pt clear
/// margin, so the status menu (which scales images to 18 pt) draws a 16 pt
/// square.
pub const SWATCH_CANVAS: u32 = 36;
const SWATCH_INSET: u32 = 2;
/// Corner radius of the swatch in canvas pixels (4 pt at 2x).
const SWATCH_RADIUS: f32 = 8.0;

/// The workspace colour square of a tray row (board SystemSurfaces: a 16px
/// rounded swatch before the name), as straight RGBA of a
/// [`SWATCH_CANVAS`]-square image. Pure.
pub fn swatch_rgba(rgba: [u8; 4]) -> Vec<u8> {
    let side = SWATCH_CANVAS;
    let (lo, hi) = (SWATCH_INSET as f32, (side - SWATCH_INSET) as f32);
    let mut out = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            // Distance from the pixel centre to the rounded square: inside the
            // straight edges it is 0, in a corner it is the distance past the arc.
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let cx = px.clamp(lo + SWATCH_RADIUS, hi - SWATCH_RADIUS);
            let cy = py.clamp(lo + SWATCH_RADIUS, hi - SWATCH_RADIUS);
            let inside = px >= lo && px <= hi && py >= lo && py <= hi;
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - SWATCH_RADIUS;
            // One pixel of antialiasing along the arc.
            let cover = if inside {
                (0.5 - d).clamp(0.0, 1.0)
            } else {
                0.0
            };
            out.extend_from_slice(&[
                rgba[0],
                rgba[1],
                rgba[2],
                (f32::from(rgba[3]) * cover).round() as u8,
            ]);
        }
    }
    out
}

/// The menu item id of an entry, the inverse of [`action_for_id`].
pub fn id_of(entry: &TrayEntry) -> Option<String> {
    Some(match entry {
        TrayEntry::Workspace { index, .. } => format!("ws:{index}"),
        TrayEntry::Header { .. } => "header".into(),
        TrayEntry::PauseNotifications => "pause".into(),
        TrayEntry::Resume => "resume".into(),
        TrayEntry::SetStatus => "status".into(),
        TrayEntry::Settings => "settings".into(),
        TrayEntry::Open => "open".into(),
        TrayEntry::Quit => "quit".into(),
        TrayEntry::Separator => return None,
    })
}

pub fn action_for_id(id: &str) -> Option<TrayAction> {
    match id {
        "resume" => Some(TrayAction::Resume),
        "status" => Some(TrayAction::SetStatus),
        "settings" => Some(TrayAction::Settings),
        "pause:tomorrow" => Some(TrayAction::PauseTomorrow),
        "pause:custom" => Some(TrayAction::PauseCustom),
        "open" => Some(TrayAction::Open),
        "quit" => Some(TrayAction::Quit),
        _ => {
            if let Some(minutes) = id.strip_prefix("pause:") {
                return minutes.parse().ok().map(TrayAction::PauseMinutes);
            }
            id.strip_prefix("ws:")?
                .parse()
                .ok()
                .map(TrayAction::Workspace)
        }
    }
}

/// One node of a menu the host draws from data (the D-Bus menu of a Linux
/// status notifier), made from the same model as the menu bar's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuNode {
    /// `id` maps back through [`action_for_id`]; a disabled item only reports.
    Item {
        id: String,
        label: String,
        enabled: bool,
    },
    Submenu {
        label: String,
        children: Vec<MenuNode>,
    },
    Separator,
}

/// A label as a D-Bus menu draws it: `_` marks a mnemonic, so a literal one is
/// doubled, and the host has no right-hand column, so the tab before a count
/// becomes a gap. Pure.
pub fn dbusmenu_label(text: &str) -> String {
    text.replace('_', "__").replace('\t', "   ")
}

/// The host-drawn menu of `view`: the entries in order, the pause choices as a
/// submenu, the header disabled. No key equivalents and no swatches (the
/// board's status notifier menu shows neither). Pure.
pub fn menu_nodes(view: &TrayView) -> Vec<MenuNode> {
    view.entries
        .iter()
        .zip(&view.labels)
        .map(|(entry, label)| match (entry, id_of(entry)) {
            (TrayEntry::PauseNotifications, _) => MenuNode::Submenu {
                label: dbusmenu_label(label),
                children: view
                    .pause_items
                    .iter()
                    .map(|(id, text)| MenuNode::Item {
                        id: id.clone(),
                        label: dbusmenu_label(text),
                        enabled: true,
                    })
                    .collect(),
            },
            (_, Some(id)) => MenuNode::Item {
                id,
                label: dbusmenu_label(label),
                enabled: !matches!(entry, TrayEntry::Header { .. }),
            },
            (_, None) => MenuNode::Separator,
        })
        .collect()
}

/// Straight RGBA pixels as ARGB32 in network byte order, the status notifier
/// icon format. Pure.
pub fn argb32(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, a]| [a, r, g, b])
        .collect()
}

/// `px` (straight RGBA) with `c` laid over it at `cover` (0 to 1). Pure.
fn blend(px: &mut [u8], c: [u8; 4], cover: f32) {
    let cover = cover * f32::from(c[3]) / 255.0;
    if cover <= 0.0 {
        return;
    }
    for i in 0..3 {
        px[i] = (f32::from(c[i]) * cover + f32::from(px[i]) * (1.0 - cover)).round() as u8;
    }
    px[3] = (255.0 * cover + f32::from(px[3]) * (1.0 - cover)).round() as u8;
}

/// `rgba`, a `side`-square icon, with the unread dot in `dot` drawn over its
/// top-right quarter (a quarter of the side across, antialiased). Pure.
pub fn icon_with_dot(rgba: &[u8], side: u32, dot: [u8; 4]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    let s = side as f32;
    let (cx, cy, r) = (s * 0.75, s * 0.25, s * 0.2);
    for y in 0..side {
        for x in 0..side {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let i = ((y * side + x) * 4) as usize;
            if let Some(px) = out.get_mut(i..i + 4) {
                blend(px, dot, (r + 0.5 - d).clamp(0.0, 1.0));
            }
        }
    }
    out
}

/// The themed icon the Linux packages install (`hicolor/<size>/apps/parla.png`):
/// the binary's name, which the desktop entry's `Icon` also names.
pub const LINUX_ICON_NAME: &str = "parla";

/// The icon name the Linux status notifier reports with `badge` mentions: the
/// packaged themed icon while nothing needs you (the panel draws it at its own
/// size), none with mentions so the host draws the pixmaps that carry the dot.
/// A host that cannot find the name (a build run from source) draws the
/// pixmaps too. Pure.
pub fn sni_icon_name(badge: u32) -> &'static str {
    if badge > 0 { "" } else { LINUX_ICON_NAME }
}

/// The text of the Windows tray badge: the count, `99+` above 99 (as the rail
/// badge), nothing at 0. Pure.
pub fn badge_text(count: u32) -> String {
    match count {
        0 => String::new(),
        1..=99 => count.to_string(),
        _ => format!("{}+", 99),
    }
}

/// A 3 by 5 pixel font for the badge: one row per byte, the left pixel in bit 2.
fn badge_glyph(c: char) -> Option<[u8; 5]> {
    Some(match c {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
        _ => return None,
    })
}

/// `rgba`, a `side`-square icon, with the numeric badge of `count` at its top
/// right (board PlatformChrome, the Windows notification area: "12" in a pill
/// over the icon): a pill in `bg` (antialiased) with the digits in `fg`, drawn
/// on a pixel grid of `side / 16` so they stay crisp at the 16 px shell size
/// and its 2x. Unchanged at 0. Pure.
pub fn icon_with_count(rgba: &[u8], side: u32, count: u32, bg: [u8; 4], fg: [u8; 4]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    let glyphs: Vec<[u8; 5]> = badge_text(count).chars().filter_map(badge_glyph).collect();
    let n = glyphs.len() as u32;
    if n == 0 || side == 0 {
        return out;
    }
    let s = (side / 16).max(1);
    let text_w = n * 3 * s + (n - 1) * s;
    let h = (7 * s).min(side);
    let w = (text_w + 4 * s).max(h).min(side);
    let x0 = side - w;
    let r = h as f32 / 2.0;
    let mut paint = |x: u32, y: u32, c: [u8; 4], cover: f32| {
        let i = ((y * side + x) * 4) as usize;
        if let Some(px) = out.get_mut(i..i + 4) {
            blend(px, c, cover);
        }
    };
    for y in 0..h {
        for x in x0..side {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let cx = px.clamp(x0 as f32 + r, side as f32 - r);
            let d = ((px - cx).powi(2) + (py - r).powi(2)).sqrt();
            paint(x, y, bg, (r + 0.5 - d).clamp(0.0, 1.0));
        }
    }
    let (tx, ty) = (
        x0 + (w.saturating_sub(text_w)) / 2,
        (h.saturating_sub(5 * s)) / 2,
    );
    for (i, rows) in glyphs.iter().enumerate() {
        let gx = tx + i as u32 * 4 * s;
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..3u32 {
                if bits & (0b100 >> col) == 0 {
                    continue;
                }
                for dy in 0..s {
                    for dx in 0..s {
                        let (x, y) = (gx + col * s + dx, ty + row as u32 * s + dy);
                        if x < side && y < side {
                            paint(x, y, fg, 1.0);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Everything the status item shows, already localized.
#[derive(Clone, Debug, PartialEq)]
pub struct TrayView {
    pub entries: Vec<TrayEntry>,
    /// Text of each entry, parallel to `entries` (empty for separators).
    pub labels: Vec<String>,
    /// The pause submenu: the menu item id and the text of each choice.
    pub pause_items: Vec<(String, String)>,
    /// Workspace of each `TrayEntry::Workspace::index`.
    pub keys: Vec<WorkspaceKey>,
    /// Colour of each workspace's swatch (RGBA), parallel to `keys`: the fill
    /// of its rail badge.
    pub swatches: Vec<[u8; 4]>,
    /// Colour of the unread dot (RGBA), where the icon draws it itself: the
    /// theme's mention badge.
    pub dot: [u8; 4],
    /// Colour of the count on the Windows badge (RGBA): the mention badge's text.
    pub dot_text: [u8; 4],
    /// Mentions over all workspaces: the dot shows above 0, the title is it.
    pub badge: u32,
    pub tooltip: String,
}

/// Where the model goes: the real status item, or a recorder in tests.
pub trait TrayPort {
    fn show(&self, view: &TrayView, cx: &mut App);
    /// Takes the icon away (the setting was turned off).
    fn remove(&self);
    /// Hides the app (closing the window while the icon is on).
    fn hide_app(&self, cx: &mut App) {
        cx.hide();
    }
    /// Shows or hides the Dock icon (the `dock_icon` setting).
    fn set_dock(&self, visible: bool) {
        crate::platform::set_dock_visible(visible);
    }
    /// False when the status item could not be created: closing the window
    /// then closes it, so the app is never left without a way back.
    fn is_available(&self) -> bool {
        true
    }
}

struct Inner {
    port: Rc<dyn TrayPort>,
    dirty: Cell<bool>,
    rebuilds: Cell<usize>,
    last: RefCell<Option<TrayView>>,
    /// The app is hidden because the window was closed with the icon on.
    hidden: Cell<bool>,
    /// Dock icon state last applied. Starts `true`: a headless start hides the
    /// icon directly (`platform::set_dock_visible(false)`), and the `dock_pending`
    /// flag in `main.rs` restores it when the first window shows.
    dock: Cell<bool>,
}

/// The tray's global; a cheap handle.
#[derive(Clone)]
pub struct Tray(Rc<Inner>);

impl Global for Tray {}

/// GPUI's quit behaviour for the setting: with the icon the app keeps running
/// without windows; without it the last window closing quits.
pub fn quit_mode_for(tray: bool) -> QuitMode {
    if tray {
        QuitMode::Explicit
    } else {
        QuitMode::LastWindowClosed
    }
}

/// Whether the Dock icon shows with a window open, for the current settings
/// (a launch that hid it brings it back through this).
pub fn dock_for_window(cx: &App) -> bool {
    let setting = cx
        .try_global::<SettingsStore>()
        .map(|s| s.current().dock_icon)
        .unwrap_or_default();
    crate::platform::dock_visible(Tray::usable(cx), setting, true)
}

fn enabled(cx: &App) -> bool {
    cx.try_global::<SettingsStore>()
        .is_none_or(|s| s.current().tray)
}

impl Tray {
    pub fn new(port: Rc<dyn TrayPort>) -> Self {
        Self(Rc::new(Inner {
            port,
            dirty: Cell::new(false),
            rebuilds: Cell::new(0),
            last: RefCell::new(None),
            hidden: Cell::new(false),
            dock: Cell::new(true),
        }))
    }

    /// Makes this the app's tray, applies the quit mode and shows the icon.
    pub fn install(self, cx: &mut App) {
        cx.set_global(self);
        Self::settings_changed(cx);
    }

    /// Models built so far (tests check that bursts coalesce).
    pub fn rebuilds(&self) -> usize {
        self.0.rebuilds.get()
    }

    /// The `tray` setting may have changed: quit mode, icon on or off.
    pub fn settings_changed(cx: &mut App) {
        if cx.try_global::<Tray>().is_none() {
            return;
        }
        let usable = enabled(cx)
            && cx
                .try_global::<Tray>()
                .is_none_or(|t| t.0.port.is_available());
        cx.set_quit_mode(quit_mode_for(usable));
        Self::sync_dock(cx);
        Self::request(cx);
    }

    /// The window was hidden or is about to show: the Dock icon follows the
    /// `dock_icon` setting. Call it before activating, so the app regains
    /// focus after the activation policy switches back to a regular app.
    pub fn set_window_hidden(hidden: bool, cx: &mut App) {
        let Some(this) = cx.try_global::<Tray>().cloned() else {
            return;
        };
        this.0.hidden.set(hidden);
        Self::sync_dock(cx);
    }

    /// The setting is on and the status item is, as far as is known, there:
    /// the app can be reached through it. A status item that could not be
    /// created only shows when the first model is shown, so this turns false
    /// then (see `rebuild`), not before.
    fn usable(cx: &App) -> bool {
        cx.try_global::<Tray>()
            .is_some_and(|t| enabled(cx) && t.0.port.is_available())
    }

    fn sync_dock(cx: &mut App) {
        let Some(this) = cx.try_global::<Tray>().cloned() else {
            return;
        };
        let setting = cx
            .try_global::<SettingsStore>()
            .map(|s| s.current().dock_icon)
            .unwrap_or_default();
        let want = crate::platform::dock_visible(Self::usable(cx), setting, !this.0.hidden.get());
        if this.0.dock.replace(want) != want {
            this.0.port.set_dock(want);
        }
    }

    /// Something the menu shows may have changed. Cheap: the first call arms
    /// one frame-long timer, the others only see the flag.
    pub fn request(cx: &mut App) {
        let Some(this) = cx.try_global::<Tray>().cloned() else {
            return;
        };
        if this.0.dirty.replace(true) {
            return;
        }
        cx.spawn(async move |cx| {
            cx.background_executor().timer(FRAME).await;
            cx.update(|cx| this.rebuild(cx));
        })
        .detach();
    }

    fn rebuild(&self, cx: &mut App) {
        self.0.dirty.set(false);
        self.0.rebuilds.set(self.0.rebuilds.get() + 1);
        if !enabled(cx) {
            if self.0.last.take().is_some() {
                self.0.port.remove();
            }
            return;
        }
        let view = build_view(cx);
        if self.0.last.borrow().as_ref() == Some(&view) {
            return;
        }
        self.0.port.show(&view, cx);
        *self.0.last.borrow_mut() = Some(view);
        // The port may just have found it cannot show the icon: the Dock icon
        // and the quit mode follow, or `dock_icon: never` would leave the app
        // with no Dock icon and no tray.
        cx.set_quit_mode(quit_mode_for(Self::usable(cx)));
        Self::sync_dock(cx);
    }

    /// Closing the window hides the app while the icon can bring it back;
    /// otherwise the window closes as usual. Before any sign-in it quits
    /// ([`crate::menus::close_plan`]).
    pub fn guard_window(window: &mut Window, cx: &App) {
        window.on_window_should_close(cx, |_, cx| {
            use crate::menus::{CloseAction, close_plan, main_windows, signed_in};
            match close_plan(
                true,
                main_windows(cx),
                Tray::hides_on_close(cx),
                signed_in(cx),
            ) {
                CloseAction::Close => true,
                CloseAction::HideApp => {
                    Tray::hide_for_close(cx);
                    false
                }
                CloseAction::Quit => {
                    cx.defer(|cx| cx.quit());
                    true
                }
            }
        });
    }

    /// Whether closing the main window hides the app (the icon is on and the
    /// status item exists) instead of closing it.
    pub fn hides_on_close(cx: &App) -> bool {
        cx.try_global::<Tray>()
            .is_some_and(|this| enabled(cx) && this.0.port.is_available())
    }

    /// Hides the app the way closing the main window does with the icon on.
    pub fn hide_for_close(cx: &mut App) {
        let Some(port) = cx.try_global::<Tray>().map(|t| t.0.port.clone()) else {
            return;
        };
        port.hide_app(cx);
        Tray::set_window_hidden(true, cx);
    }

    /// A click on a menu entry.
    pub fn dispatch(action: TrayAction, cx: &mut App) {
        let handle = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone());
        match action {
            TrayAction::Quit => cx.quit(),
            TrayAction::Open => show_window(cx),
            TrayAction::Workspace(i) => {
                let key = cx.try_global::<Tray>().and_then(|t| {
                    t.0.last
                        .borrow()
                        .as_ref()
                        .and_then(|v| v.keys.get(i).cloned())
                });
                if let (Some(h), Some(key)) = (handle, key) {
                    h.update(cx, |w, cx| w.activate(&key, cx));
                }
                show_window(cx);
            }
            TrayAction::PauseMinutes(_) | TrayAction::PauseTomorrow | TrayAction::Resume => {
                let session = handle.and_then(|h| h.read(cx).active_session());
                if let Some(s) = session {
                    // "Until tomorrow" is counted from the click, not from when
                    // the menu was built.
                    let minutes = match action {
                        TrayAction::PauseMinutes(m) => Some(m),
                        TrayAction::PauseTomorrow => {
                            let zone = s.read(cx).notify_config(cx).zone;
                            let now = components::now(cx).to_zoned_datetime(zone);
                            Some(components::minutes_until_tomorrow(&now))
                        }
                        _ => None,
                    };
                    s.update(cx, |s, cx| match minutes {
                        Some(m) => s.pause(m, cx),
                        None => s.resume(cx),
                    });
                }
            }
            TrayAction::PauseCustom => {
                show_window(cx);
                dispatch_in_window(cx, crate::actions::PauseNotifications);
            }
            TrayAction::SetStatus => {
                show_window(cx);
                dispatch_in_window(cx, crate::actions::SetStatus);
            }
            TrayAction::Settings => crate::app_state::open_settings(cx),
        }
    }
}

/// Runs `action` in the window in front once it is there (after a frame, so a
/// window the tray just created or showed is the active one).
fn dispatch_in_window(cx: &mut App, action: impl gpui::Action) {
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, cx| {
                window.dispatch_action(action.boxed_clone(), cx)
            });
        }
    });
}

/// Activates the app for a window that is about to come forward: the Dock icon
/// and the hidden flag are restored first (a no-op without a tray), so no path
/// returns a window with the Dock icon still gone.
pub fn bring_to_front(cx: &mut App) {
    Tray::set_window_hidden(false, cx);
    cx.activate(true);
}

/// Brings the window forward, creating it if none exists. Through the
/// instance so a headless app leaves headless (and drops its idle quit).
pub(crate) fn show_window(cx: &mut App) {
    // Dock icon first, so the activation below gives the app focus again.
    Tray::set_window_hidden(false, cx);
    use crate::instance::{Instance, ShowFallback};
    if cx.try_global::<Instance>().is_some() || cx.try_global::<ShowFallback>().is_some() {
        Instance::show(cx);
    } else {
        bring_to_front(cx);
    }
}

/// A theme colour as straight RGBA bytes, for the tray's own images.
fn rgba_bytes(color: gpui::Hsla) -> [u8; 4] {
    let c = themes::color::hsla_to_rgba(color);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [byte(c.r), byte(c.g), byte(c.b), byte(c.a)]
}

fn build_view(cx: &App) -> TrayView {
    let l = i18n::gpui::localizer(cx);
    let (rows, paused) = match cx.try_global::<WorkspacesHandle>() {
        Some(h) => {
            let w = h.0.read(cx);
            let paused = w.active_session().is_some_and(|s| {
                let s = s.read(cx);
                s.can_pause() && s.paused(components::now_secs(cx), &TimeZone::UTC).is_some()
            });
            (w.tray_rows(cx), paused)
        }
        None => (Vec::new(), false),
    };
    let badge = rows.iter().map(|r| r.2).sum();
    let ws: Vec<TrayWorkspace> = rows
        .iter()
        .map(|(_, name, mentions, unread, expired)| (name.clone(), *mentions, *unread, *expired))
        .collect();
    let swatches = if rows.is_empty() {
        Vec::new()
    } else {
        use themes::ActiveTheme as _;
        let theme = cx.theme();
        rows.iter()
            .map(|(_, name, ..)| {
                rgba_bytes(themes::avatar_fill(components::badge::hue(name), theme))
            })
            .collect()
    };
    let unread = match cx.try_global::<WorkspacesHandle>() {
        Some(h) => h.0.read(cx).tray_unread(cx),
        None => 0,
    };
    let entries = tray_menu_model(&ws, unread, paused);
    let labels = entries
        .iter()
        .map(|e| match e {
            TrayEntry::Workspace {
                name,
                unread,
                expired,
                ..
            } => {
                if *expired {
                    t!(l, "tray-workspace-expired", name = name.as_ref()).into_owned()
                } else {
                    workspace_label(name, *unread)
                }
            }
            TrayEntry::Header { unread, mentions } => {
                t!(l, "tray-header", unread = *unread, mentions = *mentions).into_owned()
            }
            TrayEntry::PauseNotifications => t!(l, "tray-pause").into_owned(),
            TrayEntry::Resume => t!(l, "tray-resume").into_owned(),
            TrayEntry::SetStatus => t!(l, "tray-set-status").into_owned(),
            TrayEntry::Settings => t!(l, "tray-settings").into_owned(),
            TrayEntry::Open => t!(l, "tray-open").into_owned(),
            TrayEntry::Quit if cfg!(target_os = "windows") => t!(l, "tray-exit").into_owned(),
            TrayEntry::Quit => t!(l, "tray-quit").into_owned(),
            TrayEntry::Separator => String::new(),
        })
        .collect();
    let pause_items = pause_items(cx, &l);
    // The rail's mention badge colours.
    let (dot, dot_text) = {
        use themes::ActiveTheme as _;
        (
            rgba_bytes(cx.theme().status().error),
            rgba_bytes(themes::parla_tokens(cx.theme()).danger_text),
        )
    };
    TrayView {
        entries,
        labels,
        pause_items,
        keys: rows.into_iter().map(|r| r.0).collect(),
        swatches,
        dot,
        dot_text,
        badge,
        tooltip: if badge > 0 {
            t!(l, "tray-tooltip-mentions", count = badge).into_owned()
        } else {
            t!(l, "tray-tooltip").into_owned()
        },
    }
}

/// The pause submenu: 30 minutes, 1 hour, until tomorrow, custom.
fn pause_items(cx: &App, l: &i18n::Localizer) -> Vec<(String, String)> {
    let (zone, clock) = cx
        .try_global::<WorkspacesHandle>()
        .and_then(|h| h.0.read(cx).active_session())
        .map(|s| {
            let c = s.read(cx).notify_config(cx);
            (c.zone, c.clock)
        })
        .unwrap_or_else(|| {
            let clock = cx
                .try_global::<SettingsStore>()
                .map(|s| s.current().messages.clock)
                .unwrap_or(settings::Clock::H24);
            (TimeZone::system(), clock)
        });
    let now = components::now(cx).to_zoned_datetime(zone);
    components::pause_rows(&now, clock, l)
        .into_iter()
        .filter_map(|row| {
            let id = match row.choice {
                components::PauseChoice::Minutes(m @ (30 | 60)) => format!("pause:{m}"),
                components::PauseChoice::Minutes(_) => return None,
                components::PauseChoice::UntilTomorrow => "pause:tomorrow".to_string(),
                components::PauseChoice::Custom => "pause:custom".to_string(),
            };
            Some((id, row.label))
        })
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod system {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use futures::StreamExt as _;
    use gpui::App;
    use tray_icon::menu::accelerator::{Accelerator, CMD_OR_CTRL, Code};
    use tray_icon::menu::{IconMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    use super::{Tray, TrayEntry, TrayKey, TrayPort, TrayView, action_for_id, id_of, key_of};

    fn accelerator(key: TrayKey) -> Accelerator {
        let code = match key {
            TrayKey::O => Code::KeyO,
            TrayKey::Comma => Code::Comma,
            TrayKey::Q => Code::KeyQ,
        };
        Accelerator::new(CMD_OR_CTRL, code)
    }

    fn swatch(rgba: [u8; 4]) -> Option<tray_icon::menu::Icon> {
        let side = super::SWATCH_CANVAS;
        tray_icon::menu::Icon::from_rgba(super::swatch_rgba(rgba), side, side).ok()
    }

    /// Straight RGBA of a PNG, with its width and height.
    fn decode_rgba(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .ok()?;
        let mut buf = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        buf.truncate(info.buffer_size());
        (info.color_type == png::ColorType::Rgba).then_some((buf, info.width, info.height))
    }

    /// macOS: the template glyph, with the dot while something is unread; the
    /// count is the status item's title.
    #[cfg(target_os = "macos")]
    fn glyph(view: &TrayView) -> Option<Icon> {
        let (rgba, w, h) = decode_rgba(super::glyph_png(view.badge))?;
        Icon::from_rgba(rgba, w, h).ok()
    }

    /// Windows: the notification area draws icons in colour and has no title,
    /// so the app icon carries the count as a badge (board PlatformChrome).
    /// 32 px: the 16 px shell icon at 2x.
    #[cfg(target_os = "windows")]
    fn glyph(view: &TrayView) -> Option<Icon> {
        const APP_ICON: &[u8] = include_bytes!("../../../assets/icons/app/icon-32.png");
        let (rgba, side, _) = decode_rgba(APP_ICON)?;
        let rgba = super::icon_with_count(&rgba, side, view.badge, view.dot, view.dot_text);
        Icon::from_rgba(rgba, side, side).ok()
    }

    #[cfg(target_os = "macos")]
    fn with_glyph(builder: TrayIconBuilder, glyph: Icon) -> TrayIconBuilder {
        builder.with_icon_templated(glyph)
    }

    #[cfg(target_os = "windows")]
    fn with_glyph(builder: TrayIconBuilder, glyph: Icon) -> TrayIconBuilder {
        builder.with_icon(glyph)
    }

    #[cfg(target_os = "macos")]
    fn set_glyph(tray: &TrayIcon, glyph: Icon) {
        let _ = tray.set_icon_templated(Some(glyph));
    }

    #[cfg(target_os = "windows")]
    fn set_glyph(tray: &TrayIcon, glyph: Icon) {
        let _ = tray.set_icon(Some(glyph));
    }

    /// The real status item. Built on the first model, on the main thread.
    pub struct SystemPort {
        icon: RefCell<Option<TrayIcon>>,
        failed: Cell<bool>,
    }

    impl SystemPort {
        /// Routes menu clicks to the app through one channel; no polling.
        pub fn install(cx: &mut App) -> Rc<Self> {
            let (tx, mut rx) = futures::channel::mpsc::unbounded();
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
                let _ = tx.unbounded_send(e.id.0);
            })));
            cx.spawn(async move |cx| {
                while let Some(id) = rx.next().await {
                    if let Some(action) = action_for_id(&id) {
                        cx.update(|cx| Tray::dispatch(action, cx));
                    }
                }
            })
            .detach();
            Rc::new(Self {
                icon: RefCell::new(None),
                failed: Cell::new(false),
            })
        }

        fn menu(view: &TrayView) -> Option<Menu> {
            let menu = Menu::new();
            for (entry, label) in view.entries.iter().zip(&view.labels) {
                match (entry, id_of(entry)) {
                    (TrayEntry::PauseNotifications, _) => {
                        let sub = Submenu::new(label, true);
                        for (id, text) in &view.pause_items {
                            sub.append(&MenuItem::with_id(id.as_str(), text, true, None))
                                .ok()?;
                        }
                        menu.append(&sub).ok()?
                    }
                    // The header only reports; it is not clickable.
                    (TrayEntry::Header { .. }, Some(id)) => menu
                        .append(&MenuItem::with_id(id, label, false, None))
                        .ok()?,
                    (TrayEntry::Workspace { index, .. }, Some(id)) => {
                        let icon = view.swatches.get(*index).copied().and_then(swatch);
                        menu.append(&IconMenuItem::with_id(id, label, true, icon, None))
                            .ok()?
                    }
                    (_, Some(id)) => {
                        let key = key_of(entry, cfg!(target_os = "windows")).map(accelerator);
                        menu.append(&MenuItem::with_id(id, label, true, key)).ok()?
                    }
                    (_, None) => menu.append(&PredefinedMenuItem::separator()).ok()?,
                }
            }
            Some(menu)
        }
    }

    impl TrayPort for SystemPort {
        fn show(&self, view: &TrayView, _cx: &mut App) {
            let Some(menu) = Self::menu(view) else { return };
            let Some(glyph) = glyph(view) else {
                return;
            };
            let mut slot = self.icon.borrow_mut();
            let Some(tray) = slot.as_ref() else {
                match with_glyph(TrayIconBuilder::new(), glyph)
                    .with_menu(Box::new(menu))
                    .with_tooltip(&view.tooltip)
                    .build()
                {
                    Ok(t) => {
                        t.set_title((view.badge > 0).then(|| view.badge.to_string()));
                        *slot = Some(t);
                    }
                    Err(e) => {
                        crate::log::info(&format!("tray icon unavailable: {e}"));
                        self.failed.set(true);
                    }
                }
                return;
            };
            set_glyph(tray, glyph);
            tray.set_menu(Some(Box::new(menu)));
            let _ = tray.set_tooltip(Some(&view.tooltip));
            tray.set_title((view.badge > 0).then(|| view.badge.to_string()));
        }

        fn remove(&self) {
            self.icon.borrow_mut().take();
        }

        fn is_available(&self) -> bool {
            !self.failed.get()
        }
    }
}

/// The Linux status notifier (StatusNotifierItem over D-Bus, through `ksni`):
/// no GTK, no main loop of its own. The host (the KDE panel, GNOME's
/// AppIndicator extension, waybar, ...) draws the icon and the menu from
/// [`menu_nodes`]; a click comes back as a menu id. Event driven: the port
/// swaps the content and tells the host it changed, nothing is polled.
#[cfg(target_os = "linux")]
mod sni {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::{Arc, Mutex, PoisonError};

    use futures::StreamExt as _;
    use futures::channel::mpsc::UnboundedSender;
    use gpui::App;
    use ksni::TrayMethods as _;

    use super::{MenuNode, Tray, TrayPort, TrayView, action_for_id, argb32, icon_with_dot};

    /// The app icon at the sizes panels ask for (status notifier icons are
    /// drawn in colour: a host does not tint them as macOS does a template).
    const APP_ICONS: [&[u8]; 2] = [
        include_bytes!("../../../assets/icons/app/icon-32.png"),
        include_bytes!("../../../assets/icons/app/icon-64.png"),
    ];

    /// Straight RGBA of a square PNG and its side.
    fn decode(png: &[u8]) -> Option<(u32, Vec<u8>)> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .ok()?;
        let mut buf = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        buf.truncate(info.buffer_size());
        (info.color_type == png::ColorType::Rgba && info.width == info.height)
            .then_some((info.width, buf))
    }

    /// What the host reads, swapped whole by the port.
    #[derive(Default)]
    struct Content {
        nodes: Vec<MenuNode>,
        title: String,
        tooltip: String,
        icons: Vec<ksni::Icon>,
        /// [`sni_icon_name`]: the packaged themed icon, or none.
        icon_name: &'static str,
    }

    struct SniTray {
        content: Arc<Mutex<Content>>,
        clicks: UnboundedSender<String>,
    }

    impl SniTray {
        fn read<R>(&self, f: impl FnOnce(&Content) -> R) -> R {
            f(&self.content.lock().unwrap_or_else(PoisonError::into_inner))
        }
    }

    fn items(nodes: &[MenuNode]) -> Vec<ksni::MenuItem<SniTray>> {
        use ksni::menu::{StandardItem, Submenu};
        nodes
            .iter()
            .map(|node| match node {
                MenuNode::Item { id, label, enabled } => {
                    let id = id.clone();
                    StandardItem {
                        label: label.clone(),
                        enabled: *enabled,
                        activate: Box::new(move |t: &mut SniTray, _token| {
                            let _ = t.clicks.unbounded_send(id.clone());
                        }),
                        ..Default::default()
                    }
                    .into()
                }
                MenuNode::Submenu { label, children } => Submenu {
                    label: label.clone(),
                    submenu: items(children),
                    ..Default::default()
                }
                .into(),
                MenuNode::Separator => ksni::MenuItem::Separator,
            })
            .collect()
    }

    impl ksni::Tray for SniTray {
        fn id(&self) -> String {
            env!("CARGO_PKG_NAME").into()
        }
        fn title(&self) -> String {
            self.read(|c| c.title.clone())
        }
        fn icon_name(&self) -> String {
            self.read(|c| c.icon_name.to_string())
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.read(|c| c.icons.clone())
        }
        fn tool_tip(&self) -> ksni::ToolTip {
            self.read(|c| ksni::ToolTip {
                title: c.tooltip.clone(),
                ..Default::default()
            })
        }
        /// A left click opens the window, like Open in the menu.
        fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
            if let Some(id) = super::id_of(&super::TrayEntry::Open) {
                let _ = self.clicks.unbounded_send(id);
            }
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            self.read(|c| items(&c.nodes))
        }
    }

    enum Slot {
        Off,
        /// The service is being registered; `removed` when the setting went
        /// off meanwhile.
        Starting {
            removed: bool,
        },
        On(ksni::Handle<SniTray>),
    }

    pub struct SniPort {
        content: Arc<Mutex<Content>>,
        clicks: UnboundedSender<String>,
        slot: Rc<RefCell<Slot>>,
        failed: Rc<Cell<bool>>,
        /// The decoded app icons, read once.
        icons: Vec<(u32, Vec<u8>)>,
    }

    impl SniPort {
        /// Routes menu clicks to the app through one channel; no polling.
        pub fn install(cx: &mut App) -> Rc<Self> {
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
            cx.spawn(async move |cx| {
                while let Some(id) = rx.next().await {
                    if let Some(action) = action_for_id(&id) {
                        cx.update(|cx| Tray::dispatch(action, cx));
                    }
                }
            })
            .detach();
            Rc::new(Self {
                content: Arc::default(),
                clicks: tx,
                slot: Rc::new(RefCell::new(Slot::Off)),
                failed: Rc::new(Cell::new(false)),
                icons: APP_ICONS.iter().filter_map(|png| decode(png)).collect(),
            })
        }

        fn pixmaps(&self, view: &TrayView) -> Vec<ksni::Icon> {
            self.icons
                .iter()
                .map(|(side, rgba)| {
                    let rgba = if view.badge > 0 {
                        icon_with_dot(rgba, *side, view.dot)
                    } else {
                        rgba.clone()
                    };
                    let side = i32::try_from(*side).unwrap_or_default();
                    ksni::Icon {
                        width: side,
                        height: side,
                        data: argb32(&rgba),
                    }
                })
                .collect()
        }

        /// Registers the item with the host, off the main thread.
        fn start(&self, cx: &mut App) {
            *self.slot.borrow_mut() = Slot::Starting { removed: false };
            let tray = SniTray {
                content: self.content.clone(),
                clicks: self.clicks.clone(),
            };
            let (slot, failed) = (self.slot.clone(), self.failed.clone());
            let started = cx
                .background_executor()
                .spawn(async move { tray.spawn().await });
            cx.spawn(async move |cx| {
                let started = started.await;
                cx.update(|cx| {
                    let removed = matches!(*slot.borrow(), Slot::Starting { removed: true });
                    match started {
                        Ok(handle) if removed => {
                            // The request is sent here; nothing waits for it.
                            drop(handle.shutdown());
                            *slot.borrow_mut() = Slot::Off;
                        }
                        Ok(handle) => *slot.borrow_mut() = Slot::On(handle),
                        Err(e) => {
                            // No status notifier host (GNOME without the
                            // AppIndicator extension): closing the window
                            // quits again, as without the setting.
                            crate::log::info(&format!("tray icon unavailable: {e}"));
                            *slot.borrow_mut() = Slot::Off;
                            failed.set(true);
                            Tray::settings_changed(cx);
                        }
                    }
                });
            })
            .detach();
        }
    }

    impl TrayPort for SniPort {
        fn show(&self, view: &TrayView, cx: &mut App) {
            if self.failed.get() {
                return;
            }
            *self.content.lock().unwrap_or_else(PoisonError::into_inner) = Content {
                nodes: super::menu_nodes(view),
                title: view.tooltip.clone(),
                tooltip: view.tooltip.clone(),
                icons: self.pixmaps(view),
                icon_name: super::sni_icon_name(view.badge),
            };
            let mut slot = self.slot.borrow_mut();
            match &mut *slot {
                Slot::On(handle) => {
                    // The host re-reads the properties and the menu.
                    let handle = handle.clone();
                    cx.background_executor()
                        .spawn(async move { handle.update(|_| ()).await })
                        .detach();
                }
                Slot::Starting { removed } => *removed = false,
                Slot::Off => {
                    drop(slot);
                    self.start(cx);
                }
            }
        }

        fn remove(&self) {
            let mut slot = self.slot.borrow_mut();
            match &mut *slot {
                Slot::On(handle) => {
                    drop(handle.shutdown());
                    *slot = Slot::Off;
                }
                Slot::Starting { removed } => *removed = true,
                Slot::Off => {}
            }
        }

        /// GPUI cannot hide an app on Linux: the windows close instead and the
        /// app keeps running behind the icon; Open makes the window again.
        fn hide_app(&self, cx: &mut App) {
            for window in cx.windows() {
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                });
            }
        }

        /// No Dock on Linux.
        fn set_dock(&self, _visible: bool) {}

        fn is_available(&self) -> bool {
            !self.failed.get()
        }
    }
}

/// Installs the real status item where the platform has one. Elsewhere the app
/// has no tray and closing the last window quits, as before.
pub fn install_system(cx: &mut App) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    Tray::new(system::SystemPort::install(cx)).install(cx);
    #[cfg(target_os = "linux")]
    Tray::new(sni::SniPort::install(cx)).install(cx);
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let _ = cx;
}
