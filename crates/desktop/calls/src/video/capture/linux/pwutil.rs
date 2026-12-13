//! PipeWire helpers the screen and the camera streams share: stream
//! parameter serialization, the buffer header's capture time, the
//! newest-buffer dequeue loop and a few protocol constants.

use std::io::Cursor;

use pipewire as pw;
use pw::spa;
use pw::spa::param::ParamType;
use pw::spa::pod::serialize::PodSerializer;
use pw::spa::pod::{Property, Value};
use pw::spa::sys::{SPA_META_Header, SPA_PARAM_META_size, SPA_PARAM_META_type};
use pw::spa::utils::SpaTypes;
use pw::stream::Stream;

use crate::video::VideoError;

/// `spa_chunk.flags` bit: the producer marked the buffer unusable.
pub const CHUNK_CORRUPTED: i32 = 1;
/// The id of the core proxy, and the error a vanished remote reports.
pub const CORE_ID: u32 = 0;
pub const EPIPE: i32 = 32;

/// The producer's capture time in microseconds, from the header meta.
///
/// # Safety
/// `buffer` points to a live `spa_buffer`.
pub unsafe fn header_pts_us(buffer: *mut spa::sys::spa_buffer) -> Option<u64> {
    // SAFETY: the metas array has `n_metas` entries while the buffer lives.
    unsafe {
        for i in 0..(*buffer).n_metas as usize {
            let meta = &*(*buffer).metas.add(i);
            if meta.type_ == SPA_META_Header
                && !meta.data.is_null()
                && meta.size as usize >= std::mem::size_of::<spa::sys::spa_meta_header>()
            {
                let header = &*(meta.data as *const spa::sys::spa_meta_header);
                return u64::try_from(header.pts)
                    .ok()
                    .filter(|&p| p > 0)
                    .map(|p| p / 1000);
            }
        }
    }
    None
}

/// Hands `use_newest` the newest queued buffer and queues it back after;
/// older ones are stale for live video and go straight back. Nothing is
/// called when no buffer is waiting. The pointer is valid only inside the
/// call.
pub fn with_newest_buffer(stream: &Stream, use_newest: impl FnOnce(*mut pw::sys::pw_buffer)) {
    // SAFETY: buffers come from this stream and each one dequeued is queued
    // back exactly once.
    unsafe {
        let mut newest: *mut pw::sys::pw_buffer = std::ptr::null_mut();
        loop {
            let next = stream.dequeue_raw_buffer();
            if next.is_null() {
                break;
            }
            if !newest.is_null() {
                stream.queue_raw_buffer(newest);
            }
            newest = next;
        }
        if newest.is_null() {
            return;
        }
        use_newest(newest);
        stream.queue_raw_buffer(newest);
    }
}

pub fn serialize(object: spa::pod::Object) -> Result<Vec<u8>, VideoError> {
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .map(|(cursor, _)| cursor.into_inner())
        .map_err(|e| VideoError::Source(format!("PipeWire stream parameters: {e:?}")))
}

/// Asks the producer for a buffer meta of `type_` of `size` bytes: the
/// header (the capture time) or the video crop.
pub fn meta_param(type_: u32, size: usize) -> Result<Vec<u8>, VideoError> {
    serialize(spa::pod::object!(
        SpaTypes::ObjectParamMeta,
        ParamType::Meta,
        Property::new(SPA_PARAM_META_type, Value::Id(spa::utils::Id(type_))),
        Property::new(SPA_PARAM_META_size, Value::Int(size as i32)),
    ))
}
