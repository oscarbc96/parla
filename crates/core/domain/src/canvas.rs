use std::sync::Arc;

use crate::ids::FileId;
use crate::rich::RichText;

/// A canvas document, read-only.
#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    pub id: FileId,
    pub title: Arc<str>,
    pub body: RichText,
    /// Link to the canvas in the provider's own client.
    pub web_url: Option<Arc<str>>,
}
