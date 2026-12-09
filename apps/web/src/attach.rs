//! Attaching files in the browser. The page hands over files the user picked,
//! dropped or pasted as [`PickedFile`]s: name, type and size are known at once,
//! the bytes only when the session reads them (after it checked the size). The
//! trait [`FileChooser`] keeps the browser's file input out of the logic, so
//! the host tests run against a scripted one.

use futures::future::{FutureExt as _, LocalBoxFuture};

/// Files staged on one draft at most.
pub const MAX_STAGED: usize = 10;

/// Bytes the staged files of a session may hold in memory, all drafts
/// together (the browser keeps them whole until Send).
pub const MAX_STAGED_BYTES: u64 = 100 * 1024 * 1024;

/// Whether a paste is the app's: the clipboard carries files and no text, and
/// something can take them now (`accepting`). A clipboard with text pastes the
/// text; one nothing can take is left to the page.
pub fn claims_paste(has_text: bool, files: usize, accepting: bool) -> bool {
    files > 0 && !has_text && accepting
}

thread_local! {
    static ACCEPTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The window says whether a dropped or pasted file would be taken (a
/// signed-in shell with files on, no overlay). Written when it draws; read by
/// the page's paste listener, which cannot ask the window itself.
pub fn set_accepting(on: bool) {
    ACCEPTING.with(|a| a.set(on));
}

/// See [`set_accepting`].
pub fn accepting() -> bool {
    ACCEPTING.with(std::cell::Cell::get)
}

/// What reading a file ends in.
pub type ReadResult = Result<Vec<u8>, String>;

/// A file from the page: its description, and a way to read it once.
pub struct PickedFile {
    pub name: String,
    /// The type the browser reported; empty when it knows none.
    pub mime: String,
    /// `File.size`, known before any byte is read.
    pub size: u64,
    read: Box<dyn FnOnce() -> LocalBoxFuture<'static, ReadResult>>,
}

impl PickedFile {
    /// A file whose bytes are read by `read` when asked for; never called for
    /// a file that is refused.
    pub fn new(
        name: impl Into<String>,
        mime: impl Into<String>,
        size: u64,
        read: impl FnOnce() -> LocalBoxFuture<'static, ReadResult> + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            mime: mime.into(),
            size,
            read: Box::new(read),
        }
    }

    /// A file already in memory (a pasted image, tests).
    pub fn from_bytes(name: impl Into<String>, mime: impl Into<String>, bytes: Vec<u8>) -> Self {
        let size = bytes.len() as u64;
        Self::new(name, mime, size, move || {
            async move { Ok(bytes) }.boxed_local()
        })
    }

    /// Starts reading the content.
    pub(crate) fn read(self) -> LocalBoxFuture<'static, ReadResult> {
        (self.read)()
    }
}

impl std::fmt::Debug for PickedFile {
    /// The size only: neither the name nor the bytes reach a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PickedFile({} bytes)", self.size)
    }
}

/// Opens the page's file chooser.
pub trait FileChooser {
    /// Opens the chooser now (it must run inside the click that asked: a
    /// browser refuses it otherwise) and answers with what the user picks; an
    /// empty list when the chooser was cancelled or replaced by a newer one.
    fn choose(&self) -> LocalBoxFuture<'static, Vec<PickedFile>>;

    /// The session ended: whatever the chooser put on the page goes.
    fn release(&self) {}
}

/// A chooser that offers nothing: the host default.
#[derive(Default)]
pub struct NoChooser;

impl FileChooser for NoChooser {
    fn choose(&self) -> LocalBoxFuture<'static, Vec<PickedFile>> {
        async { Vec::new() }.boxed_local()
    }
}

/// The chooser a session starts with: the page's own in the browser.
pub fn default_chooser() -> std::rc::Rc<dyn FileChooser> {
    #[cfg(target_arch = "wasm32")]
    {
        std::rc::Rc::new(browser::BrowserChooser::default())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::rc::Rc::new(NoChooser)
    }
}

#[cfg(target_arch = "wasm32")]
pub use browser::{files_of_data_transfer, has_files};

#[cfg(target_arch = "wasm32")]
mod browser {
    use std::cell::RefCell;

    use futures::channel::oneshot;
    use futures::future::{FutureExt as _, LocalBoxFuture};
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::closure::Closure;

    use super::{FileChooser, PickedFile};

    /// One `File` of the page as a [`PickedFile`]: its bytes are read only when
    /// asked for.
    pub fn picked(file: web_sys::File) -> PickedFile {
        let (name, mime, size) = (file.name(), file.type_(), file.size() as u64);
        PickedFile::new(name, mime, size, move || {
            async move {
                let buf = wasm_bindgen_futures::JsFuture::from(file.array_buffer())
                    .await
                    .map_err(|_| "read".to_string())?;
                Ok(js_sys::Uint8Array::new(&buf).to_vec())
            }
            .boxed_local()
        })
    }

    fn files_of_list(list: Option<web_sys::FileList>) -> Vec<PickedFile> {
        let Some(list) = list else {
            return Vec::new();
        };
        (0..list.length())
            .filter_map(|i| list.item(i))
            .map(picked)
            .collect()
    }

    /// The files a drop or a paste carries.
    pub fn files_of_data_transfer(data: Option<web_sys::DataTransfer>) -> Vec<PickedFile> {
        files_of_list(data.and_then(|d| d.files()))
    }

    /// Whether a drag carries files (not text or a link).
    pub fn has_files(data: Option<web_sys::DataTransfer>) -> bool {
        data.is_some_and(|d| {
            let types = d.types();
            (0..types.length()).any(|i| types.get(i).as_string().as_deref() == Some("Files"))
        })
    }

    /// One hidden `<input type=file multiple>`, made on the first click and
    /// reused. A new click replaces the answer still pending, so at most one
    /// waiter exists.
    #[derive(Default)]
    pub struct BrowserChooser {
        input: RefCell<Option<web_sys::HtmlInputElement>>,
        /// The input's listeners, kept so removing the input frees them.
        closures: RefCell<Vec<Closure<dyn FnMut()>>>,
        pending: std::rc::Rc<RefCell<Option<oneshot::Sender<Vec<PickedFile>>>>>,
    }

    impl BrowserChooser {
        fn input(&self) -> Option<web_sys::HtmlInputElement> {
            if let Some(i) = self.input.borrow().clone() {
                return Some(i);
            }
            let doc = web_sys::window()?.document()?;
            let input = doc
                .create_element("input")
                .ok()?
                .dyn_into::<web_sys::HtmlInputElement>()
                .ok()?;
            input.set_type("file");
            input.set_multiple(true);
            input.style().set_property("display", "none").ok()?;
            doc.body()?.append_child(&input).ok()?;
            let answer = {
                let pending = self.pending.clone();
                let input = input.clone();
                move || {
                    let files = files_of_list(input.files());
                    // The same files may be picked again.
                    input.set_value("");
                    if let Some(tx) = pending.borrow_mut().take() {
                        let _ = tx.send(files);
                    }
                }
            };
            let on_change = Closure::<dyn FnMut()>::new(answer.clone());
            let on_cancel = Closure::<dyn FnMut()>::new(answer);
            input
                .add_event_listener_with_callback("change", on_change.as_ref().unchecked_ref())
                .ok()?;
            input
                .add_event_listener_with_callback("cancel", on_cancel.as_ref().unchecked_ref())
                .ok()?;
            self.closures.borrow_mut().extend([on_change, on_cancel]);
            *self.input.borrow_mut() = Some(input.clone());
            Some(input)
        }
    }

    impl BrowserChooser {
        /// Takes the input out of the page and frees its listeners.
        fn remove(&self) {
            if let Some(input) = self.input.borrow_mut().take() {
                input.remove();
            }
            self.closures.borrow_mut().clear();
            self.pending.borrow_mut().take();
        }
    }

    impl Drop for BrowserChooser {
        fn drop(&mut self) {
            self.remove();
        }
    }

    impl FileChooser for BrowserChooser {
        fn release(&self) {
            self.remove();
        }

        fn choose(&self) -> LocalBoxFuture<'static, Vec<PickedFile>> {
            let Some(input) = self.input() else {
                return async { Vec::new() }.boxed_local();
            };
            let (tx, rx) = oneshot::channel();
            // The older waiter, if any, gets an empty answer when its sender goes.
            *self.pending.borrow_mut() = Some(tx);
            input.click();
            async move { rx.await.unwrap_or_default() }.boxed_local()
        }
    }
}
