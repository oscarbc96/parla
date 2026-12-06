//! The clear fields of a media packet and their fixed `parla-m1` encoding, the SFrame
//! metadata of design doc section 4.3. The authenticated data of a frame is the SFrame
//! header followed by these bytes (RFC 9605 section 4.4.3).
//!
//! Protobuf is not canonical and the relay re-encodes packets, so both sides rebuild this
//! encoding from parsed fields and never take metadata bytes off the wire.
//!
//! Mapping from `videocall-types` 8.0.0 `MediaPacket`: `media_type` is the enum value;
//! `key_frame` is `frame_type == "key"`; `sequence` is `audio_metadata.sequence` for audio
//! and `video_metadata.sequence` for video and screen, else 0; `video_codec` is
//! `video_metadata.codec`, else 0; `audio_format`, `audio_channels` and `audio_frames` come
//! from `audio_metadata` (`audio_number_of_channels`, `audio_number_of_frames`), else empty
//! and 0; `user_id` is the stamped sender; `heartbeat` is `heartbeat_metadata`, else all
//! false. A `u32` channel or frame count above `u16::MAX` must be refused by the caller,
//! not truncated.

use crate::error::MetadataError;

/// Format and version tag at the start of the metadata.
pub const MAGIC: &[u8; 8] = b"parla-m1";
/// Longest `audio_format`.
pub const MAX_AUDIO_FORMAT_LEN: usize = 32;
/// Longest sender `user_id`.
pub const MAX_USER_ID_LEN: usize = 128;
/// Longest encoding.
pub const MAX_METADATA_LEN: usize =
    8 + 1 + 1 + 8 + 8 + 8 + 1 + 1 + MAX_AUDIO_FORMAT_LEN + 4 + 1 + MAX_USER_ID_LEN + 4;

/// The encrypted media types, with their protobuf `MediaPacket.MediaType` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MediaKind {
    /// `VIDEO`.
    Video = 1,
    /// `AUDIO`.
    Audio = 2,
    /// `SCREEN`.
    Screen = 3,
    /// `HEARTBEAT`.
    Heartbeat = 4,
    /// Pointer and remote control events: the extension value 64, outside
    /// upstream's enum (remote control design doc section 5.1).
    Control = 64,
}

impl MediaKind {
    /// The kind for a protobuf value; other types (RTT, keyframe requests) are not
    /// encrypted.
    pub const fn from_proto(v: i32) -> Option<MediaKind> {
        match v {
            1 => Some(MediaKind::Video),
            2 => Some(MediaKind::Audio),
            3 => Some(MediaKind::Screen),
            4 => Some(MediaKind::Heartbeat),
            64 => Some(MediaKind::Control),
            _ => None,
        }
    }
}

/// `heartbeat_metadata` flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeartbeatFlags {
    /// `video_enabled`.
    pub video: bool,
    /// `audio_enabled`.
    pub audio: bool,
    /// `screen_enabled`.
    pub screen: bool,
    /// `is_speaking`.
    pub speaking: bool,
}

/// The clear, authenticated fields of one media packet (design doc section 4.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClearFields<'a> {
    /// `media_type`.
    pub media_type: MediaKind,
    /// `frame_type == "key"`.
    pub key_frame: bool,
    /// `timestamp`.
    pub timestamp: f64,
    /// `duration`.
    pub duration: f64,
    /// Audio or video sequence, else 0.
    pub sequence: u64,
    /// `video_metadata.codec`, else 0.
    pub video_codec: u8,
    /// `audio_metadata.audio_format`, else empty.
    pub audio_format: &'a str,
    /// `audio_metadata.audio_number_of_channels`, else 0.
    pub audio_channels: u16,
    /// `audio_metadata.audio_number_of_frames`, else 0.
    pub audio_frames: u16,
    /// The stamped sender (`PacketWrapper.user_id`, the same as `MediaPacket.user_id`).
    pub user_id: &'a [u8],
    /// Heartbeat flags, else all false.
    pub heartbeat: HeartbeatFlags,
}

impl ClearFields<'_> {
    /// Writes the `parla-m1` encoding into `out`, returning its length.
    pub fn encode_into(&self, out: &mut [u8; MAX_METADATA_LEN]) -> Result<usize, MetadataError> {
        let format = self.audio_format.as_bytes();
        if format.len() > MAX_AUDIO_FORMAT_LEN {
            return Err(MetadataError::AudioFormatTooLong);
        }
        if self.user_id.len() > MAX_USER_ID_LEN {
            return Err(MetadataError::UserIdTooLong);
        }
        let mut pos = 0;
        let mut put = |bytes: &[u8]| {
            out[pos..pos + bytes.len()].copy_from_slice(bytes);
            pos += bytes.len();
        };
        put(MAGIC);
        put(&[self.media_type as u8, u8::from(self.key_frame)]);
        put(&self.timestamp.to_bits().to_be_bytes());
        put(&self.duration.to_bits().to_be_bytes());
        put(&self.sequence.to_be_bytes());
        put(&[self.video_codec, format.len() as u8]);
        put(format);
        put(&self.audio_channels.to_be_bytes());
        put(&self.audio_frames.to_be_bytes());
        put(&[self.user_id.len() as u8]);
        put(self.user_id);
        let hb = self.heartbeat;
        put(&[
            u8::from(hb.video),
            u8::from(hb.audio),
            u8::from(hb.screen),
            u8::from(hb.speaking),
        ]);
        Ok(pos)
    }

    /// The `parla-m1` encoding.
    pub fn encode(&self) -> Result<Vec<u8>, MetadataError> {
        let mut buf = [0u8; MAX_METADATA_LEN];
        let len = self.encode_into(&mut buf)?;
        Ok(buf[..len].to_vec())
    }
}
