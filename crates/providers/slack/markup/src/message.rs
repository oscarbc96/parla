//! Combine message text, blocks and attachments.

use domain::{Block, RichText};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::attachments::attachments_from_value;
use crate::blocks::{Ctx, blocks_from_value};
use crate::mrkdwn;

/// `text` is Slack's notification fallback: when the blocks render anything
/// supported, only the blocks show; otherwise `text` renders. Attachments
/// follow either way. A huddle `room` prepends its card.
pub fn parse_message(
    text: &str,
    blocks: Option<&RawValue>,
    attachments: Option<&RawValue>,
    room: Option<&RawValue>,
) -> RichText {
    parse_message_from(text, blocks, attachments, room, None, None)
}

/// [`parse_message`] for a message sent by the app `bot_id`: its controls
/// carry it (and `bot_team_id`, its team), so a press can name the app.
pub fn parse_message_from(
    text: &str,
    blocks: Option<&RawValue>,
    attachments: Option<&RawValue>,
    room: Option<&RawValue>,
    bot_id: Option<&str>,
    bot_team_id: Option<&str>,
) -> RichText {
    combine(
        || mrkdwn::parse(text),
        blocks,
        attachments,
        room,
        bot_id,
        bot_team_id,
    )
}

/// [`parse_message`] with the text parsed only when the blocks do not replace it.
pub(crate) fn combine(
    text: impl FnOnce() -> RichText,
    blocks: Option<&RawValue>,
    attachments: Option<&RawValue>,
    room: Option<&RawValue>,
    bot_id: Option<&str>,
    bot_team_id: Option<&str>,
) -> RichText {
    let parsed = |r: &RawValue| serde_json::from_str::<Value>(r.get()).ok();
    let from_blocks = blocks
        .and_then(parsed)
        .map(|b| blocks_from_value(&b, &Ctx::message(bot_id, bot_team_id)))
        .unwrap_or_default();
    let renders = from_blocks
        .iter()
        .any(|b| !matches!(b, Block::Unsupported { .. }));
    let card = room
        .and_then(parsed)
        .and_then(|r| crate::calls::huddle_card(&r));
    let mut out = if renders {
        from_blocks
    } else {
        let mut o = text().blocks.to_vec();
        o.extend(from_blocks);
        o
    };
    if let Some(c) = card {
        out.insert(0, Block::Call(c));
    }
    if let Some(a) = attachments.and_then(parsed) {
        out.extend(attachments_from_value(&a, bot_id, bot_team_id));
    }
    RichText {
        blocks: crate::tidy::blocks(out).into(),
    }
}
