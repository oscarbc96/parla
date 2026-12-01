//! Per-message parsed rich text, kept in a bounded LRU so only rows that were
//! laid out are ever parsed and old ones are dropped.

use std::hash::{Hash, Hasher};
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::Arc;

use domain::{ContentParser, Message, MessageId, MessageTs, ProviderExt, RichText};
use lru::LruCache;

use crate::rich_text::CodeHighlights;

pub const CAPACITY: usize = 512;

/// A parse and the content it was made from. The parser reads the text and
/// the provider extension, and a provider may replace either without an
/// edit stamp, so both are kept and compared by identity: no text is
/// compared or hashed on a hit, and a kept `Arc` cannot be mistaken for a
/// new one at the same address.
struct Entry {
    edited: Option<MessageTs>,
    text: Arc<str>,
    ext: ProviderExt,
    rich: Arc<RichText>,
    /// The parse's highlighted code blocks; a new parse starts an empty one.
    code: Rc<CodeHighlights>,
}

impl Entry {
    fn is_of(&self, m: &Message) -> bool {
        Arc::ptr_eq(&self.text, &m.text) && self.ext.ptr_eq(&m.ext) && self.edited == m.edited
    }
}

pub struct RenderCache {
    cache: LruCache<MessageId, Entry>,
}

impl Default for RenderCache {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderCache {
    pub fn new() -> Self {
        Self {
            cache: LruCache::new(NonZeroUsize::new(CAPACITY).expect("non-zero")),
        }
    }

    /// Cached rich text of `m`. It parses again when the message was edited
    /// or its text or extension was replaced; the new parse takes the old
    /// one's place.
    pub fn get_or_parse(&mut self, m: &Message, p: &dyn ContentParser) -> Arc<RichText> {
        self.get_or_parse_with_code(m, p).0
    }

    /// [`Self::get_or_parse`] plus the parse's highlighted code blocks, for
    /// [`crate::RichTextCx::code`]. They live and die with the cached parse.
    pub fn get_or_parse_with_code(
        &mut self,
        m: &Message,
        p: &dyn ContentParser,
    ) -> (Arc<RichText>, Rc<CodeHighlights>) {
        if let Some(hit) = self.cache.get(&m.id)
            && hit.is_of(m)
        {
            return (hit.rich.clone(), hit.code.clone());
        }
        let rich = Arc::new(p.parse(m));
        let code = Rc::new(CodeHighlights::default());
        self.cache.put(
            m.id.clone(),
            Entry {
                edited: m.edited.clone(),
                text: m.text.clone(),
                ext: m.ext.clone(),
                rich: rich.clone(),
                code: code.clone(),
            },
        );
        (rich, code)
    }

    pub fn len(&self) -> usize {
        self.cache.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }
}

/// Hashes which text and extension `m` carries (their identity, not their
/// content), for the row signatures: a message replaced without an edit
/// stamp is laid out again, as [`RenderCache`] parses it again.
pub(crate) fn hash_content_identity(m: &Message, h: &mut impl Hasher) {
    (Arc::as_ptr(&m.text).cast::<u8>() as usize).hash(h);
    m.text.len().hash(h);
    m.ext.identity().hash(h);
}
