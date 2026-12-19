//! Opus encoder tuned for files (the clip recorder), not for a live call:
//! music-capable `Audio` mode, 64 kbps, no forward error correction, 20 ms
//! frames. Shares the frame size and rate with the call codec.

use opus::{Application, Bitrate, Channels, Encoder};

use crate::native::{FRAME_SAMPLES, SAMPLE_RATE};

/// Largest Opus packet the format allows.
const MAX_PACKET: usize = 1275;

/// File Opus encoder: mono 48 kHz, 960-sample frames.
pub struct FileEncoder {
    enc: Encoder,
    pre_skip: u16,
}

impl FileEncoder {
    pub fn new() -> Result<Self, opus::Error> {
        let mut enc = Encoder::new(SAMPLE_RATE, Channels::Mono, Application::Audio)?;
        enc.set_bitrate(Bitrate::Bits(64_000))?;
        enc.set_inband_fec(false)?;
        enc.set_packet_loss_perc(0)?;
        let pre_skip = u16::try_from(enc.get_lookahead()?.max(0)).unwrap_or(u16::MAX);
        Ok(Self { enc, pre_skip })
    }

    /// Samples the decoder must drop at the start (the encoder lookahead),
    /// for the `dOps` pre-skip.
    pub fn pre_skip(&self) -> u16 {
        self.pre_skip
    }

    /// Encodes one [`FRAME_SAMPLES`] frame.
    pub fn encode(&mut self, pcm: &[f32]) -> Result<Vec<u8>, opus::Error> {
        debug_assert_eq!(pcm.len(), FRAME_SAMPLES);
        self.enc.encode_vec_float(pcm, MAX_PACKET)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::FrameDecoder;

    fn sine(frames: usize) -> Vec<f32> {
        (0..frames * FRAME_SAMPLES)
            .map(|i| 0.3 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin())
            .collect()
    }

    #[test]
    fn one_second_of_sine_encodes_and_decodes() {
        let mut enc = FileEncoder::new().unwrap();
        assert!(enc.pre_skip() > 0, "pre_skip {}", enc.pre_skip());
        let mut dec = FrameDecoder::new().unwrap();
        let mut buf = vec![0.0; 5760];
        let pcm = sine(50);
        let mut decoded = 0usize;
        let mut peak = 0.0f32;
        for frame in pcm.chunks(FRAME_SAMPLES) {
            let packet = enc.encode(frame).unwrap();
            assert!(!packet.is_empty());
            let n = dec.decode(&packet, &mut buf).unwrap();
            decoded += n;
            peak = peak.max(buf[..n].iter().fold(0.0, |m, s| m.max(s.abs())));
        }
        assert_eq!(decoded, 50 * FRAME_SAMPLES);
        assert!(peak > 0.1, "peak {peak}");
    }
}
