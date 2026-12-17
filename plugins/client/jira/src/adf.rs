//! Atlassian Document Format for what the plugin writes: plain paragraphs.
//! A blank line starts a paragraph, a single line break becomes a hard
//! break; nothing else is interpreted, so typed text is never read as
//! markup.

use serde_json::{Value, json};

/// Most characters one document carries (Jira takes 32,767).
pub const MAX_CHARS: usize = 30_000;

/// The ADF document of `text`.
pub fn doc(text: &str) -> Value {
    let text: String = text.replace("\r\n", "\n").chars().take(MAX_CHARS).collect();
    let mut content = Vec::new();
    for paragraph in text.split("\n\n") {
        let paragraph = paragraph.trim_matches('\n');
        if paragraph.trim().is_empty() {
            continue;
        }
        let mut inline = Vec::new();
        for (at, line) in paragraph.split('\n').enumerate() {
            if at > 0 {
                inline.push(json!({ "type": "hardBreak" }));
            }
            if !line.is_empty() {
                inline.push(json!({ "type": "text", "text": line }));
            }
        }
        content.push(json!({ "type": "paragraph", "content": inline }));
    }
    json!({ "type": "doc", "version": 1, "content": content })
}
