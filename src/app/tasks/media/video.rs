//! ffmpeg video playback and single-frame seeks on the same media clock.

use std::{
    fs::File,
    io::{self, Read, Seek as _},
    path::Path,
    process::{Child, ChildStdout, Command, Output, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail};
use futures::{SinkExt as _, StreamExt as _, channel::mpsc, executor::block_on};
use gpui_kit::*;
use serde::Deserialize;
use tempfile::TempPath;

use super::{Content, Media};
use crate::app::temp_file::write_private_file;

const VIDEO_FPS: u32 = 15;
const VIDEO_MAX_WIDTH: u32 = 854;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Speed {
    Quarter,
    Half,
    Normal,
}

impl Speed {
    pub(super) const ALL: [Self; 3] = [Self::Quarter, Self::Half, Self::Normal];

    pub(super) fn control(self) -> (&'static str, &'static str) {
        match self {
            Self::Quarter => ("media-speed-0.25", "0.25×"),
            Self::Half => ("media-speed-0.5", "0.5×"),
            Self::Normal => ("media-speed-1", "1×"),
        }
    }

    fn rate(self) -> f64 {
        match self {
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::Normal => 1.,
        }
    }

    fn frame_interval(self) -> Duration {
        Duration::from_secs_f64(seconds_at(1) / self.rate())
    }

    fn audio_filter(self) -> Option<&'static str> {
        match self {
            // atempo cannot slow down by more than half in a single stage.
            Self::Quarter => Some("atempo=0.5,atempo=0.5"),
            Self::Half => Some("atempo=0.5"),
            Self::Normal => None,
        }
    }
}

pub(super) struct Video {
    file: TempPath,
    pub(super) frame: Arc<RenderImage>,
    pub(super) has_sound: bool,
    pub(super) duration: f64,
    /// Source time of the displayed frame, in 1/VIDEO_FPS units.
    pub(super) position: u32,
    pub(super) speed: Speed,
    playback: Option<Playback>,
    preview: Option<Task<()>>,
}

impl Video {
    pub(super) fn last_position(&self) -> u32 {
        (self.duration * f64::from(VIDEO_FPS)).ceil() as u32 - 1
    }

    pub(super) fn is_playing(&self) -> bool {
        self.playback.is_some()
    }

    fn preview(&mut self, cx: &mut Context<Media>) {
        let mut command =
            async_process::Command::from(frame_decoder(&self.file, self.position, Frames::Preview));
        let output = command.kill_on_drop(true).output();
        let renderer = cx.svg_renderer();
        let decoded = cx.background_executor().spawn(async move {
            decode_preview(output.await.context("could not run ffmpeg")?, renderer)
        });
        self.preview = Some(cx.spawn(async move |media, cx| {
            let decoded = decoded.await;
            let _ = media.update(cx, |media, cx| match decoded {
                Ok(frame) => media.show_frame(frame, cx),
                Err(err) => media.fail(err, cx),
            });
        }));
    }

    fn play(&mut self, cx: &mut Context<Media>) -> Result<()> {
        self.preview = None;
        self.playback = Some(spawn_playback(self, cx)?);
        Ok(())
    }
}

impl Media {
    pub(super) fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        let Content::Video(video) = &mut self.content else {
            return;
        };
        if video.playback.take().is_none()
            && let Err(err) = video.play(cx)
        {
            self.fail(err, cx);
        }
        cx.notify();
    }

    pub(super) fn seek_to(&mut self, position: u32, cx: &mut Context<Self>) {
        let Content::Video(video) = &mut self.content else {
            return;
        };
        let was_playing = video.playback.take().is_some();
        video.position = position.min(video.last_position());
        if was_playing {
            if let Err(err) = video.play(cx) {
                self.fail(err, cx);
            }
        } else {
            video.preview(cx);
        }
        cx.notify();
    }

    pub(super) fn set_speed(&mut self, speed: Speed, cx: &mut Context<Self>) {
        let Content::Video(video) = &mut self.content else {
            return;
        };
        if speed == video.speed {
            return;
        }
        video.speed = speed;
        if video.playback.take().is_some()
            && let Err(err) = video.play(cx)
        {
            self.fail(err, cx);
        }
        cx.notify();
    }

    fn show_playback_frame(
        &mut self,
        frame: Arc<RenderImage>,
        position: u32,
        first: bool,
        cx: &mut Context<Self>,
    ) {
        let Content::Video(video) = &mut self.content else {
            return;
        };
        video.position = position;
        if first {
            // The sound device paces the tempo-adjusted output. Start it with the first picture.
            let sound = start_sound(video);
            if let Some(playback) = &mut video.playback {
                playback.sound = sound;
            }
        }
        self.show_frame(frame, cx);
    }

    fn show_frame(&mut self, frame: Arc<RenderImage>, cx: &mut Context<Self>) {
        if let Content::Video(video) = &mut self.content {
            self.retired
                .push(std::mem::replace(&mut video.frame, frame));
            cx.notify();
        }
    }

    /// The picture stream ended: rewind, or report why ffmpeg stopped.
    fn finish_playback(&mut self, cx: &mut Context<Self>) {
        let Content::Video(video) = &mut self.content else {
            return;
        };
        let Some(mut playback) = video.playback.take() else {
            return;
        };
        let error = match playback.picture.wait() {
            Ok(status) if status.success() => None,
            Ok(_) => Some(ffmpeg_error(&mut playback.errors)),
            Err(err) => Some(err.into()),
        };
        drop(playback);
        if let Some(err) = error {
            self.fail(err, cx);
        } else {
            self.seek_to(0, cx);
        }
    }
}

/// The ffmpeg processes of a playing video. Dropping it stops them.
struct Playback {
    picture: Child,
    sound: Option<Child>,
    errors: File,
    _frames: Task<()>,
}

impl Drop for Playback {
    fn drop(&mut self) {
        for child in std::iter::once(&mut self.picture).chain(&mut self.sound) {
            if let Err(err) = child.kill().and_then(|()| child.wait().map(drop)) {
                log::warn!("Could not stop ffmpeg: {err}");
            }
        }
    }
}

pub(super) fn load_video(bytes: &[u8], renderer: SvgRenderer) -> Result<Video> {
    // ffmpeg must seek in most video files, so it cannot read them from a pipe.
    let file = write_private_file(&std::env::temp_dir(), "pi-media-", "video", bytes)?;
    let probe = probe(&file)?;
    let duration = probe.video_duration()?;
    let poster = frame_decoder(&file, 0, Frames::Preview)
        .output()
        .context("could not run ffmpeg")?;
    Ok(Video {
        has_sound: probe
            .streams
            .iter()
            .any(|stream| stream.codec_type == "audio"),
        duration,
        file,
        frame: decode_preview(poster, renderer)?,
        position: 0,
        speed: Speed::Normal,
        playback: None,
        preview: None,
    })
}

#[derive(Deserialize)]
struct Probe {
    streams: Vec<ProbeStream>,
    format: ProbeFormat,
}

#[derive(Deserialize)]
struct ProbeStream {
    codec_type: String,
    duration: Option<String>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
}

impl Probe {
    fn video_duration(&self) -> Result<f64> {
        let video = self
            .streams
            .iter()
            .find(|stream| stream.codec_type == "video")
            .context("the file has no video stream")?;
        // Matroska can report the duration only on the container.
        [video.duration.as_deref(), self.format.duration.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(|duration| duration.parse::<f64>().ok())
            .find(|duration| duration.is_finite() && *duration > 0.)
            .context("ffprobe did not report a video duration")
    }
}

fn probe(file: &Path) -> Result<Probe> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,duration:format=duration",
            "-of",
            "json",
        ])
        .arg(file)
        .output()
        .context("could not run ffprobe")?;
    if !output.status.success() {
        bail!(
            "ffprobe: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    serde_json::from_slice(&output.stdout).context("could not read ffprobe output")
}

pub(super) fn seconds_at(position: u32) -> f64 {
    f64::from(position) / f64::from(VIDEO_FPS)
}

fn ffmpeg(file: &Path, position: u32, input_options: &[&str]) -> Command {
    let mut command = Command::new("ffmpeg");
    command
        .args(["-v", "error", "-nostdin"])
        .args(input_options);
    // Container timestamps can round a frame down to a whole millisecond.
    let millis = u64::from(position) * 1000 / u64::from(VIDEO_FPS);
    command
        .args(["-ss", &format!("{millis}ms"), "-i"])
        .arg(file)
        .stdin(Stdio::null());
    command
}

enum Frames {
    Preview,
    Playback,
}

/// Writes BMP frames to its output. Each one carries its own size.
fn frame_decoder(file: &Path, position: u32, frames: Frames) -> Command {
    // Keep the frame that spans the seek point. Discarding earlier timestamps
    // before resampling leaves no picture when seeking into the final frame.
    let mut command = ffmpeg(file, position, &["-noaccurate_seek"]);
    let filter =
        format!("fps={VIDEO_FPS}:start_time=0:round=up,scale='min({VIDEO_MAX_WIDTH},iw)':-2");
    if matches!(frames, Frames::Preview) {
        command.args(["-frames:v", "1"]);
    }
    command.args([
        "-map",
        "0:v:0",
        "-vf",
        &filter,
        "-c:v",
        "bmp",
        "-f",
        "image2pipe",
        "-",
    ]);
    command
}

pub(super) fn sound_decoder(file: &Path, position: u32, speed: Speed) -> Command {
    let mut command = ffmpeg(file, position, &[]);
    command.args(["-map", "0:a:0", "-vn"]);
    if let Some(filter) = speed.audio_filter() {
        command.args(["-af", filter]);
    }
    command
}

fn spawn_playback(video: &Video, cx: &mut Context<Media>) -> Result<Playback> {
    // A file, because nothing drains a pipe while the frames are read.
    let errors = tempfile::tempfile()?;
    let mut picture = frame_decoder(&video.file, video.position, Frames::Playback)
        .stderr(errors.try_clone()?)
        .stdout(Stdio::piped())
        .spawn()
        .context("could not run ffmpeg")?;
    let output = picture.stdout.take().context("ffmpeg has no output")?;
    let frames = read_frames(output, cx.svg_renderer(), video.speed.frame_interval());
    Ok(Playback {
        picture,
        sound: None,
        errors,
        _frames: show_frames(frames, video.position, cx),
    })
}

/// A machine without a sound server still shows the picture.
fn start_sound(video: &Video) -> Option<Child> {
    if !video.has_sound {
        return None;
    }
    let output = if cfg!(target_os = "macos") {
        ["-f", "audiotoolbox", "-"]
    } else {
        ["-f", "pulse", "Pi Desktop"]
    };
    sound_decoder(&video.file, video.position, video.speed)
        .args(output)
        .stdout(Stdio::null())
        .spawn()
        .inspect_err(|err| log::warn!("Could not play the sound of a video: {err}"))
        .ok()
}

fn show_frames(
    mut frames: mpsc::Receiver<Result<Arc<RenderImage>>>,
    start: u32,
    cx: &mut Context<Media>,
) -> Task<()> {
    cx.spawn(async move |media, cx| {
        let mut position = start;
        while let Some(frame) = frames.next().await {
            let shown = media.update(cx, |media, cx| match frame {
                Ok(frame) => media.show_playback_frame(frame, position, position == start, cx),
                Err(err) => media.fail(err, cx),
            });
            if shown.is_err() {
                return;
            }
            position += 1;
        }
        let _ = media.update(cx, |media, cx| media.finish_playback(cx));
    })
}

/// Decode on a thread and deliver frames at their output timestamps, not in ffmpeg input bursts.
fn read_frames(
    mut output: ChildStdout,
    renderer: SvgRenderer,
    interval: Duration,
) -> mpsc::Receiver<Result<Arc<RenderImage>>> {
    let (mut sender, receiver) = mpsc::channel(1);
    std::thread::spawn(move || {
        let mut clock = None;
        for index in 0.. {
            let frame = read_frame(&mut output, &renderer);
            if frame.is_ok() {
                let start = *clock.get_or_insert_with(Instant::now);
                std::thread::sleep(
                    (start + interval * index).saturating_duration_since(Instant::now()),
                );
            }
            let Some(frame) = frame.transpose() else {
                return;
            };
            let failed = frame.is_err();
            if block_on(sender.send(frame)).is_err() || failed {
                return;
            }
        }
    });
    receiver
}

fn read_frame(
    output: &mut ChildStdout,
    renderer: &SvgRenderer,
) -> Result<Option<Arc<RenderImage>>> {
    read_bmp(output)
        .context("could not read a video frame")?
        .map(|bmp| decode_frame(bmp, renderer.clone()))
        .transpose()
}

/// The next BMP file of a stream, or `None` at its end.
fn read_bmp(stream: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    // "BM", then the size of the whole file.
    let mut bmp = Vec::new();
    stream.take(6).read_to_end(&mut bmp)?;
    if bmp.is_empty() {
        return Ok(None);
    }
    let size = match bmp[..] {
        [b'B', b'M', a, b, c, d] => u32::from_le_bytes([a, b, c, d]) as usize,
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    bmp.resize(size.max(6), 0);
    stream.read_exact(&mut bmp[6..])?;
    Ok(Some(bmp))
}

fn decode_preview(output: Output, renderer: SvgRenderer) -> Result<Arc<RenderImage>> {
    if !output.status.success() {
        bail!("ffmpeg: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    if output.stdout.is_empty() {
        bail!("ffmpeg found no frame at the requested position");
    }
    decode_frame(output.stdout, renderer)
}

fn decode_frame(bmp: Vec<u8>, renderer: SvgRenderer) -> Result<Arc<RenderImage>> {
    Image::from_bytes(ImageFormat::Bmp, bmp).to_image_data(renderer)
}

fn ffmpeg_error(errors: &mut File) -> anyhow::Error {
    let mut text = String::new();
    match errors
        .rewind()
        .and_then(|()| errors.read_to_string(&mut text))
    {
        Ok(_) => anyhow::anyhow!("ffmpeg: {}", text.trim()),
        Err(err) => anyhow::Error::new(err).context("ffmpeg failed"),
    }
}
