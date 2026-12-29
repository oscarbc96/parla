//! The `call-video` scenario: the video of a two-person call without a
//! network. A looped H.264 clip stands for the other camera and goes through
//! the real receiver; looped frames stand for the own camera and go through
//! the real sender, self view included. Both tiles are painted by the call
//! window's stage in a window of their own.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use calls::frames::{TileKey, VideoFrames, VideoKind};
use calls::video::{
    CAMERA_FPS, CAMERA_HEIGHT, CAMERA_WIDTH, EncoderSettings, FrameTx, I420Frame, VideoError,
    VideoInput, VideoReceiver, VideoSender, VideoSource, system_codecs, test_pattern,
};
use components::{VideoPicture, VideoStageModel, VideoTileModel, video_stage};
use futures::StreamExt as _;
use gpui::{
    AppContext as _, AsyncApp, Context, IntoElement, Render, SharedString, Task, Window,
    WindowHandle, WindowOptions,
};
use settings_window::video_picture;

const REMOTE: (u32, u32, u32) = (1280, 720, 30);
/// Frames in each loop; the clip starts with a keyframe.
const LOOP: u64 = 30;

/// Repeats prepared frames at `fps`, so making them is not measured.
struct LoopSource {
    frames: Vec<I420Frame>,
    fps: u32,
}

impl VideoSource for LoopSource {
    fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
        let (frames, fps) = (std::mem::take(&mut self.frames), self.fps);
        std::thread::spawn(move || {
            let start = Instant::now();
            for (n, frame) in (0u32..).zip(frames.iter().cycle()) {
                let mut frame = frame.clone();
                frame.timestamp_us = start.elapsed().as_micros() as u64;
                if !out.send(frame) {
                    break;
                }
                let next = Duration::from_secs(1) * (n + 1) / fps;
                std::thread::sleep(next.saturating_sub(start.elapsed()));
            }
        });
        Ok(())
    }
}

/// What happened since the start.
#[derive(Clone, Copy, Default)]
pub struct Counts {
    /// Pictures of the other camera decoded.
    pub decoded: u64,
    /// Pictures of both cameras the stage took.
    pub pictures: u64,
    /// Times the stage was drawn.
    pub renders: u64,
}

/// The call window's stage over two tiles.
struct Stage {
    tiles: [(SharedString, TileKey); 2],
    pictures: HashMap<SharedString, VideoPicture>,
    frames: Arc<VideoFrames>,
    counts: Counts,
    _wake: Task<()>,
}

impl Stage {
    fn new(frames: Arc<VideoFrames>, remote: TileKey, cx: &mut Context<Self>) -> Self {
        let mut wake = frames.subscribe();
        Self {
            tiles: [("remote".into(), remote), ("own".into(), TileKey::own())],
            pictures: HashMap::new(),
            frames,
            counts: Counts::default(),
            _wake: cx.spawn(async move |this, cx| {
                while wake.next().await.is_some() {
                    if this.update(cx, |s, cx| s.take(cx)).is_err() {
                        break;
                    }
                }
            }),
        }
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        self.frames.begin_read();
        for (id, key) in &self.tiles {
            let Some(picture) = self.frames.take(key).and_then(video_picture) else {
                continue;
            };
            let old = self.pictures.insert(id.clone(), picture);
            if let Some(image) = old.and_then(VideoPicture::into_image) {
                cx.drop_image(image, None);
            }
            self.counts.pictures += 1;
        }
        cx.notify();
    }
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.counts.renders += 1;
        let tile = |(id, _): &(SharedString, TileKey)| VideoTileModel {
            id: id.clone(),
            name: id.clone(),
            speaking: false,
            own: id == "own",
            muted: false,
            camera: true,
            avatar: None,
            face_name: None,
        };
        let model = VideoStageModel {
            cameras: self.tiles.iter().map(tile).collect(),
            fill: true,
            ..VideoStageModel::default()
        };
        let pictures = &self.pictures;
        video_stage(
            model.content(cx),
            |id| pictures.get(id).cloned(),
            window.viewport_size(),
            cx,
        )
    }
}

/// The running call; dropping it ends the threads.
pub struct CallVideo {
    window: WindowHandle<Stage>,
    receiver: Arc<Mutex<VideoReceiver>>,
    _sender: VideoSender,
    _remote: Task<()>,
}

impl CallVideo {
    pub async fn start(cx: &mut AsyncApp) -> Result<Self, String> {
        let text = |e: VideoError| e.to_string();
        let codecs = system_codecs(Path::new(""), false).ok_or("no H.264 codec on this machine")?;
        let (width, height, fps) = REMOTE;
        let mut encoder = codecs
            .encoder(EncoderSettings {
                width,
                height,
                fps,
                bitrate_kbps: 2_000,
            })
            .map_err(text)?;
        let mut clip = Vec::new();
        for n in 0..LOOP {
            let frame = test_pattern(width, height, n);
            let at = n * 1_000_000 / u64::from(fps) + 1;
            clip.extend(encoder.encode(&frame, at, n == 0).map_err(text)?);
        }
        drop(encoder);

        let frames = Arc::new(VideoFrames::default());
        let remote = TileKey::new("remote", VideoKind::Camera);
        frames.set_visible(&remote, true);
        frames.set_visible(&TileKey::own(), true);
        let (shared, key) = (frames.clone(), remote.clone());
        let window = cx
            .update(|cx| {
                cx.activate(true);
                cx.open_window(WindowOptions::default(), |_, cx| {
                    cx.new(|cx| Stage::new(shared, key, cx))
                })
            })
            .await
            .map_err(|e| e.to_string())?;
        let receiver =
            VideoReceiver::start(codecs.clone(), frames.clone(), Box::new(|_| {})).map_err(text)?;
        let receiver = Arc::new(Mutex::new(receiver));
        let own = (0..LOOP)
            .map(|n| test_pattern(CAMERA_WIDTH, CAMERA_HEIGHT, n))
            .collect();
        let sender = VideoSender::start(
            VideoInput {
                open: Box::new(move |_| {
                    let source = LoopSource {
                        frames: own,
                        fps: CAMERA_FPS,
                    };
                    Ok((Box::new(source), CAMERA_WIDTH, CAMERA_HEIGHT))
                }),
                fps: CAMERA_FPS,
                kbps: 600,
            },
            codecs,
            Some((frames, TileKey::own())),
            Box::new(|_| {}),
        )
        .map_err(text)?;
        let (push, executor) = (receiver.clone(), cx.background_executor().clone());
        let remote = cx.background_executor().spawn(async move {
            let start = Instant::now();
            for (n, picture) in (0u32..).zip(clip.iter().cycle()) {
                push.lock().unwrap_or_else(PoisonError::into_inner).push(
                    &remote,
                    picture.data.clone(),
                    true,
                );
                let next = Duration::from_secs(1) * (n + 1) / fps;
                executor.timer(next.saturating_sub(start.elapsed())).await;
            }
        });
        Ok(Self {
            window,
            receiver,
            _sender: sender,
            _remote: remote,
        })
    }

    pub fn counts(&self, cx: &mut AsyncApp) -> Counts {
        let receiver = self.receiver.lock().unwrap_or_else(PoisonError::into_inner);
        let stage = self.window.update(cx, |s, _, _| s.counts);
        Counts {
            decoded: receiver.stats().frames_decoded,
            ..stage.unwrap_or_default()
        }
    }
}
