//! AAC in an `.m4a`: `AVAssetWriter` with one audio input that encodes the
//! mono 48 kHz float PCM it is handed.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterStatus, AVFileTypeAppleM4A, AVMediaTypeAudio,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked,
    kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMAudioFormatDescriptionCreate, CMAudioSampleBufferCreateReadyWithPacketDescriptions,
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime, kCMBlockBufferAssureMemoryNowFlag,
};
use objc2_foundation::{NSDictionary, NSKeyValueObservingOptions, NSNumber, NSString, NSURL};

use super::{READY_WAIT, ReadyGate};
use crate::native::SAMPLE_RATE;

/// AAC bit rate: plenty for one voice.
const BIT_RATE: u32 = 64_000;

/// How long `finish` waits for the file to close.
const FINISH_WAIT: Duration = Duration::from_secs(10);

/// The input property whose changes wake a waiting append.
const READY_KEY: &str = "readyForMoreMediaData";

struct ReadyIvars {
    gate: Arc<ReadyGate>,
}

define_class!(
    // Key-value observer of the input's readiness: wakes the append waiting
    // on the gate, instead of polling the property.
    #[unsafe(super(NSObject))]
    #[name = "ParlaClipReadyObserver"]
    #[ivars = ReadyIvars]
    struct ReadyObserver;

    impl ReadyObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(
            &self,
            _key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSString, AnyObject>>,
            _context: *mut c_void,
        ) {
            self.ivars().gate.signal(|| {});
        }
    }
);

pub struct M4aWriter {
    path: PathBuf,
    gate: Arc<ReadyGate>,
    observer: Retained<ReadyObserver>,
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    format: CFRetained<CMFormatDescription>,
    /// Samples written, the next buffer's presentation time.
    written: i64,
}

fn time(samples: i64) -> CMTime {
    // SAFETY: a plain value constructor.
    unsafe { CMTime::new(samples, SAMPLE_RATE as i32) }
}

fn describe(e: &objc2_foundation::NSError) -> String {
    e.localizedDescription().to_string()
}

/// The encoder's settings: AAC, mono, 48 kHz.
fn settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    // The AVFAudio key constants are these strings.
    let keys = [
        NSString::from_str("AVFormatIDKey"),
        NSString::from_str("AVSampleRateKey"),
        NSString::from_str("AVNumberOfChannelsKey"),
        NSString::from_str("AVEncoderBitRateKey"),
    ];
    let format = NSNumber::numberWithUnsignedInt(kAudioFormatMPEG4AAC);
    let rate = NSNumber::numberWithDouble(f64::from(SAMPLE_RATE));
    let channels = NSNumber::numberWithUnsignedInt(1);
    let bits = NSNumber::numberWithUnsignedInt(BIT_RATE);
    let keys: [&NSString; 4] = [&keys[0], &keys[1], &keys[2], &keys[3]];
    let values: [&AnyObject; 4] = [&format, &rate, &channels, &bits];
    NSDictionary::from_slices(&keys, &values)
}

/// Mono 48 kHz packed float PCM, what the writer is handed.
fn pcm_format() -> Result<CFRetained<CMFormatDescription>, String> {
    let asbd = AudioStreamBasicDescription {
        mSampleRate: f64::from(SAMPLE_RATE),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 4,
        mFramesPerPacket: 1,
        mBytesPerFrame: 4,
        mChannelsPerFrame: 1,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    let mut out: *const CMFormatDescription = ptr::null();
    // SAFETY: a valid description and output pointer; no layout or cookie.
    let status = unsafe {
        CMAudioFormatDescriptionCreate(
            None,
            NonNull::from(&asbd),
            0,
            ptr::null(),
            0,
            ptr::null(),
            None,
            NonNull::from(&mut out),
        )
    };
    match NonNull::new(out.cast_mut()) {
        // SAFETY: a fresh +1 description returned by the call above.
        Some(d) if status == 0 => Ok(unsafe { CFRetained::from_raw(d) }),
        _ => Err(format!("audio format description failed ({status})")),
    }
}

impl M4aWriter {
    pub fn create(path: &Path) -> Result<Self, String> {
        // The writer refuses a file that exists.
        let _ = std::fs::remove_file(path);
        let path_str = path
            .to_str()
            .ok_or_else(|| "clip path is not UTF-8".to_string())?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(path_str));
        // SAFETY: framework constants.
        let (file_type, audio) = unsafe { (AVFileTypeAppleM4A, AVMediaTypeAudio) };
        let (Some(file_type), Some(audio)) = (file_type, audio) else {
            return Err("AVFoundation has no m4a file type".into());
        };
        let format = pcm_format()?;
        let settings = settings();
        let made = objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
            // SAFETY: the documented setup sequence; an Objective-C exception
            // (settings the encoder refuses) is caught here.
            unsafe {
                let writer = AVAssetWriter::assetWriterWithURL_fileType_error(&url, file_type)
                    .map_err(|e| describe(&e))?;
                let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                    audio,
                    Some(&settings),
                );
                input.setExpectsMediaDataInRealTime(true);
                if !writer.canAddInput(&input) {
                    return Err("the audio input cannot join the writer".to_string());
                }
                writer.addInput(&input);
                if !writer.startWriting() {
                    return Err(writer
                        .error()
                        .map(|e| describe(&e))
                        .unwrap_or_else(|| "the writer did not start".into()));
                }
                writer.startSessionAtSourceTime(time(0));
                Ok((writer, input))
            }
        }));
        let (writer, input) = match made {
            Ok(r) => r?,
            Err(_) => return Err("AVAssetWriter raised an exception".into()),
        };
        let gate = Arc::new(ReadyGate::default());
        let observer = ReadyObserver::alloc().set_ivars(ReadyIvars { gate: gate.clone() });
        // SAFETY: `init` of NSObject.
        let observer: Retained<ReadyObserver> = unsafe { msg_send![super(observer), init] };
        let key = NSString::from_str(READY_KEY);
        // SAFETY: KVO registration on a live input; `Drop` removes it before
        // the observer or the input goes.
        unsafe {
            let _: () = msg_send![
                &*input,
                addObserver: &*observer,
                forKeyPath: &*key,
                options: NSKeyValueObservingOptions::New,
                context: ptr::null_mut::<c_void>()
            ];
        }
        Ok(Self {
            path: path.to_path_buf(),
            gate,
            observer,
            writer,
            input,
            format,
            written: 0,
        })
    }

    fn failure(&self) -> String {
        // SAFETY: a property read.
        unsafe { self.writer.error() }
            .map(|e| describe(&e))
            .unwrap_or_else(|| "the writer failed".into())
    }

    fn sample_buffer(&self, pcm: &[f32]) -> Result<CFRetained<CMSampleBuffer>, String> {
        let bytes = std::mem::size_of_val(pcm);
        let mut block: *mut CMBlockBuffer = ptr::null_mut();
        // SAFETY: a new block the framework allocates now, and a valid
        // output pointer.
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                ptr::null_mut(),
                bytes,
                None,
                ptr::null(),
                0,
                bytes,
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            )
        };
        let Some(block) = NonNull::new(block).filter(|_| status == 0) else {
            return Err(format!("block buffer failed ({status})"));
        };
        // SAFETY: a fresh +1 block buffer returned by the call above.
        let block = unsafe { CFRetained::from_raw(block) };
        // SAFETY: `pcm` is `bytes` long and the block holds `bytes`.
        let status = unsafe {
            CMBlockBuffer::replace_data_bytes(NonNull::from(pcm).cast(), &block, 0, bytes)
        };
        if status != 0 {
            return Err(format!("block buffer copy failed ({status})"));
        }
        let mut sample: *mut CMSampleBuffer = ptr::null_mut();
        // SAFETY: the block holds `pcm.len()` packets of the PCM format.
        let status = unsafe {
            CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                None,
                &block,
                &self.format,
                pcm.len() as isize,
                time(self.written),
                ptr::null(),
                NonNull::from(&mut sample),
            )
        };
        match NonNull::new(sample) {
            // SAFETY: a fresh +1 sample buffer returned by the call above.
            Some(s) if status == 0 => Ok(unsafe { CFRetained::from_raw(s) }),
            _ => Err(format!("sample buffer failed ({status})")),
        }
    }
}

impl super::ClipWriter for M4aWriter {
    fn append(&mut self, pcm: &[f32]) -> Result<(), String> {
        if pcm.is_empty() {
            return Ok(());
        }
        // SAFETY: property reads.
        if unsafe { self.writer.status() } != AVAssetWriterStatus::Writing {
            return Err(self.failure());
        }
        let buffer = self.sample_buffer(pcm)?;
        let input = &self.input;
        // SAFETY (closure): a property read.
        if !self
            .gate
            .wait_until(|| unsafe { input.isReadyForMoreMediaData() }, READY_WAIT)
        {
            return Err("the encoder fell behind".into());
        }
        // SAFETY: a ready input and a sample buffer of its format.
        if !unsafe { self.input.appendSampleBuffer(&buffer) } {
            return Err(self.failure());
        }
        self.written += pcm.len() as i64;
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move || {
            let _ = tx.send(());
        });
        // SAFETY: the documented end of a writing session; the block is
        // copied by the callee.
        unsafe {
            self.input.markAsFinished();
            self.writer.endSessionAtSourceTime(time(self.written));
            self.writer.finishWritingWithCompletionHandler(&done);
        }
        rx.recv_timeout(FINISH_WAIT)
            .map_err(|_| "the file did not close in time".to_string())?;
        // SAFETY: a property read.
        if unsafe { self.writer.status() } == AVAssetWriterStatus::Completed {
            Ok(())
        } else {
            Err(self.failure())
        }
    }

    fn cancel(self: Box<Self>) {
        // SAFETY: cancelling a writer that is writing (or done) is allowed.
        unsafe {
            if self.writer.status() == AVAssetWriterStatus::Writing {
                self.writer.cancelWriting();
            }
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for M4aWriter {
    fn drop(&mut self) {
        let key = NSString::from_str(READY_KEY);
        // SAFETY: removes the registration made in `create`.
        unsafe {
            let _: () = msg_send![
                &*self.input,
                removeObserver: &*self.observer,
                forKeyPath: &*key
            ];
        }
    }
}
