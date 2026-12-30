//! Right-hand panel showing one person's profile: image, names, pronouns,
//! title, status, local time, presence, do-not-disturb, live call, contact
//! details and custom fields. For the own profile it also edits the status
//! and flips presence.

use std::sync::Arc;

use domain::{DndStatus, PresenceSetting, Profile, UserId};
use gpui::{
    App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Render, SharedString, Subscription, Window, div, prelude::*,
};
use i18n::{Localizer, Translate as _};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use settings::Clock;
use themes::ActiveTheme;

use crate::controls::ButtonKind;
use crate::send_later::SendLaterConfig;
use crate::truncate::Ellipsize as _;

/// Key context of the panel.
pub const KEY_CONTEXT: &str = "ProfilePanel";

/// What the panel needs from the session, so `components` does not depend on `parla`.
pub trait ProfileSource {
    /// The loaded profile, if any.
    fn profile(&self, u: &UserId) -> Option<&Profile>;
    /// The directory entry of `u`, when known: says whether the person is from
    /// another organisation (and which).
    fn member(&self, _u: &UserId) -> Option<&domain::Member> {
        None
    }
    /// Whether `u` is active now; `None` when presence is not known.
    fn presence(&self, _u: &UserId) -> Option<bool> {
        None
    }
    fn dnd(&self, _u: &UserId) -> Option<&DndStatus> {
        None
    }
    fn in_live_call(&self, _u: &UserId) -> bool {
        false
    }
    /// Loading `u`'s profile failed and nothing is cached for them.
    fn profile_failed(&self, _u: &UserId) -> bool {
        false
    }
    /// Asks for `u`'s profile again after a failure.
    fn retry_profile(&mut self, _u: &UserId, _cx: &mut App) {}
    /// The person whose profile is open, if any.
    fn shown_profile(&self) -> Option<&UserId>;
    /// Whether `u` is the signed-in user.
    fn is_own(&self, _u: &UserId) -> bool {
        false
    }
    /// Own presence setting (`None` until set).
    fn own_presence(&self) -> Option<PresenceSetting> {
        None
    }
    /// A direct message with `u` exists, so "Message" can open it.
    fn has_dm(&self, _u: &UserId) -> bool {
        false
    }
    /// The provider can start a direct message with anyone, so "Message" also
    /// shows for people we have none with.
    fn can_open_dm(&self) -> bool {
        false
    }
    /// Opens the direct message with `u`, starting it when there is none and
    /// the provider can.
    fn open_dm(&mut self, _u: &UserId, _cx: &mut App) {}
    /// A live call with `u` can start: the provider has live calls and a direct
    /// message with them exists.
    fn can_call(&self, _u: &UserId) -> bool {
        false
    }
    /// Starts, or joins, the live call in the direct message with `u`.
    fn call_with(&mut self, _u: &UserId, _cx: &mut App) {}
    fn close_profile(&mut self, _cx: &mut App) {}
    fn set_status(&mut self, _s: Option<domain::Status>, _cx: &mut App) {}
    fn set_presence(&mut self, _p: PresenceSetting, _cx: &mut App) {}
    /// The provider keeps statuses: the status can be edited.
    fn can_set_status(&self) -> bool {
        false
    }
    /// The provider keeps a presence setting.
    fn can_set_presence(&self) -> bool {
        false
    }
    /// The clock the times are shown with.
    fn clock(&self, _cx: &App) -> Clock {
        Clock::H24
    }
    /// The signed-in user's own profile, once loaded.
    fn own_profile(&self) -> Option<&Profile> {
        None
    }
    /// The own profile (names, title, pronouns, custom fields) can be edited.
    fn can_edit_profile(&self) -> bool {
        false
    }
    /// The own photo can be set and removed.
    fn can_set_photo(&self) -> bool {
        false
    }
    /// A profile save is in flight.
    fn profile_saving(&self) -> bool {
        false
    }
    /// A photo write (set or remove) is in flight.
    fn photo_busy(&self) -> bool {
        false
    }
    /// The own-profile write that failed last.
    fn profile_write_failed(&self) -> Option<domain::ProfileWriteKind> {
        None
    }
    /// The workspace's editable custom fields; `None` until loaded.
    fn profile_field_defs(&self) -> Option<&[domain::ProfileFieldDef]> {
        None
    }
    /// Loading the custom field definitions failed (until asked again).
    fn profile_field_defs_failed(&self) -> bool {
        false
    }
    /// The editor opened: asks for the custom field definitions.
    fn edit_profile(&mut self, _cx: &mut App) {}
    /// Saves the changed parts of the own profile.
    fn save_profile(&mut self, _e: domain::ProfileEdit, _cx: &mut App) {}
    /// Sets the own photo from a local image file.
    fn set_photo(&mut self, _path: std::path::PathBuf, _cx: &mut App) {}
    /// Removes the own photo.
    fn remove_photo(&mut self, _cx: &mut App) {}
}

/// The flipped setting: away becomes auto, anything else becomes away.
pub fn next_presence(current: Option<PresenceSetting>) -> PresenceSetting {
    match current {
        Some(PresenceSetting::Away) => PresenceSetting::Auto,
        _ => PresenceSetting::Away,
    }
}

/// Whether `path` names an image the picker accepts for a photo.
pub fn is_photo_file(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif"
        )
    })
}

/// Everything the panel shows, as text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileModel {
    pub name: String,
    pub real_name: Option<String>,
    pub pronouns: Option<String>,
    pub title: Option<String>,
    /// Emoji and text; absent when none is set or it has expired.
    pub status: Option<String>,
    /// "14:05 · New York (1 hour behind)".
    pub local_time: Option<String>,
    pub presence: Option<String>,
    /// The same as a flag, for the dot: active or away; `None` when unknown.
    pub presence_active: Option<bool>,
    /// "Notifications paused until 15:30".
    pub dnd: Option<String>,
    pub live_call: Option<String>,
    /// A person from another organisation: its name, or "External".
    pub org: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub fields: Vec<(String, String)>,
    pub bot: bool,
    pub deleted: bool,
    pub own: bool,
    pub can_message: bool,
    /// "Call" can start a live call in the direct message with the person.
    pub can_call: bool,
}

/// The place a time zone is named after: "Asia/Tokyo" is "Tokyo",
/// "America/Argentina/Buenos_Aires" is "Buenos Aires", "UTC" stays "UTC".
pub fn zone_place(tz: &str) -> String {
    domain::zone_place(tz)
}

/// The person's wall clock, their zone's place and how far it is from
/// `mine`: "17:42 · Tokyo (8 hours ahead)". `None` when the profile has no
/// known zone.
pub fn local_time_line(
    p: &Profile,
    now: Timestamp,
    mine: &TimeZone,
    clock: Clock,
    l: &Localizer,
) -> Option<String> {
    domain::local_time_line(p, now, mine, clock, l)
}

/// The model of `user`'s profile at `now`, as `mine` sees it.
pub fn profile_model<S: ProfileSource + ?Sized>(
    src: &S,
    user: &UserId,
    now: Timestamp,
    mine: &TimeZone,
    clock: Clock,
    l: &Localizer,
) -> Option<ProfileModel> {
    let p = src.profile(user)?;
    let name = [&p.display_name, &p.real_name]
        .into_iter()
        .find(|n| !n.is_empty())
        .map_or_else(|| domain::sidebar::unknown_name(l), |n| n.to_string());
    let own = src.is_own(user);
    let text = |s: &Option<Arc<str>>| s.as_ref().filter(|s| !s.is_empty()).map(|s| s.to_string());
    let status = p
        .status
        .as_ref()
        .filter(|s| domain::status_visible(s, now.as_second()))
        .filter(|s| s.emoji.is_some() || !s.text.is_empty())
        .map(|s| match (&s.emoji, s.text.is_empty()) {
            (Some(e), true) => crate::reactions::glyph(e),
            (Some(e), false) => format!("{} {}", crate::reactions::glyph(e), s.text),
            (None, _) => s.text.to_string(),
        });
    let presence = if own {
        src.own_presence().map(|p| match p {
            PresenceSetting::Away => t!(l, "profile-presence-away").into_owned(),
            PresenceSetting::Auto => t!(l, "profile-presence-active").into_owned(),
        })
    } else {
        src.presence(user).map(|active| {
            if active {
                t!(l, "profile-presence-active").into_owned()
            } else {
                t!(l, "profile-presence-away").into_owned()
            }
        })
    };
    let presence_active = if own {
        src.own_presence().map(|p| p == PresenceSetting::Auto)
    } else {
        src.presence(user)
    };
    let cfg = SendLaterConfig {
        presets: Vec::new(),
        zone: mine.clone(),
        clock,
        server: false,
    };
    let dnd = src
        .dnd(user)
        .and_then(|d| domain::dnd_ends(d, now.as_second(), mine))
        .map(|ends| crate::paused_text(&ends, &cfg, l));
    Some(ProfileModel {
        name,
        real_name: (p.display_name != p.real_name)
            .then(|| text(&Some(p.real_name.clone())))
            .flatten(),
        pronouns: text(&p.pronouns),
        title: text(&p.title),
        status,
        local_time: local_time_line(p, now, mine, clock, l),
        presence,
        presence_active,
        dnd,
        live_call: src
            .in_live_call(user)
            .then(|| t!(l, "profile-live-call").into_owned()),
        org: crate::external::org_label(src.member(user), l).map(|o| o.to_string()),
        email: text(&p.email),
        phone: text(&p.phone),
        fields: p
            .fields
            .iter()
            .filter(|f| !f.value.is_empty())
            .map(|f| (f.label.to_string(), f.value.to_string()))
            .collect(),
        bot: p.is_bot,
        deleted: p.deleted,
        own,
        can_message: !own && (src.has_dm(user) || src.can_open_dm()),
        can_call: !own && src.can_call(user),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfilePanelEvent {
    /// The panel was closed; the host removes it.
    Close,
    /// The own status should be edited (the host opens the dialog).
    EditStatus,
    /// The own profile should be edited (the host opens the editor).
    EditProfile,
    /// The own photo should be removed: the host asks first, then calls
    /// `ProfileSource::remove_photo`.
    ConfirmRemovePhoto,
    /// The picture should open in the media viewer window, at its full
    /// source size. The cover's view mode is unchanged.
    OpenPicture(domain::ImageRef),
}

/// How the cover shows the person's picture. One choice for the whole app,
/// kept in memory while it runs (not a saved setting): a global read by every
/// profile panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PictureView {
    /// The picture covers the whole cover, centred and cropped.
    #[default]
    Fill,
    /// The whole picture, scaled down to fit inside the cover.
    Fit,
    /// One picture pixel per screen pixel, centred and clipped to the cover.
    Actual,
}

impl gpui::Global for PictureView {}

/// A picture is decoded at most this many detail panels wide in
/// [`PictureView::Actual`]; the other modes ask for one panel's width.
const ACTUAL_DECODE_PANELS: f32 = 8.0;

impl PictureView {
    /// The choices in menu order.
    pub const ALL: [PictureView; 3] = [PictureView::Fill, PictureView::Fit, PictureView::Actual];

    /// The mode in force now ([`PictureView::Fill`] until one is chosen).
    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    pub fn object_fit(self) -> gpui::ObjectFit {
        match self {
            Self::Fill => gpui::ObjectFit::Cover,
            Self::Fit => gpui::ObjectFit::Contain,
            Self::Actual => gpui::ObjectFit::None,
        }
    }

    /// Where a picture of `image` pixels is drawn inside `cover` (it may
    /// extend past it, the cover clips).
    pub fn picture_bounds(
        self,
        image: gpui::Size<gpui::DevicePixels>,
        cover: gpui::Bounds<gpui::Pixels>,
        scale: f32,
    ) -> gpui::Bounds<gpui::Pixels> {
        match self {
            // One picture pixel per device pixel, centred on the cover.
            Self::Actual => {
                let size = gpui::size(
                    gpui::px(image.width.0 as f32 / scale),
                    gpui::px(image.height.0 as f32 / scale),
                );
                let c = cover.center();
                gpui::Bounds::new(
                    gpui::point(c.x - size.width / 2.0, c.y - size.height / 2.0),
                    size,
                )
            }
            _ => self.object_fit().get_bounds(cover, image),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Fill => "profile-picture-fill",
            Self::Fit => "profile-picture-fit",
            Self::Actual => "profile-picture-actual",
        }
    }

    fn label(self, l: &Localizer) -> String {
        let text = match self {
            Self::Fill => t!(l, "profile-picture-fill"),
            Self::Fit => t!(l, "profile-picture-fit"),
            Self::Actual => t!(l, "profile-picture-actual"),
        };
        text.into_owned()
    }
}

/// What a row of the picture menu does.
#[derive(Clone, Copy)]
enum MenuAction {
    View(PictureView),
    Open,
    Upload,
    Remove,
}

/// A picture menu row: id, icon, label, radio state, action.
type MenuRow = (
    &'static str,
    Option<crate::icon::IconName>,
    SharedString,
    Option<bool>,
    MenuAction,
);

pub struct ProfilePanel<S: ProfileSource + 'static> {
    session: Entity<S>,
    focus: FocusHandle,
    /// The picture view menu is open.
    picture_menu: bool,
    /// One handle per menu row (the three views, then Open in a window, Upload
    /// photo and Remove photo); the first takes the focus when the menu opens.
    menu_focus: [FocusHandle; 6],
    picture_menu_closed: crate::menu_toggle::JustClosed,
    /// The photo write in flight is a removal (else an upload).
    photo_removing: bool,
    /// The last picked file was not a supported image (until the next pick).
    photo_rejected: bool,
    _sub: Subscription,
    _view_sub: Subscription,
}

impl<S: ProfileSource + 'static> EventEmitter<ProfilePanelEvent> for ProfilePanel<S> {}

impl<S: ProfileSource + 'static> Focusable for ProfilePanel<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: ProfileSource + 'static> ProfilePanel<S> {
    pub fn new(session: Entity<S>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&session, |_, _, cx| cx.notify());
        let view_sub = cx.observe_global::<PictureView>(|_, cx| cx.notify());
        Self {
            session,
            focus: cx.focus_handle(),
            picture_menu: false,
            menu_focus: std::array::from_fn(|_| cx.focus_handle()),
            picture_menu_closed: Default::default(),
            photo_removing: false,
            photo_rejected: false,
            _sub: sub,
            _view_sub: view_sub,
        }
    }

    /// What is shown now; `None` while the profile loads.
    pub fn model(&self, cx: &App) -> Option<ProfileModel> {
        let s = self.session.read(cx);
        let user = s.shown_profile()?.clone();
        let mine = crate::time_zone(cx);
        profile_model(s, &user, crate::now(cx), &mine, s.clock(cx), cx.localizer())
    }

    /// Asks again for the profile that failed to load. Focus moves to the
    /// panel, because the Retry button that had it goes away.
    pub fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(u) = self.session.read(cx).shown_profile().cloned() else {
            return;
        };
        if self.session.read(cx).profile_failed(&u) {
            window.focus(&self.focus, cx);
            self.session.update(cx, |s, cx| s.retry_profile(&u, cx));
        }
    }

    /// Opens the direct message with the person and closes the panel.
    pub fn message(&mut self, cx: &mut Context<Self>) {
        let Some(u) = self.session.read(cx).shown_profile().cloned() else {
            return;
        };
        self.session.update(cx, |s, cx| s.open_dm(&u, cx));
        self.close(cx);
    }

    /// Starts or joins the live call with the person.
    pub fn live_call(&mut self, cx: &mut Context<Self>) {
        let Some(u) = self.session.read(cx).shown_profile().cloned() else {
            return;
        };
        if self.session.read(cx).can_call(&u) {
            self.session.update(cx, |s, cx| s.call_with(&u, cx));
        }
    }

    /// Flips the own presence setting.
    pub fn toggle_presence(&mut self, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        if !s.can_set_presence() || !s.shown_profile().is_some_and(|u| s.is_own(u)) {
            return;
        }
        let next = next_presence(s.own_presence());
        self.session.update(cx, |s, cx| s.set_presence(next, cx));
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| s.close_profile(cx));
        cx.emit(ProfilePanelEvent::Close);
    }

    /// Asks the host to open the status dialog (own profile only).
    pub fn edit_status(&mut self, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        if s.can_set_status() && s.shown_profile().is_some_and(|u| s.is_own(u)) {
            cx.emit(ProfilePanelEvent::EditStatus);
        }
    }

    /// Asks the host to open the profile editor (own profile only).
    pub fn edit_profile(&mut self, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        if s.can_edit_profile() && s.shown_profile().is_some_and(|u| s.is_own(u)) {
            cx.emit(ProfilePanelEvent::EditProfile);
        }
    }

    /// Whether the own photo can be changed from this panel now.
    fn photo_enabled(&self, cx: &App) -> bool {
        let s = self.session.read(cx);
        s.can_set_photo() && s.shown_profile().is_some_and(|u| s.is_own(u)) && !s.photo_busy()
    }

    /// Opens the native file chooser (one image) and sets the photo from it.
    pub fn upload_photo(&mut self, cx: &mut Context<Self>) {
        if !self.photo_enabled(cx) {
            return;
        }
        self.photo_rejected = false;
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                this.update(cx, |p, cx| p.photo_picked(path, cx)).ok();
            }
        })
        .detach();
    }

    /// Sends the chosen image file as the own photo (png, jpeg or gif only).
    pub fn photo_picked(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        if !self.photo_enabled(cx) {
            return;
        }
        if !is_photo_file(&path) {
            self.photo_rejected = true;
            cx.notify();
            return;
        }
        self.photo_rejected = false;
        self.photo_removing = false;
        self.session.update(cx, |s, cx| s.set_photo(path, cx));
        cx.notify();
    }

    /// The host's confirmation was answered yes: removes the own photo.
    pub fn remove_photo_confirmed(&mut self, cx: &mut Context<Self>) {
        if self.photo_enabled(cx) {
            self.photo_removing = true;
            self.session.update(cx, |s, cx| s.remove_photo(cx));
        }
    }

    /// Asks the host to confirm, then remove, the own photo.
    pub fn remove_photo(&mut self, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        let has_picture = s
            .shown_profile()
            .and_then(|u| s.profile(u))
            .is_some_and(|p| p.image.is_some());
        if self.photo_enabled(cx) && has_picture {
            cx.emit(ProfilePanelEvent::ConfirmRemovePhoto);
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            self.close(cx);
        }
    }

    /// Opens the picture view menu, or closes it; a press that just closed it
    /// from outside (on this button) leaves it closed.
    fn toggle_picture_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picture_menu_closed.take(&()) {
            return;
        }
        if self.picture_menu {
            self.picture_menu = false;
            cx.notify();
        } else {
            self.show_picture_menu(cx);
            window.focus(&self.menu_focus[0], cx);
        }
    }

    /// Opens the picture view menu (a scenario shows it open).
    pub fn show_picture_menu(&mut self, cx: &mut Context<Self>) {
        self.picture_menu = true;
        cx.notify();
    }

    /// Closes the menu and gives the focus back to the panel.
    fn close_picture_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picture_menu = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn pick_picture_view(
        &mut self,
        mode: PictureView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.set_global(mode);
        self.close_picture_menu(window, cx);
    }

    /// Asks the host to open the picture in the viewer window.
    fn open_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        let image = s
            .shown_profile()
            .and_then(|u| s.profile(u))
            .and_then(|p| p.image.clone());
        self.close_picture_menu(window, cx);
        if let Some(image) = image {
            cx.emit(ProfilePanelEvent::OpenPicture(image));
        }
    }

    /// The button on the cover (drawn on hover or focus) and its menu.
    fn picture_controls(
        &self,
        mode: PictureView,
        theme: &themes::Theme,
        l: &Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        use crate::icon::{Icon, IconName};
        let colors = *theme.colors();
        let open = self.picture_menu;
        let label = SharedString::from(t!(l, "profile-picture-view").into_owned());
        let button = div()
            .id("profile-picture-view")
            .debug_selector(|| "profile-picture-view".into())
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .aria_value(mode.label(l))
            .aria_expanded(open)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(themes::metrics::LAYOUT_TITLEBAR_BUTTON)
            .rounded(themes::metrics::radius_md())
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(&colors))
            .hover(move |d| d.border_color(colors.text_muted))
            .tooltip(crate::reactions::tooltip_shared(label))
            // Drawn on hover of the cover or focus, or while its menu is open.
            .opacity(if open { 1.0 } else { 0.0 })
            .group_hover("profile-cover", |s| s.opacity(1.0))
            .focus(|s| s.opacity(1.0))
            .child(
                Icon::new(IconName::Image)
                    .size(themes::metrics::ICON_SIZE_MD)
                    .color(colors.text),
            );
        let button = crate::controls::on_activate(button, cx, |this, window, cx| {
            this.toggle_picture_menu(window, cx)
        });
        let menu = open.then(|| self.picture_menu_list(mode, &colors, l, cx));
        div()
            .absolute()
            .top(themes::metrics::SPACE_4)
            .right(themes::metrics::SPACE_4)
            .child(button)
            .children(menu)
            .into_any_element()
    }

    fn picture_menu_list(
        &self,
        mode: PictureView,
        colors: &themes::ThemeColors,
        l: &Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Deferred {
        use crate::icon::{Icon, IconName};
        let colors = *colors;
        // The app opens only a picture the workspace serves.
        let openable = {
            let s = self.session.read(cx);
            matches!(
                s.shown_profile()
                    .and_then(|u| s.profile(u))
                    .and_then(|p| p.image.as_ref()),
                Some(domain::ImageRef::Provider(_))
            )
        };
        // (id, icon, label, checked state for a radio row, what it does)
        let mut rows: Vec<MenuRow> = PictureView::ALL
            .iter()
            .map(|&m| {
                (
                    m.id(),
                    None,
                    SharedString::from(m.label(l)),
                    Some(m == mode),
                    MenuAction::View(m),
                )
            })
            .collect();
        if openable {
            rows.push((
                "profile-picture-open",
                Some(IconName::External),
                SharedString::from(t!(l, "profile-picture-open").into_owned()),
                None,
                MenuAction::Open,
            ));
        }
        let (own_photo, busy) = {
            let s = self.session.read(cx);
            (
                s.can_set_photo() && s.shown_profile().is_some_and(|u| s.is_own(u)),
                s.photo_busy(),
            )
        };
        if own_photo {
            rows.push((
                "profile-photo-upload",
                Some(IconName::Image),
                SharedString::from(t!(l, "profile-photo-upload").into_owned()),
                None,
                MenuAction::Upload,
            ));
            rows.push((
                "profile-photo-remove",
                Some(IconName::Trash),
                SharedString::from(t!(l, "profile-photo-remove").into_owned()),
                None,
                MenuAction::Remove,
            ));
        }
        let danger = picture_menu_remove_color(cx.theme());
        let handles: Vec<FocusHandle> = self.menu_focus[..rows.len()].to_vec();
        let mut list = div()
            .id("profile-picture-menu")
            .debug_selector(|| "profile-picture-menu".to_string())
            .role(gpui::Role::Menu)
            .flex()
            .flex_col()
            .w(themes::metrics::LAYOUT_POPOVER_SM)
            .mt(themes::metrics::SPACE_2)
            .p(themes::metrics::SPACE_2)
            .rounded(themes::metrics::radius_md())
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                // Kept until the click that follows this press: the panel
                // clears it at the start of every press.
                if this.picture_menu {
                    this.picture_menu = false;
                    this.picture_menu_closed.closed(());
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener({
                let handles = handles.clone();
                move |this, e: &KeyDownEvent, window, cx| {
                    let last = handles.len() - 1;
                    let at = handles.iter().position(|h| h.is_focused(window));
                    let to = match e.keystroke.key.as_str() {
                        "escape" => {
                            this.close_picture_menu(window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        // Leaving the menu with Tab closes it.
                        "tab" => {
                            this.close_picture_menu(window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        "down" => at.map_or(0, |i| if i == last { 0 } else { i + 1 }),
                        "up" => at.map_or(last, |i| if i == 0 { last } else { i - 1 }),
                        "home" => 0,
                        "end" => last,
                        _ => return,
                    };
                    window.focus(&handles[to], cx);
                    cx.stop_propagation();
                }
            }));
        for (i, (id, icon, label, checked, action)) in rows.into_iter().enumerate() {
            let blocked = busy && matches!(action, MenuAction::Upload | MenuAction::Remove);
            let remove = matches!(action, MenuAction::Remove);
            let label = if blocked {
                crate::a11y::disabled_label(label, true, l)
            } else {
                label
            };
            let el = div()
                .id(id)
                .debug_selector(move || id.to_string())
                .track_focus(&handles[i])
                .tab_stop(!blocked)
                .focus_visible(crate::controls::focus_style(&colors))
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_4)
                .h(themes::metrics::text_rows(
                    themes::metrics::LAYOUT_MENU_ROW,
                    &[themes::metrics::font_size_sm()],
                ))
                .px(themes::metrics::SPACE_4)
                .rounded(themes::metrics::radius_sm())
                .text_size(themes::metrics::font_size_sm())
                .text_color(if remove { danger } else { colors.text })
                .cursor_pointer()
                .hover(|h| h.bg(colors.element_hover))
                .when(blocked, |d| {
                    d.opacity(colors.opacity.disabled.unwrap_or(0.5))
                        .cursor_default()
                })
                .role(if checked.is_some() {
                    gpui::Role::MenuItemRadio
                } else {
                    gpui::Role::MenuItem
                })
                .aria_label(label.clone());
            let el = match checked {
                Some(on) => el.aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                }),
                None => el,
            };
            let icon = if checked == Some(true) {
                Some(IconName::Check)
            } else {
                icon
            };
            let el = el
                .child(
                    div()
                        .flex_none()
                        .w(themes::metrics::ICON_SIZE_MD)
                        .when(checked == Some(true), |d| {
                            d.debug_selector(move || format!("{id}-checked"))
                        })
                        .children(icon.map(|i| {
                            Icon::new(i)
                                .size(themes::metrics::ICON_SIZE_MD)
                                .color(if remove { danger } else { colors.text })
                        })),
                )
                .child(div().min_w_0().truncate().child(label));
            list = list.child(crate::controls::on_activate(
                el,
                cx,
                move |this, window, cx| match action {
                    MenuAction::View(m) => this.pick_picture_view(m, window, cx),
                    MenuAction::Open => this.open_picture(window, cx),
                    MenuAction::Upload => {
                        this.close_picture_menu(window, cx);
                        this.upload_photo(cx);
                    }
                    MenuAction::Remove => {
                        this.close_picture_menu(window, cx);
                        this.remove_photo(cx);
                    }
                },
            ));
        }
        gpui::deferred(div().absolute().right_0().top_full().child(list)).priority(1)
    }
}

/// A labelled field row (the board's `.pf-row`): an icon in subtle text,
/// the label over the value; `copy` adds a copy button. A row without an
/// icon keeps the icon's column so the labels line up.
fn row(
    id: &'static str,
    icon: Option<crate::icon::IconName>,
    label: String,
    value: String,
    copy: Option<(String, String)>,
    theme: &themes::Theme,
    cx: &gpui::App,
) -> gpui::Div {
    let colors = theme.colors();
    let tokens = themes::parla_tokens(theme);
    let muted = tokens.text_subtle;
    let accent = colors.text_accent;
    let mut line = div()
        .flex()
        .items_baseline()
        .gap(themes::metrics::SPACE_4)
        .child(
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex_1()
                .min_w_0()
                .text_size(themes::metrics::font_size_md())
                .child(value),
        );
    if let Some((text, label)) = copy {
        let element = SharedString::from(format!("{id}-copy"));
        // The value is in the key: the mark stays with what it copied.
        let key = SharedString::from(format!("{id}-copy:{text}"));
        line = line.child(
            div()
                .id(element)
                .debug_selector(move || format!("{id}-copy"))
                .cursor_pointer()
                .text_size(themes::metrics::text_xs())
                .text_color(accent)
                .child(crate::copy_feedback::label(&key, label, cx))
                .children(crate::copy_feedback::live_region(&key, cx))
                .on_click(move |_, _, cx| {
                    crate::copy_feedback::copy(
                        key.clone(),
                        ClipboardItem::new_string(text.clone()),
                        cx,
                    )
                }),
        );
    }
    div()
        .mx(themes::metrics::SPACE_8)
        .py(themes::metrics::SPACE_5)
        .flex()
        .gap(themes::metrics::SPACE_5)
        .child(
            div()
                .flex()
                .flex_none()
                .w(themes::metrics::ICON_SIZE_MD)
                .mt(themes::metrics::SPACE_1)
                .children(icon.map(|i| {
                    crate::icon::Icon::new(i)
                        .size(themes::metrics::ICON_SIZE_MD)
                        .color(muted)
                })),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(muted)
                        .child(label),
                )
                .child(line),
        )
}

/// The brand signature at the foot of the cover: the three logo accents.
fn signature(theme: &themes::Theme) -> gpui::Div {
    let logo = themes::parla_tokens(theme).logo;
    div()
        .flex()
        .h(themes::metrics::LAYOUT_SIGNATURE_BAR)
        .child(div().flex_1().bg(logo.accent_1))
        .child(div().flex_1().bg(logo.accent_2))
        .child(div().flex_1().bg(logo.accent_3))
}

/// The cover at the top of the profile (board Profile): a block in the
/// person's avatar colour with their picture, or large initials, in the
/// middle and the signature stripe along its foot.
fn cover(
    name: &str,
    image: Option<&domain::ImageRef>,
    fit: PictureView,
    controls: Option<gpui::AnyElement>,
    upload: Option<gpui::AnyElement>,
    theme: &themes::Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id("profile-cover")
        .group("profile-cover")
        .debug_selector(|| "profile-cover".into())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w_full()
        .h(themes::metrics::LAYOUT_PROFILE_COVER)
        .rounded(themes::metrics::radius_xl())
        .overflow_hidden()
        .bg(themes::avatar_fill(crate::badge::hue(name), theme))
        .child(CoverFace {
            name: gpui::SharedString::from(name.to_owned()),
            image: image.cloned(),
            fit,
            controls,
        })
        // "Upload photo" over the initials of an own cover without a picture.
        .children(upload.map(|u| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(themes::metrics::SPACE_6)
                .flex()
                .justify_center()
                .child(u)
        }))
        .child(signature(theme).absolute().left_0().right_0().bottom_0())
}

/// What the cover shows: the picture once loaded, laid out by the chosen
/// [`PictureView`] (filling the cover by default), with the view button over
/// it; else the large initials in the middle (while
/// it loads, when it fails and when there is none).
#[derive(IntoElement)]
struct CoverFace {
    name: gpui::SharedString,
    image: Option<domain::ImageRef>,
    fit: PictureView,
    /// The picture view button and menu, drawn only over a loaded picture.
    controls: Option<gpui::AnyElement>,
}

impl gpui::RenderOnce for CoverFace {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let loaded = self.image.as_ref().and_then(|src| {
            // Decoded within a detail panel's width on both sides: enough to
            // cover the cover without upscaling a usual photo. Actual size
            // asks for the large decode (never upscaled), only in that mode.
            let side = match self.fit {
                PictureView::Actual => {
                    themes::metrics::layout_detail_panel() * ACTUAL_DECODE_PANELS
                }
                _ => themes::metrics::layout_detail_panel(),
            };
            let scale = window.scale_factor();
            let win = Some(window.window_handle().window_id());
            match media::with_image_cache(win, cx, |c, cx| {
                c.get(src, gpui::size(side, side), scale, cx)
            }) {
                Some(media::ImageState::Ready(image)) => Some(image),
                _ => None,
            }
        });
        match loaded {
            Some(image) => div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(themes::metrics::LAYOUT_PROFILE_COVER)
                .child(
                    div()
                        .id("profile-cover-photo")
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(themes::metrics::LAYOUT_PROFILE_COVER)
                        .role(gpui::Role::Image)
                        .aria_label(self.name)
                        .child(match self.fit {
                            // Actual size: gpui's `None` fit pins the picture to the
                            // top-left, so a clipped wrapper centres an img sized one
                            // picture pixel per device pixel instead.
                            PictureView::Actual => {
                                let px_size = image.size(0);
                                let scale = window.scale_factor();
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .w_full()
                                    .h(themes::metrics::LAYOUT_PROFILE_COVER)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .overflow_hidden()
                                    .rounded(themes::metrics::radius_xl())
                                    .child(
                                        gpui::img(image)
                                            .debug_selector(|| "profile-cover-image".into())
                                            .flex_none()
                                            // design: allow intrinsic picture size, one image pixel per device pixel
                                            .w(gpui::px(px_size.width.0 as f32 / scale))
                                            // design: allow intrinsic picture size, one image pixel per device pixel
                                            .h(gpui::px(px_size.height.0 as f32 / scale)),
                                    )
                                    .into_any_element()
                            }
                            // overflow_hidden clips to a rectangle: the picture takes
                            // the cover's own radius so its corners stay inside it.
                            // Absolute, so both sizes hold: as a block child its
                            // stretched width and the picture's own aspect ratio
                            // would set the height instead. The element is the cover's
                            // size; the object fit places the picture inside it.
                            _ => gpui::img(image)
                                .debug_selector(|| "profile-cover-image".into())
                                .absolute()
                                .top_0()
                                .left_0()
                                .rounded(themes::metrics::radius_xl())
                                .object_fit(self.fit.object_fit())
                                .w_full()
                                .h(themes::metrics::LAYOUT_PROFILE_COVER)
                                .into_any_element(),
                        }),
                )
                .children(self.controls)
                .into_any_element(),
            // The initials only: the picture is loaded at the cover's size above.
            None => crate::message_row::avatar_sized(
                &self.name,
                cx.theme(),
                themes::metrics::LAYOUT_PROFILE_COVER,
                None,
            )
            .into_any_element(),
        }
    }
}

impl<S: ProfileSource + 'static> Render for ProfilePanel<S> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let model = self.model(cx);
        let image = {
            let s = self.session.read(cx);
            s.shown_profile()
                .and_then(|u| s.profile(u))
                .and_then(|p| p.image.clone())
        };
        let fit = PictureView::current(cx);
        let can_status = self.session.read(cx).can_set_status();
        let can_presence = self.session.read(cx).can_set_presence();
        let (can_edit, can_photo, photo_busy, failed) = {
            let s = self.session.read(cx);
            (
                s.can_edit_profile(),
                s.can_set_photo(),
                s.photo_busy(),
                s.profile_write_failed(),
            )
        };
        let mut body = div()
            .id("profile-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        match model {
            None if self
                .session
                .read(cx)
                .shown_profile()
                .is_some_and(|u| self.session.read(cx).profile_failed(u)) =>
            {
                body = body.child(crate::load_state::load_error(
                    "profile-load-error",
                    "profile-retry",
                    t!(l, "profile-load-error-title").into_owned(),
                    t!(l, "profile-load-error-hint").into_owned(),
                    t!(l, "load-retry").into_owned(),
                    cx,
                    |this: &mut Self, window, cx| this.retry(window, cx),
                ));
            }
            None => {
                body = body.child(
                    div()
                        .id("profile-loading")
                        .debug_selector(|| "profile-loading".into())
                        .px(themes::metrics::SPACE_5)
                        .py(themes::metrics::SPACE_4)
                        .text_size(themes::metrics::text_sm())
                        .text_color(colors.text_muted)
                        .child(t!(l, "profile-loading").into_owned()),
                );
            }
            Some(m) => {
                // The name with a pronoun chip, then the muted title and
                // real name, then presence and status on one line.
                let mut name_line = div()
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .child(
                        div()
                            .id("profile-name")
                            .debug_selector(|| "profile-name".into())
                            .ellipsize()
                            .font_weight(themes::metrics::font_weight_semibold())
                            .text_size(themes::metrics::font_size_2xl())
                            .child(m.name.clone()),
                    );
                if let Some(p) = m.pronouns.clone() {
                    name_line = name_line.child(
                        div()
                            .id("profile-pronouns")
                            .debug_selector(|| "profile-pronouns".into())
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(themes::metrics::ruled_rows(
                                themes::metrics::LAYOUT_STATUS_PILL,
                                &[themes::metrics::font_size_xs()],
                                themes::metrics::border_width_hairline() * 2.0,
                            ))
                            .px(themes::metrics::SPACE_4)
                            .rounded(themes::metrics::radius_full())
                            .bg(tokens.bg_sunken)
                            .border(themes::metrics::border_width_hairline())
                            .border_color(tokens.border_subtle)
                            .text_size(themes::metrics::font_size_xs())
                            .text_color(colors.text_muted)
                            .child(p),
                    );
                }
                let mut names = div().flex().flex_col().child(name_line);
                if let Some(t) = &m.title {
                    names = names.child(
                        div()
                            .id("profile-title")
                            .debug_selector(|| "profile-title".into())
                            .mt(themes::metrics::SPACE_1)
                            .text_size(themes::metrics::font_size_md())
                            .text_color(colors.text_muted)
                            .child(t.clone()),
                    );
                }
                if let Some(r) = m.real_name.clone() {
                    names = names.child(
                        div()
                            .id("profile-subtitle")
                            .text_size(themes::metrics::text_sm())
                            .text_color(colors.text_muted)
                            .child(r),
                    );
                }
                let presence_line = [m.presence.clone(), m.status.clone()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" \u{b7} ");
                if !presence_line.is_empty() {
                    names = names.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(themes::metrics::SPACE_4)
                            .mt(themes::metrics::SPACE_4)
                            .text_size(themes::metrics::font_size_sm())
                            .text_color(colors.text_muted)
                            .children(m.presence_active.map(|active| {
                                crate::sidebar::presence_dot(
                                    "profile-presence-dot",
                                    active,
                                    tokens.presence_active,
                                    tokens.presence_away,
                                )
                            }))
                            .child(
                                div()
                                    .id("profile-presence")
                                    .debug_selector(|| "profile-presence".into())
                                    .min_w_0()
                                    .child(presence_line),
                            ),
                    );
                }
                if m.bot {
                    names = names.child(
                        div()
                            .id("profile-bot")
                            .text_size(themes::metrics::text_xs())
                            .text_color(colors.text_muted)
                            .child(t!(l, "profile-bot").into_owned()),
                    );
                }
                if m.deleted {
                    names = names.child(
                        div()
                            .id("profile-deactivated")
                            .text_size(themes::metrics::text_xs())
                            .text_color(theme.status().error)
                            .child(t!(l, "profile-deactivated").into_owned()),
                    );
                }
                let upload = (m.own && image.is_none() && can_photo).then(|| {
                    crate::controls::on_activate(
                        crate::controls::button(
                            "profile-photo-upload",
                            t!(l, "profile-photo-upload").into_owned(),
                            ButtonKind::Secondary,
                            !photo_busy,
                            &colors,
                        )
                        .debug_selector(|| "profile-photo-upload".to_string()),
                        cx,
                        |this, _, cx| this.upload_photo(cx),
                    )
                    .into_any_element()
                });
                let head = div()
                    .flex()
                    .flex_col()
                    .gap(themes::metrics::SPACE_6)
                    .px(themes::metrics::SPACE_8)
                    .pt(themes::metrics::SPACE_8)
                    .child(cover(
                        &m.name,
                        image.as_ref(),
                        fit,
                        image
                            .is_some()
                            .then(|| self.picture_controls(fit, &theme, &l, cx)),
                        upload,
                        &theme,
                    ))
                    .child(names);
                body = body.child(head);
                use crate::icon::IconName;
                let mut rows: Vec<gpui::Div> = Vec::new();
                let copy_label = t!(l, "profile-copy").into_owned();
                if let Some(v) = m.org.clone() {
                    rows.push(row(
                        "profile-organisation",
                        Some(IconName::Globe),
                        t!(l, "profile-organisation").into_owned(),
                        v,
                        None,
                        &theme,
                        cx,
                    ));
                }
                if let Some(v) = m.local_time.clone() {
                    rows.push(row(
                        "profile-local-time",
                        Some(IconName::Clock),
                        t!(l, "profile-local-time-label").into_owned(),
                        v,
                        None,
                        &theme,
                        cx,
                    ));
                }
                if let Some(v) = m.dnd.clone() {
                    rows.push(row(
                        "profile-dnd",
                        Some(IconName::BellOff),
                        t!(l, "profile-dnd").into_owned(),
                        v,
                        None,
                        &theme,
                        cx,
                    ));
                }
                if let Some(v) = m.live_call.clone() {
                    rows.push(row(
                        "profile-live-call",
                        Some(IconName::Phone),
                        t!(l, "profile-live-call-label").into_owned(),
                        v,
                        None,
                        &theme,
                        cx,
                    ));
                }
                if let Some(v) = m.email.clone() {
                    rows.push(row(
                        "profile-email",
                        Some(IconName::At),
                        t!(l, "profile-email").into_owned(),
                        v.clone(),
                        Some((v, copy_label.clone())),
                        &theme,
                        cx,
                    ));
                }
                if let Some(v) = m.phone.clone() {
                    rows.push(row(
                        "profile-phone",
                        None,
                        t!(l, "profile-phone").into_owned(),
                        v.clone(),
                        Some((v, copy_label)),
                        &theme,
                        cx,
                    ));
                }
                for (k, v) in m.fields.clone() {
                    rows.push(row("profile-field", None, k, v, None, &theme, cx));
                }
                let mut actions = div()
                    .flex()
                    .gap(themes::metrics::SPACE_4)
                    .px(themes::metrics::SPACE_8)
                    .py(themes::metrics::SPACE_6);
                let button = |id: &'static str, label: String, kind: ButtonKind| {
                    crate::controls::no_focus_on_click(
                        crate::controls::button(id, label, kind, true, &colors)
                            .debug_selector(move || id.to_string())
                            .flex_1(),
                    )
                };
                // A button with an icon before its label (Message, Live call).
                let icon_button =
                    |id: &'static str, icon: IconName, label: String, kind: ButtonKind| {
                        let glyph = match kind {
                            ButtonKind::Primary => colors.text_on_accent,
                            ButtonKind::Secondary => colors.text,
                        };
                        crate::controls::no_focus_on_click(
                            crate::controls::button_frame(id, kind, true, &colors)
                                .debug_selector(move || id.to_string())
                                .flex_1()
                                .gap(themes::metrics::SPACE_3)
                                .child(
                                    crate::icon::Icon::new(icon)
                                        .size(themes::metrics::ICON_SIZE_MD)
                                        .color(glyph),
                                )
                                .child(label),
                        )
                    };
                if m.can_message {
                    actions = actions.child(crate::controls::on_activate(
                        icon_button(
                            "profile-message",
                            IconName::Message,
                            t!(l, "profile-message").into_owned(),
                            ButtonKind::Primary,
                        ),
                        cx,
                        |this, _, cx| this.message(cx),
                    ));
                }
                if m.can_call {
                    actions = actions.child(crate::controls::on_activate(
                        icon_button(
                            "profile-live-call-start",
                            IconName::Phone,
                            t!(l, "profile-live-call-start").into_owned(),
                            ButtonKind::Secondary,
                        ),
                        cx,
                        |this, _, cx| this.live_call(cx),
                    ));
                }
                if m.own && can_status {
                    actions = actions.child(crate::controls::on_activate(
                        button(
                            "profile-edit-status",
                            t!(l, "profile-edit-status").into_owned(),
                            ButtonKind::Secondary,
                        ),
                        cx,
                        |this, _, cx| this.edit_status(cx),
                    ));
                }
                if m.own && can_edit {
                    actions = actions.child(crate::controls::on_activate(
                        button(
                            "profile-edit-profile",
                            t!(l, "profile-edit-profile").into_owned(),
                            ButtonKind::Secondary,
                        ),
                        cx,
                        |this, _, cx| this.edit_profile(cx),
                    ));
                }
                if m.own && can_presence {
                    let away = self.session.read(cx).own_presence() == Some(PresenceSetting::Away);
                    let label = if away {
                        t!(l, "profile-set-active")
                    } else {
                        t!(l, "profile-set-away")
                    }
                    .into_owned();
                    actions = actions.child(crate::controls::on_activate(
                        button("profile-toggle-presence", label, ButtonKind::Secondary),
                        cx,
                        |this, _, cx| this.toggle_presence(cx),
                    ));
                }
                body = body.child(actions.flex_wrap());
                // Why a write is pending or failed; text only, no timers.
                let note = if !m.own {
                    None
                } else if photo_busy {
                    Some(if self.photo_removing {
                        (
                            "profile-photo-removing",
                            t!(l, "profile-photo-removing").into_owned(),
                            colors.text_muted,
                        )
                    } else {
                        (
                            "profile-photo-uploading",
                            t!(l, "profile-photo-uploading").into_owned(),
                            colors.text_muted,
                        )
                    })
                } else if self.photo_rejected {
                    Some((
                        "profile-photo-unsupported",
                        t!(l, "profile-photo-unsupported").into_owned(),
                        cx.theme().status().error,
                    ))
                } else {
                    use domain::ProfileWriteKind as K;
                    match failed {
                        Some(K::Photo | K::RemovePhoto) => Some((
                            "profile-photo-failed",
                            t!(l, "profile-photo-failed").into_owned(),
                            cx.theme().status().error,
                        )),
                        Some(K::Save) => Some((
                            "profile-save-failed",
                            t!(l, "profile-save-failed").into_owned(),
                            cx.theme().status().error,
                        )),
                        None => None,
                    }
                };
                if let Some((id, text, color)) = note {
                    body = body.child(
                        div()
                            .id(id)
                            .debug_selector(move || id.to_string())
                            .role(gpui::Role::Status)
                            .px(themes::metrics::SPACE_8)
                            .pb(themes::metrics::SPACE_4)
                            .text_size(themes::metrics::font_size_sm())
                            .text_color(color)
                            .child(text),
                    );
                }
                let border = tokens.border_subtle;
                let n = rows.len();
                for (ix, r) in rows.into_iter().enumerate() {
                    body = body.child(r.when(ix + 1 < n, |d| {
                        d.border_b(themes::metrics::border_width_hairline())
                            .border_color(border)
                    }));
                }
            }
        }
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            // Painted before the picture menu, so this runs before its
            // press-outside: a stale mark never keeps the button shut.
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.picture_menu_closed.clear();
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.surface_background)
            .text_color(colors.text)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .flex_none()
                    .h(themes::metrics::LAYOUT_HEADER)
                    .pl(themes::metrics::SPACE_6)
                    .pr(themes::metrics::SPACE_5)
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .child(
                        div()
                            .text_size(themes::metrics::font_size_lg())
                            .font_weight(themes::metrics::font_weight_bold())
                            .child(t!(l, "profile-title").into_owned()),
                    )
                    .child(
                        crate::controls::icon_button(
                            "profile-close",
                            crate::icon::IconName::X,
                            t!(cx, "close-label").into_owned(),
                            &colors,
                            {
                                let this = cx.entity();
                                move |_, cx| this.update(cx, |this, cx| this.close(cx))
                            },
                        )
                        .debug_selector(|| "profile-close".into()),
                    ),
            )
            .child(body)
    }
}

/// Text colour of the picture menu's "Remove photo" row: the menu ground is a
/// normal surface, so the error colour (not `danger_text`, which is for text
/// on a danger fill).
#[doc(hidden)]
// design: allow return type, not a colour literal
pub fn picture_menu_remove_color(theme: &themes::Theme) -> gpui::Hsla {
    theme.status().error
}
