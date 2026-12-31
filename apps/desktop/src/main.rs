// A release build on Windows is a GUI program: started from the installer, the
// Start menu or Explorer it opens no console window beside the app (PAR-177).
// From a terminal, `attach_parent_console` gives its output back.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! The `parla` desktop app: opens the window, wires the providers, stores and
//! settings, and runs the GPUI event loop.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, WindowHandle, prelude::*};
use gpui_platform::application;
use parla::providers::{AppCredentials, CachingCredentials, KeychainCredentials, registry};
use parla::root_view::{RootView, SqliteHandle};
use parla::store_keys::GpuiKeySource;
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, SettingsStore};
use store::Store;
use store_sqlite::{CachingKeySource, KeySource, SqliteConfig, SqliteStore};

#[cfg(feature = "fixture")]
#[global_allocator]
static ALLOC: parla::perf::CountingAlloc = parla::perf::CountingAlloc;

/// Runs once the first main window exists.
type FirstWindow = Box<dyn FnOnce(WindowHandle<RootView>, &mut App)>;

/// A GUI-subsystem parla.exe gets no console. Started from a terminal with
/// nothing redirected, it writes to that terminal's console, so
/// `parla --print-actions` and the logs still show there; a redirected or
/// piped handle (the `parla mcp` stdio shim) is left as it is.
#[cfg(windows)]
fn attach_parent_console() {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
        STD_OUTPUT_HANDLE, SetStdHandle,
    };
    fn missing(which: STD_HANDLE) -> bool {
        // SAFETY: GetStdHandle only reads the process's standard handle slot.
        !unsafe { GetStdHandle(which) }.is_ok_and(|h| !h.is_invalid())
    }
    let wanted: Vec<STD_HANDLE> = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .filter(|&h| missing(h))
        .collect();
    // SAFETY: plain Win32 call; it fails when the parent has no console.
    if wanted.is_empty() || unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_err() {
        return;
    }
    for which in wanted {
        if !missing(which) {
            continue;
        }
        let Ok(out) = std::fs::OpenOptions::new().write(true).open("CONOUT$") else {
            return;
        };
        let raw = std::os::windows::io::IntoRawHandle::into_raw_handle(out);
        // SAFETY: `raw` is an open console handle this process now owns for
        // its lifetime as the standard handle.
        let _ = unsafe { SetStdHandle(which, HANDLE(raw)) };
    }
}

fn main() {
    #[cfg(windows)]
    attach_parent_console();
    if std::env::args_os().any(|a| a == "--print-actions") {
        print!("{}", parla::actions::print_actions_json());
        return;
    }
    // `parla __plugin-precompile <wasm> <out>` compiles a plugin component for
    // the plugin engine in this short-lived process (the app's precompile
    // cache runs it). Before the crash hook, settings, store and GPUI.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == client_plugin_host::cache::PRECOMPILE_SUBCOMMAND)
    {
        std::process::exit(precompile_child());
    }
    // `parla mcp` is the stdio shim: it runs before any GPUI, settings or log init.
    if std::env::args_os().nth(1).is_some_and(|a| a == "mcp") {
        std::process::exit(i32::from(mcp::shim::main_code()));
    }
    // Every MCP tool also has a shell command. Like the shim, this dispatches
    // before GPUI, settings, the store and the single-instance handoff.
    if let Some(code) = mcp::cli::dispatch(std::env::args_os().skip(1).collect()) {
        std::process::exit(i32::from(code));
    }
    // `parla call-window` is the call helper: before settings, store, providers
    // or the single-instance check; it exits with its own code.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "call-window")
    {
        std::process::exit(
            if calls::helper::run_helper() == std::process::ExitCode::SUCCESS {
                0
            } else {
                2
            },
        );
    }
    let crashes_dir = parla::crash::dir(&settings::paths::data_dir());
    parla::crash::install_panic_hook(crashes_dir, parla::providers::redaction_rules());
    #[cfg(feature = "fixture")]
    parla::perf::mark_process_start();
    #[cfg(feature = "fixture")]
    let perf = {
        let args: Vec<String> = std::env::args().collect();
        let opts = parla::perf::driver::Options::from_args(&args);
        if let Some(code) = opts
            .as_ref()
            .and_then(parla::perf::driver::parent_if_needed)
        {
            std::process::exit(code);
        }
        if opts.is_some() {
            parla::perf::driver::prepare_env(opts.as_ref().map_or(1, |o| o.workspaces));
        }
        opts
    };
    // One instance: a running app owns the endpoint; ask it to show its window.
    let mode = parla::instance::LaunchMode::from_args(std::env::args_os().skip(1));
    if parla::instance::handoff(&settings::paths::mcp_socket_path()) {
        return;
    }
    // The previous run died while loading a plugin: turn it off before the
    // settings are read and before anything can load it again. After the
    // handoff, so a second launch never reads the running app's marker.
    let plugins_off = parla::plugins::safe_mode::recover(
        &settings::paths::data_dir(),
        &ConfigPaths::discover().settings,
    );
    let app = application();
    // A Dock click shows the hidden window, or opens one.
    app.on_reopen(parla::instance::Instance::reopen);
    let shared_window: Rc<RefCell<Option<WindowHandle<RootView>>>> = Rc::default();
    type ShowFn = Rc<dyn Fn(&mut App)>;
    let shared_show: Rc<RefCell<Option<ShowFn>>> = Rc::default();
    let shared_async: Arc<std::sync::Mutex<Option<gpui::AsyncApp>>> = Arc::default();
    {
        let window = shared_window.clone();
        let show = shared_show.clone();
        let async_app = shared_async.clone();
        app.on_open_urls(move |urls| {
            let Some(app) = async_app.lock().unwrap().clone() else {
                return;
            };
            let window = window.clone();
            let show = show.clone();
            app.update(|cx| {
                for url in urls {
                    // The main window in front opens it (it hands a link of a
                    // workspace another window shows to that window).
                    let front = cx
                        .try_global::<WorkspacesHandle>()
                        .and_then(|h| h.0.read(cx).front_window())
                        .and_then(|h| h.downcast::<RootView>())
                        .or(*window.borrow());
                    if let Some(show) = show.borrow().as_ref() {
                        parla::links::handle_open_url(url, show.as_ref(), front, cx);
                    }
                }
            });
        });
    }
    app.run(move |cx: &mut App| {
        *shared_async.lock().unwrap() = Some(cx.to_async());
        parla::init(cx, ConfigPaths::discover());
        // A hidden launch with no menu-bar icon has no way back: open a window.
        let mode = mode.with_tray(cx.global::<SettingsStore>().current().tray);
        parla::log::init(&settings::paths::data_dir());
        parla::log::set_level(cx.global::<SettingsStore>().current().log.level);
        // Before any window: "Inter" and "JetBrains Mono" resolve to the bundled faces.
        parla::fonts::install(cx);
        parla::crash::set_mode(cx.global::<SettingsStore>().current().crash_reports);
        parla::crash::show_pending_notice(&parla::crash::dir(&settings::paths::data_dir()), cx);
        parla::plugins::safe_mode::show_notice(plugins_off, cx);
        parla::crash::install_actions(cx);
        parla::log::info(&format!(
            "started, log file {}",
            parla::log::path_in(&settings::paths::data_dir()).display()
        ));
        parla::login_item::LoginItems::install_real(cx);
        cx.set_app_identity("com.justparla.parla", "Parla");
        parla::notifications::Notifications::new(parla::notifications::notifier_for(
            parla::notifications::can_notify(),
        ))
        .with_sound(std::rc::Rc::new(parla::notifications::SystemSound))
        .install(cx);
        // Ask now, while the user is looking at Parla, not at the first message.
        parla::notifications::request_permission(cx);
        parla::ringer::Ringer::new(std::rc::Rc::new(parla::ringer::SystemPlayer), cx).install(cx);
        // The menu-bar icon: created here, on the main thread after GPUI starts.
        // Both a shim and a login launch start with no window, so both hide the
        // Dock icon until the first window shows.
        let headless = mode == parla::instance::LaunchMode::Headless;
        let hidden = mode == parla::instance::LaunchMode::Hidden;
        if headless || hidden {
            parla::platform::set_dock_visible(false);
        }
        parla::tray::install_system(cx);
        if hidden {
            // A login launch is a window hidden behind the icon, not a shim:
            // keep the tray's Dock state in step until the window first shows.
            parla::tray::Tray::set_window_hidden(true, cx);
        }
        let cache = settings::paths::cache_dir();
        cx.background_executor()
            .spawn(async move { parla::media::prune_at_startup(&cache) })
            .detach();
        // Files pasted or recorded in an earlier run were never uploaded; nothing
        // can be staged yet, so everything in the folder is orphaned.
        cx.background_executor()
            .spawn(async {
                if let Some(dir) = components::upload::uploads_dir() {
                    components::upload::sweep_orphans(&dir)
                }
            })
            .detach();
        // Copies opened in an editor ("Open in editor") live only while their
        // session or viewer does: any still here were left by an earlier run.
        cx.background_executor()
            .spawn(async {
                if let Some(dir) = components::external_editor::editor_dir() {
                    components::external_editor::sweep_leftovers(&dir)
                }
            })
            .detach();
        let rt = parla::runtime::init_runtime(cx);
        // Linux call video: fetch Cisco's OpenH264 if it is wanted and missing
        // (or delete it when the setting is off). After the runtime exists.
        parla::video_codecs::apply(
            cx.global::<SettingsStore>().current().calls.openh264,
            true,
            &rt,
        );
        // The perf fixture never touches the keychain, even in a release build.
        #[cfg(feature = "fixture")]
        let backend = if std::env::var_os("PARLA_FIXTURE").is_some() {
            parla::dev_credentials::Backend::DevFile
        } else {
            parla::dev_credentials::current()
        };
        #[cfg(not(feature = "fixture"))]
        let backend = parla::dev_credentials::current();
        let dev_file = parla::dev_credentials::DevFile::new(
            settings::paths::data_dir().join(parla::dev_credentials::FILE_NAME),
        );
        if backend == parla::dev_credentials::Backend::DevFile {
            parla::log::stderr_line(&parla::dev_credentials::startup_notice(dev_file.path()));
        }
        parla::providers::remove_legacy_credentials(backend, dev_file.clone(), cx);
        let creds = CachingCredentials::new(parla::dev_credentials::choose(
            backend,
            || AppCredentials::Keychain(KeychainCredentials::new(cx)),
            || AppCredentials::Dev(parla::providers::DevCredentials(dev_file.clone())),
        ));
        let registry = registry(rt.clone(), creds);
        // The providers' own app-link schemes, for "Open conversation links in Parla".
        let link_schemes = registry
            .factories()
            .iter()
            .flat_map(|f| f.link_schemes().iter().map(|s| (*s).to_string()))
            .collect();
        parla::link_handler::LinkHandlers::install_real(cx, link_schemes);
        let cache_mb = cx.global::<SettingsStore>().current().storage.cache_mb;
        let store_dir = parla::dev_credentials::store_dir(&settings::paths::data_dir(), backend);
        parla::dev_credentials::log_store_keys(backend);
        // Shared with the idle lock, which empties its cache when it locks.
        let store_keys: Arc<dyn KeySource> =
            Arc::new(CachingKeySource::new(parla::dev_credentials::choose::<
                Arc<dyn KeySource>,
            >(
                backend,
                || GpuiKeySource::new(cx),
                || Arc::new(parla::dev_credentials::DevKeys(dev_file.clone())),
            )));
        let sqlite = SqliteStore::start(
            SqliteConfig {
                dir: store_dir,
                cache_mb,
            },
            store_keys.clone(),
        );
        cx.set_global(SqliteHandle(sqlite.clone()));
        cx.set_global(parla::removal::AppDirs::discover());
        // The plugins: a global that loads the installed ones once in the
        // background (and refreshes the plugin index when an official one is
        // installed). It needs the app's store handle, so it is set after the
        // store, before any window.
        parla::plugins::install(cx, &ConfigPaths::discover());
        // The app's own secrets (AI server keys): nothing is read until used.
        parla::secret_store::AppSecrets::install(cx);
        parla::clip_recorder::install(cx);
        // Close the databases and join the store threads before exit: SQLCipher's
        // `atexit` hook frees its crypto state under any thread still running.
        let (quit_store, executor) = (sqlite.clone(), cx.background_executor().clone());
        cx.on_app_quit(move |_| {
            let (s, ex) = (quit_store.clone(), executor.clone());
            async move { ex.spawn(async move { s.shutdown() }).await }
        })
        .detach();
        let sqlite_index = sqlite.clone();
        let store: Arc<dyn Store> = Arc::new(sqlite);
        let store_for_index = store.clone();
        let fixture = cfg!(feature = "fixture")
            .then(|| std::env::var("PARLA_FIXTURE").ok())
            .flatten();
        parla::store_banner::warn_if_unencrypted_later(cx, move || {
            parla::store_banner::disk_probe(fixture.as_deref())
        });
        let workspaces = cx.new(|cx| Workspaces::new(&registry, store, cx));
        cx.set_global(WorkspacesHandle(workspaces.clone()));
        cx.set_global(parla::semantic_index::SemanticStore {
            index: Arc::new(sqlite_index),
            store: store_for_index,
        });
        parla::semantic_index::install(cx);
        let idle_lock = parla::idle_lock::install(
            cx,
            workspaces.clone(),
            Some(store_keys),
            parla::idle_lock::system_source(),
        );
        parla::idle_lock::watch_power(&idle_lock, cx);
        let window = shared_window.clone();
        // Runs once, with the first main window, when it has opened.
        let first_window: Rc<RefCell<Option<FirstWindow>>> = Rc::default();
        let show_impl = {
            let (workspaces, window, first_window) =
                (workspaces.clone(), window.clone(), first_window.clone());
            let dock_pending = Cell::new(headless || hidden);
            // The first show reopens every main window left open; later
            // ones (the tray, the dock) open the one in front.
            let restore_all = Cell::new(true);
            // The first main window is on its way (it opens a turn later):
            // another show before it exists would open a second one.
            let opening = Rc::new(Cell::new(false));
            move |cx: &mut App| {
                if dock_pending.replace(false) {
                    // The shim or login launch hid the icon: bring it back as
                    // the setting wants it with a window open.
                    parla::platform::set_dock_visible(parla::tray::dock_for_window(cx));
                }
                parla::tray::Tray::set_window_hidden(false, cx);
                // The main window in front, else the first one.
                let existing = workspaces
                    .read(cx)
                    .front_window()
                    .or_else(|| window.borrow().map(Into::into));
                if let Some(h) = existing
                    && h.update(cx, |_, w, _| w.activate_window()).is_ok()
                {
                    cx.activate(true);
                    return;
                }
                if opening.replace(true) {
                    return;
                }
                let slot = window.clone();
                let (opening, first) = (opening.clone(), first_window.clone());
                parla::main_window::open_saved(
                    restore_all.replace(false),
                    cx,
                    move |opened, cx| {
                        opening.set(false);
                        let Some(opened) = opened else {
                            return;
                        };
                        *slot.borrow_mut() = Some(opened);
                        cx.activate(true);
                        if let Some(first) = first.borrow_mut().take() {
                            first(opened, cx);
                        }
                    },
                );
            }
        };
        let show: Rc<dyn Fn(&mut App)> = Rc::new(show_impl);
        *shared_show.borrow_mut() = Some(show.clone());
        // Single instance: the endpoint also serves `show` with MCP off. A lost
        // race (another instance bound first) hands off and exits.
        let socket = settings::paths::mcp_socket_path();
        let hooks = parla::instance::Hooks {
            show: show.clone(),
            quit: Rc::new(|cx| cx.quit()),
        };
        match parla::instance::Instance::install(cx, &rt, &socket, mode, hooks) {
            Ok(()) => {}
            Err(mcp::ipc::IpcError::InUse) => {
                parla::instance::handoff(&socket);
                cx.quit();
                return;
            }
            Err(e) => {
                parla::log::error(&format!("single-instance endpoint unavailable: {e}"));
                cx.set_global(parla::instance::ShowFallback(show.clone()));
                parla::mcp_host::report_bind_error(cx, &e);
            }
        }
        parla::call_manager::CallManager::install(
            Box::new(calls::controller::ExeSpawner::new(rt.clone())),
            cx,
        );
        if let Some(helper) = parla::call_dock::BundledHelper::find(rt.clone()) {
            parla::call_dock::CallDock::install(Box::new(helper), cx);
        }
        parla::mcp_host::McpHost::install(cx, rt.clone());
        // Installed agent skills follow the app's version.
        cx.background_executor()
            .spawn(async {
                let refreshed = mcp::skill::SkillInstaller::discover().and_then(|i| i.refresh());
                if let Err(error) = refreshed {
                    parla::log::error(&format!("could not update the agent skill: {error}"));
                }
            })
            .detach();
        parla::ask::install(cx);
        parla::updates::install(cx);
        let catalogs = registry.catalogs();
        {
            let catalogs = catalogs.clone();
            cx.on_action(move |_: &parla::actions::About, cx| {
                parla::about::open(cx, catalogs.clone());
            });
        }
        parla::menus::install(cx);
        if headless || hidden {
            workspaces.update(cx, |w, cx| mode.start_workspaces(w, cx));
            return;
        }
        #[cfg(feature = "fixture")]
        if let (Some(opts), Some(provider)) = (perf.clone(), parla::providers::fixture_provider()) {
            // The window opens a turn after `show`: start the driver with it.
            *first_window.borrow_mut() = Some(Box::new(move |window, cx| {
                parla::perf::driver::spawn(opts, window, provider, cx);
            }));
        }
        #[cfg(feature = "fixture")]
        if std::env::var("PARLA_FIXTURE").is_ok_and(|k| k == "demo") {
            *first_window.borrow_mut() = Some(Box::new(parla::demo::open));
        }
        show(cx);
        cx.defer(|cx| {
            parla::popout::restore_default(cx);
        });
        #[cfg(feature = "fixture")]
        if std::env::var("PARLA_FIXTURE").is_ok_and(|k| k == "html") {
            cx.defer(parla::html_preview::open_fixture);
        }
    });
}

/// Body of `parla __plugin-precompile <wasm> <out>`: 0 when the `.cwasm` was
/// written, 1 with a message on stderr otherwise.
fn precompile_child() -> i32 {
    let mut args = std::env::args_os().skip(2);
    let (Some(wasm), Some(out), None) = (args.next(), args.next(), args.next()) else {
        eprintln!(
            "usage: parla {} <wasm> <out>",
            client_plugin_host::cache::PRECOMPILE_SUBCOMMAND
        );
        return 1;
    };
    match client_plugin_host::cache::precompile_child(
        std::path::Path::new(&wasm),
        std::path::Path::new(&out),
    ) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
