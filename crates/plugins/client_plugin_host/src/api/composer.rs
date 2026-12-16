//! `parla:client-plugin/composer`: the draft of the composer a slash command
//! was invoked from. Valid only while the host runs `run-slash`; otherwise
//! `unsupported`. Text at most [`MAX_DRAFT_BYTES`].

use super::parla::client_plugin::composer::Host;
use super::parla::client_plugin::types::Error;
use crate::linker::PluginState;
use crate::slash::{ComposerDraft, MAX_DRAFT_BYTES};

impl ComposerDraft {
    /// The draft text with `text` inserted at the cursor (clamped down to a
    /// char boundary); the cursor moves past it. `limit` when the result
    /// would pass [`MAX_DRAFT_BYTES`]; the draft is then unchanged.
    pub(crate) fn insert(&mut self, text: &str) -> Result<(), Error> {
        if self.text.len().saturating_add(text.len()) > MAX_DRAFT_BYTES {
            return Err(too_long());
        }
        let mut at = self.cursor.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        self.text.insert_str(at, text);
        self.cursor = at + text.len();
        Ok(())
    }

    /// Replaces the draft; the cursor goes to its end.
    pub(crate) fn replace(&mut self, text: String) -> Result<(), Error> {
        if text.len() > MAX_DRAFT_BYTES {
            return Err(too_long());
        }
        self.cursor = text.len();
        self.text = text;
        Ok(())
    }
}

fn too_long() -> Error {
    Error::Limit("the draft is over 40 KB".to_owned())
}

impl Host for PluginState {
    async fn draft(&mut self) -> Result<String, Error> {
        self.composer_mut()
            .map(|d| d.text.clone())
            .ok_or(Error::Unsupported)
    }

    async fn replace_draft(&mut self, text: String) -> Result<(), Error> {
        self.composer_mut().ok_or(Error::Unsupported)?.replace(text)
    }

    async fn insert(&mut self, text: String) -> Result<(), Error> {
        self.composer_mut().ok_or(Error::Unsupported)?.insert(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::MemoryLimiter;

    fn state(draft: Option<ComposerDraft>) -> PluginState {
        let mut s = PluginState::new(MemoryLimiter::new(None));
        s.set_composer(draft);
        s
    }

    fn draft(text: &str, cursor: usize) -> ComposerDraft {
        ComposerDraft {
            text: text.to_owned(),
            cursor,
        }
    }

    fn run<T>(f: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn without_a_slash_call_every_function_is_unsupported() {
        let mut s = state(None);
        assert!(matches!(run(s.draft()), Err(Error::Unsupported)));
        assert!(matches!(
            run(s.replace_draft("x".into())),
            Err(Error::Unsupported)
        ));
        assert!(matches!(run(s.insert("x".into())), Err(Error::Unsupported)));
    }

    #[test]
    fn draft_returns_the_text() {
        let mut s = state(Some(draft("hello", 5)));
        assert_eq!(run(s.draft()).unwrap(), "hello");
    }

    #[test]
    fn replace_sets_the_text_and_puts_the_cursor_at_the_end() {
        let mut s = state(Some(draft("hello", 2)));
        run(s.replace_draft("héllo world".into())).unwrap();
        let d = s.take_composer().unwrap();
        assert_eq!(d.text, "héllo world");
        assert_eq!(d.cursor, "héllo world".len());
    }

    #[test]
    fn insert_goes_at_the_cursor_and_moves_it() {
        let mut s = state(Some(draft("ab", 1)));
        run(s.insert("XY".into())).unwrap();
        run(s.insert("Z".into())).unwrap();
        let d = s.take_composer().unwrap();
        assert_eq!(d.text, "aXYZb");
        assert_eq!(d.cursor, 4);
    }

    #[test]
    fn insert_clamps_the_cursor_to_a_char_boundary_and_the_end() {
        // "é" is two bytes: a cursor in the middle goes down to its start.
        let mut s = state(Some(draft("é!", 1)));
        run(s.insert("-".into())).unwrap();
        assert_eq!(s.take_composer().unwrap().text, "-é!");
        let mut s = state(Some(draft("ab", 99)));
        run(s.insert("c".into())).unwrap();
        assert_eq!(s.take_composer().unwrap().text, "abc");
    }

    #[test]
    fn text_over_40_kb_is_a_limit_and_changes_nothing() {
        let big = "x".repeat(MAX_DRAFT_BYTES + 1);
        let mut s = state(Some(draft("keep", 4)));
        assert!(matches!(run(s.replace_draft(big)), Err(Error::Limit(_))));
        let almost = "y".repeat(MAX_DRAFT_BYTES - 3);
        assert!(matches!(run(s.insert(almost)), Err(Error::Limit(_))));
        let d = s.take_composer().unwrap();
        assert_eq!((d.text.as_str(), d.cursor), ("keep", 4));
        // Exactly 40 KB is fine.
        let mut s = state(Some(draft("", 0)));
        run(s.replace_draft("x".repeat(MAX_DRAFT_BYTES))).unwrap();
    }
}
