//! The buffer sizes of every WebSocket upgrade (server spec section 12,
//! "Per idle socket").
//!
//! tungstenite allocates the read buffer when the socket is created and
//! defaults it to 128 KiB; for an idle socket that is most of its memory. A
//! frame is assembled past the read buffer, which only bounds one `read`, so
//! a few kilobytes are enough for every message the routes allow
//! (`max_message_size` and `max_frame_size` remain the limits of a message).
//!
//! Writes are sized 0, which means each message is written out as soon as it
//! is queued: no 128 KiB threshold buffer for a busy socket to keep, and no
//! delay before the write reaches the stream.

use axum::extract::ws::WebSocketUpgrade;

/// The read buffer of the event, media and guest sockets. The event socket
/// accepts messages up to 64 KiB and the media route up to a packet of 1 MiB
/// by default; both are read in chunks of this size.
pub(crate) const READ_BUFFER: usize = 8 * 1024;

/// The target size of the write buffer: 0 writes each message eagerly.
pub(crate) const WRITE_BUFFER: usize = 0;

/// Applies [`READ_BUFFER`] and [`WRITE_BUFFER`] to an upgrade. The route
/// still sets its own message and frame limits.
pub(crate) fn small_buffers(upgrade: WebSocketUpgrade) -> WebSocketUpgrade {
    upgrade
        .read_buffer_size(READ_BUFFER)
        .write_buffer_size(WRITE_BUFFER)
}
