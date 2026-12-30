//! The Dock icon of a running call (macOS): Parla's side of the helper app in
//! `crates/desktop/call_dock`.
//!
//! The icon follows [`CallManager`]: it comes when a call starts and goes when
//! the call ends. Dropping it closes the helper's pipe, so it also goes when
//! Parla quits or crashes. Event driven: the manager and the settings notify,
//! and the menu is sent only when one of its labels changed.

use call_dock::{Command, HELPER_APP, HELPER_BINARY, Menu};
use calls::CallKey;
use calls::controller::{HelperProcess, HelperSpawner, spawn_child};
use components::MediaState;
use components::call_bar::{MuteControl, mute_control};
use futures::channel::mpsc;
use futures::{AsyncBufReadExt as _, AsyncWriteExt as _, StreamExt as _};
use gpui::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use settings::SettingsStore;

use crate::call_manager::{CallManager, CallManagerHandle};

/// Starts the helper in this app's bundle.
pub struct BundledHelper {
    rt: tokio::runtime::Handle,
    path: std::path::PathBuf,
}

impl BundledHelper {
    /// `None` when there is no helper to start: another platform, or a binary
    /// that runs outside the bundle.
    pub fn find(rt: tokio::runtime::Handle) -> Option<Self> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        let path = helper_path(&exe)?;
        path.is_file().then_some(Self { rt, path })
    }
}

/// The helper of the bundle that holds `exe` (`Contents/MacOS/<exe>`).
fn helper_path(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let contents = exe.parent()?.parent()?;
    Some(
        contents
            .join(HELPER_APP)
            .join("Contents/MacOS")
            .join(HELPER_BINARY),
    )
}

impl HelperSpawner for BundledHelper {
    fn spawn(&self) -> std::io::Result<HelperProcess> {
        let mut c = std::process::Command::new(&self.path);
        c.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        spawn_child(&self.rt, c)
    }
}

/// A helper that runs. Dropping it ends the process.
struct Icon {
    menu: Menu,
    lines: mpsc::UnboundedSender<String>,
    kill: Option<Box<dyn FnOnce() + Send>>,
    _write: Task<()>,
    _read: Task<()>,
}

impl Drop for Icon {
    fn drop(&mut self) {
        if let Some(kill) = self.kill.take() {
            kill();
        }
    }
}

struct CallDockHandle(#[allow(dead_code)] Entity<CallDock>);
impl Global for CallDockHandle {}

pub struct CallDock {
    spawner: Box<dyn HelperSpawner>,
    manager: Entity<CallManager>,
    icon: Option<Icon>,
    /// The call whose icon the user quit, or whose helper died: no icon until
    /// the next call.
    without: Option<CallKey>,
    _subs: [Subscription; 2],
}

impl CallDock {
    /// Follows the installed [`CallManager`] with helpers from `spawner`.
    pub fn install(spawner: Box<dyn HelperSpawner>, cx: &mut App) {
        let Some(manager) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return;
        };
        let dock = cx.new(|cx| Self {
            _subs: [
                cx.observe(&manager, |d: &mut Self, _, cx| d.sync(cx)),
                cx.observe_global::<SettingsStore>(|d: &mut Self, cx| d.sync(cx)),
            ],
            spawner,
            manager,
            icon: None,
            without: None,
        });
        cx.set_global(CallDockHandle(dock));
    }

    /// Makes the icon match the call and the setting.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let call = self.manager.read(cx).dock_call(cx);
        let on = cx
            .try_global::<SettingsStore>()
            .is_none_or(|s| s.current().calls.dock_icon);
        let Some((key, mic)) = call.filter(|_| on) else {
            self.icon = None;
            self.without = None;
            return;
        };
        if self.without.as_ref() == Some(&key) {
            return;
        }
        self.without = None;
        let menu = menu(mic, cx);
        match &mut self.icon {
            Some(icon) if icon.menu == menu => {}
            Some(icon) => {
                let _ = icon.lines.unbounded_send(menu.encode());
                icon.menu = menu;
            }
            None => match self.spawner.spawn() {
                Ok(helper) => self.icon = Some(Self::start(helper, menu, cx)),
                Err(e) => {
                    crate::log::warn(&format!("the call's Dock icon could not start: {e}"));
                    self.without = Some(key);
                }
            },
        }
    }

    fn start(helper: HelperProcess, menu: Menu, cx: &mut Context<Self>) -> Icon {
        let HelperProcess {
            mut stdin,
            stdout,
            kill,
            exited: _,
        } = helper;
        let (lines, mut queued) = mpsc::unbounded::<String>();
        let _ = lines.unbounded_send(menu.encode());
        let write = cx.background_spawn(async move {
            while let Some(line) = queued.next().await {
                let line = format!("{line}\n");
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    return;
                }
            }
        });
        let read = cx.spawn(async move |this, cx| {
            let mut lines = stdout.lines();
            while let Some(Ok(line)) = lines.next().await {
                match Command::decode(&line) {
                    Some(Command::Hide) => break,
                    Some(c) => cx.update(|cx| run(c, cx)),
                    None => {}
                }
            }
            // Quit, killed or crashed: the call goes on without its icon.
            let _ = this.update(cx, |d, cx| {
                d.without = d.manager.read(cx).call_key(cx);
                d.icon = None;
            });
        });
        Icon {
            menu,
            lines,
            kill: Some(kill),
            _write: write,
            _read: read,
        }
    }
}

fn menu(mic: MediaState, cx: &App) -> Menu {
    let l = i18n::gpui::localizer(cx);
    Menu {
        // Without a label the menu has no Mute row, as the call bar has no
        // button for a microphone Parla cannot mute.
        mute: match mute_control(mic, &l) {
            MuteControl::Button { label, .. } => label,
            _ => String::new(),
        },
        show: t!(l, "call-dock-show").into_owned(),
        // Not the call bar's word: in Spanish and Catalan it is also the word
        // macOS uses for its own Quit row, right below.
        leave: t!(l, "call-dock-leave").into_owned(),
    }
}

fn run(command: Command, cx: &mut App) {
    match command {
        Command::Show => come_forward(cx),
        Command::ToggleMute => CallManager::toggle_mute(cx),
        Command::Leave => CallManager::leave(cx),
        // The icon's own business: its reader ends.
        Command::Hide => {}
    }
}

/// Parla's half of the hand-over. The helper had the focus and yielded it to
/// Parla just before it wrote `show`, so Parla may activate now and put the
/// call on top. The helper's half is `hand_over` in its `macos.rs`; another
/// way in, such as a menu bar item, would replace these two functions only.
fn come_forward(cx: &mut App) {
    cx.activate(true);
    CallManager::show_call(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn the_helper_is_looked_up_in_the_bundle_of_the_binary() {
        assert_eq!(
            helper_path(Path::new("/Applications/Parla.app/Contents/MacOS/parla")).unwrap(),
            Path::new(
                "/Applications/Parla.app/Contents/Helpers/Parla Call.app/Contents/MacOS/parla_call"
            )
        );
    }
}
