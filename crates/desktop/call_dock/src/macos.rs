//! The AppKit side of the helper: an icon, its menu and the pipe. Everything is
//! an event: a click, a menu choice or a line from Parla. No timers.

use std::cell::{Cell, RefCell};
use std::io::{BufRead, Write};

use call_dock::{Command, Menu};
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSMenu, NSMenuItem, NSRunningApplication,
};
use objc2_foundation::{NSNotification, NSString};

thread_local! {
    /// The last menu from Parla. Read and written on the main thread.
    static MENU: RefCell<Menu> = RefCell::default();
}

/// Tells Parla what the user did. A closed pipe ends the helper anyway.
fn send(command: Command) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", command.encode());
    let _ = out.flush();
}

/// The hand-over: this app has the focus because the user picked its icon, so
/// it offers the focus to Parla (macOS 14 lets only the active app do that) and
/// asks it to show the call. Parla's half is `parla::call_dock::come_forward`.
fn hand_over(app: &NSApplication) {
    let parent = std::os::unix::process::parent_id() as i32;
    if let Some(parla) = NSRunningApplication::runningApplicationWithProcessIdentifier(parent) {
        app.yieldActivationToApplication(&parla);
    }
    send(Command::Show);
}

#[derive(Default)]
struct Ivars {
    launched: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class has no
    // `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Delegate;

    // SAFETY: no requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the signatures are the protocol's.
    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _: &NSNotification) {
            self.ivars().launched.set(true);
        }

        // The Dock click and Cmd+Tab both arrive here.
        #[unsafe(method(applicationDidBecomeActive:))]
        fn did_become_active(&self, _: &NSNotification) {
            // Starting is not a click.
            if self.ivars().launched.get() {
                hand_over(&NSApplication::sharedApplication(self.mtm()));
            }
        }

        // There is no window to reopen.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _: &NSApplication, _: bool) -> bool {
            false
        }

        // Quit in the Dock menu: only the icon goes. Parla keeps the call.
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _: &NSApplication) -> NSApplicationTerminateReply {
            send(Command::Hide);
            NSApplicationTerminateReply::TerminateNow
        }

        #[unsafe(method_id(applicationDockMenu:))]
        fn dock_menu(&self, _: &NSApplication) -> Option<Retained<NSMenu>> {
            Some(self.menu())
        }
    }

    impl Delegate {
        #[unsafe(method(showCall:))]
        fn show_call(&self, _: Option<&AnyObject>) {
            // The Dock menu does not make this app active, so there is no focus
            // to hand over yet: becoming active hands it over.
            let app = NSApplication::sharedApplication(self.mtm());
            if app.isActive() {
                hand_over(&app);
            } else {
                #[allow(deprecated)]
                app.activateIgnoringOtherApps(true);
                send(Command::Show);
            }
        }

        #[unsafe(method(toggleMute:))]
        fn toggle_mute(&self, _: Option<&AnyObject>) {
            send(Command::ToggleMute);
        }

        #[unsafe(method(leaveCall:))]
        fn leave_call(&self, _: Option<&AnyObject>) {
            send(Command::Leave);
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }

    fn menu(&self) -> Retained<NSMenu> {
        let mtm = self.mtm();
        let menu = NSMenu::new(mtm);
        MENU.with_borrow(|m| {
            let items: [(&str, Sel); 3] = [
                (&m.mute, sel!(toggleMute:)),
                (&m.show, sel!(showCall:)),
                (&m.leave, sel!(leaveCall:)),
            ];
            // Parla has not sent the labels yet: no blank rows.
            for (label, action) in items.into_iter().filter(|(l, _)| !l.is_empty()) {
                // SAFETY: the selectors are this class's own actions.
                unsafe {
                    let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str(label),
                        Some(action),
                        &NSString::new(),
                    );
                    item.setTarget(Some(self));
                    menu.addItem(&item);
                }
            }
        });
        menu
    }
}

/// Blocks on the pipe: each menu goes to the main thread, and the end of the
/// pipe ends the process.
fn read_pipe() {
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if let Some(menu) = Menu::decode(&line) {
            DispatchQueue::main().exec_async(move || MENU.set(menu));
        }
    }
    std::process::exit(0);
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    std::thread::spawn(read_pipe);
    let app = NSApplication::sharedApplication(mtm);
    let delegate = Delegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.run();
}
