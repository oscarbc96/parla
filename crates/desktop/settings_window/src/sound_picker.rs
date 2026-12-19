//! The sound pickers of the Settings window: a 2-column grid of tiles, one
//! per bundled sound plus None, each with its own waveform. A tile picks; its
//! play button previews once and never plays on a pick alone. Used for the
//! message sound, the mention and direct message sound (Notifications) and
//! the call ringtone (Calls).

use components::a11y::Named as _;
use components::settings_controls::{focus_target, play_button, sound_tile};
use gpui::{Context, SharedString, div, prelude::*};
use sounds::Sound;
use themes::{ActiveTheme as _, metrics};

use super::SettingsView;

/// The tile that shows as picked for a stored `value`: `None` for "none", the
/// sound with that id, and the `default` for an unknown id.
pub fn effective<'a>(value: &'a str, sounds: &'a [Sound], default: &'a str) -> &'a str {
    if value == sounds::NONE {
        return sounds::NONE;
    }
    sounds
        .iter()
        .find(|s| s.id == value)
        .map_or(default, |s| s.id)
}

/// What one grid writes and plays.
pub(super) struct Picker {
    pub sounds: &'static [Sound],
    /// The stored value.
    pub current: String,
    pub default: &'static str,
    /// The debug selector and element id of a tile is `<select>-<id>` and of
    /// its play button `<play>-<id>`.
    pub select: &'static str,
    pub play: &'static str,
    pub none_label: String,
}

impl SettingsView {
    /// The grid for `picker`. `pick` writes the chosen value (a sound id or
    /// `none`); `play` previews a sound id.
    pub(super) fn sound_grid(
        &self,
        picker: Picker,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, &'static str, &mut Context<Self>) + Clone + 'static,
        play: impl Fn(&mut Self, &'static str, &mut Context<Self>) + Clone + 'static,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let picked = effective(&picker.current, picker.sounds, picker.default);
        let mut tiles = Vec::with_capacity(picker.sounds.len() + 1);
        for sound in picker.sounds {
            let id = sound.id;
            let name = l.format("parla", sound.name_key, None).into_owned();
            let play_el = self.wire(
                play_button(
                    SharedString::from(format!("{}-{id}", picker.play)),
                    t!(l, "settings-sound-play", sound = name.clone()).into_owned(),
                    &colors,
                    tokens.accent_soft_text,
                ),
                cx,
                {
                    let play = play.clone();
                    move |v, _, cx| play(v, id, cx)
                },
            );
            let select = self.wire(
                focus_target(format!("{}-{id}", picker.select), &colors).a11y_radio(
                    self.a11y,
                    || name.clone(),
                    picked == id,
                ),
                cx,
                {
                    let pick = pick.clone();
                    move |v, _, cx| pick(v, id, cx)
                },
            );
            tiles.push(sound_tile(
                select,
                name,
                picked == id,
                Some(play_el),
                sounds::waveform(id).map_or(&[][..], |w| &w[..]),
                &colors,
            ));
        }
        let select = self.wire(
            focus_target(format!("{}-none", picker.select), &colors).a11y_radio(
                self.a11y,
                || picker.none_label.clone(),
                picked == sounds::NONE,
            ),
            cx,
            {
                let pick = pick.clone();
                move |v, _, cx| pick(v, sounds::NONE, cx)
            },
        );
        tiles.push(sound_tile(
            select,
            picker.none_label,
            picked == sounds::NONE,
            None,
            &[],
            &colors,
        ));
        let mut grid = div().flex().flex_col().gap(metrics::SPACE_4);
        let mut it = tiles.into_iter();
        while let Some(first) = it.next() {
            let second = it.next().unwrap_or_else(|| div().flex_1().min_w_0());
            grid = grid.child(
                div()
                    .flex()
                    .gap(metrics::SPACE_4)
                    .child(first)
                    .child(second),
            );
        }
        grid
    }
}
