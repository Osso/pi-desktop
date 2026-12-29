//! The inline picture or video that proves a task's result.
//!
//! GPUI decodes pictures. ffmpeg decodes video into a stream of BMP frames for
//! the picture, and plays the sound itself.

use std::{
    fs::File,
    io::{self, Read, Seek as _},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    sync::Arc,
};

use anyhow::{Context as _, Result, bail};
use futures::{SinkExt as _, StreamExt as _, channel::mpsc, executor::block_on};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use gpui_widgets::Button;
use tempfile::TempPath;

use super::zoom;
use crate::app::{ChatView, temp_file::write_private_file};

const VIDEO_FPS: u32 = 15;
/// The panel is narrower than this. Larger frames only make decoding slower.
const VIDEO_MAX_WIDTH: u32 = 640;

pub(crate) struct Media {
    content: Content,
    chat: Option<WeakEntity<ChatView>>,
    /// Video frames to remove from the GPU atlas at the next draw.
    retired: Vec<Arc<RenderImage>>,
    _load: Task<()>,
}

enum Content {
    Loading,
    Picture(Arc<RenderImage>),
    Video(Video),
    Failed(SharedString),
}

struct Video {
    file: TempPath,
    frame: Arc<RenderImage>,
    has_sound: bool,
    /// Frames played since the start, where the next play resumes.
    position: u32,
    playback: Option<Playback>,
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

impl Media {
    /// Show `bytes`, an `image/*` or `video/*` file as `mime` says.
    pub(crate) fn new(
        bytes: Vec<u8>,
        mime: String,
        chat: Option<WeakEntity<ChatView>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let renderer = cx.svg_renderer();
        let loading = cx
            .background_executor()
            .spawn(async move { load(bytes, &mime, renderer) });
        let load = cx.spawn(async move |media, cx| {
            let content = loading
                .await
                .unwrap_or_else(|err| Content::Failed(format!("{err:#}").into()));
            // The viewer may have closed while the file loaded.
            let _ = media.update(cx, |media, cx| {
                media.content = content;
                cx.notify();
            });
        });
        cx.on_release(|media, cx| {
            let shown = match &media.content {
                Content::Picture(image) => Some(image),
                Content::Video(video) => Some(&video.frame),
                Content::Loading | Content::Failed(_) => None,
            };
            for image in media.retired.iter().chain(shown) {
                cx.drop_image(image.clone(), None);
            }
        })
        .detach();
        Self {
            content: Content::Loading,
            chat,
            retired: Vec::new(),
            _load: load,
        }
    }

    fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        let Content::Video(video) = &mut self.content else {
            return;
        };
        if video.playback.take().is_none() {
            match play(video, cx) {
                Ok(playback) => video.playback = Some(playback),
                Err(err) => self.fail(err, cx),
            }
        }
        cx.notify();
    }

    fn show_frame(&mut self, frame: Arc<RenderImage>, cx: &mut Context<Self>) {
        if let Content::Video(video) = &mut self.content {
            self.retired
                .push(std::mem::replace(&mut video.frame, frame));
            video.position += 1;
            cx.notify();
        }
    }

    /// The frame stream ended: rewind, or report why ffmpeg gave up.
    fn finish_playback(&mut self, cx: &mut Context<Self>) {
        let Content::Video(video) = &mut self.content else {
            return;
        };
        let Some(mut playback) = video.playback.take() else {
            return;
        };
        video.position = 0;
        match playback.picture.wait() {
            Ok(status) if status.success() => cx.notify(),
            Ok(_) => {
                let err = ffmpeg_error(&mut playback.errors);
                self.fail(err, cx);
            }
            Err(err) => self.fail(err.into(), cx),
        }
    }

    fn fail(&mut self, err: anyhow::Error, cx: &mut Context<Self>) {
        let failed = Content::Failed(format!("{err:#}").into());
        match std::mem::replace(&mut self.content, failed) {
            Content::Picture(image) => self.retired.push(image),
            Content::Video(video) => self.retired.push(video.frame),
            Content::Loading | Content::Failed(_) => {}
        }
        cx.notify();
    }
}

impl Render for Media {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.retired.drain(..) {
            if let Err(err) = window.drop_image(image) {
                log::warn!("Could not release a video frame: {err:#}");
            }
        }
        match &self.content {
            Content::Loading => div().child("Loading media…").into_any_element(),
            Content::Failed(err) => div()
                .debug_selector(|| "media-error".into())
                .text_color(cx.theme().danger)
                .child(format!("Could not show media: {err}"))
                .into_any_element(),
            Content::Picture(image) => v_flex()
                .w_full()
                .items_start()
                .gap_2()
                .child(picture(image))
                .children(zoom::button("media-zoom", image, self.chat.as_ref()))
                .into_any_element(),
            Content::Video(video) => video_player(video, cx).into_any_element(),
        }
    }
}

fn video_player(video: &Video, cx: &Context<Media>) -> Div {
    let label = if video.playback.is_some() {
        "Pause"
    } else {
        "Play"
    };
    let play = Button::new("media-play")
        .debug_selector(|| "media-play".into())
        .small()
        .label(label)
        .on_click(cx.listener(|media, _, _, cx| media.toggle_playback(cx)));
    v_flex()
        .w_full()
        .items_start()
        .gap_2()
        .child(picture(&video.frame))
        .child(play)
}

/// As wide as its parent, never larger than the picture itself.
fn picture(image: &Arc<RenderImage>) -> AnyElement {
    let size = image.size(0).map(|side| side.0 as f32);
    div()
        .w_full()
        .max_w(px(size.width))
        .aspect_ratio(size.width / size.height)
        .debug_selector(|| "media-picture".into())
        .child(
            // The id keeps the frame counter of an animated picture.
            img(image.clone())
                .id("media-picture")
                .size_full()
                .object_fit(ObjectFit::Contain),
        )
        .into_any_element()
}

fn load(bytes: Vec<u8>, mime: &str, renderer: SvgRenderer) -> Result<Content> {
    if mime.starts_with("video/") {
        return load_video(&bytes, renderer).map(Content::Video);
    }
    let format = ImageFormat::from_mime_type(mime)
        .with_context(|| format!("unsupported media type {mime}"))?;
    let image = Image::from_bytes(format, bytes).to_image_data(renderer)?;
    if image.frame_count() == 0 {
        bail!("the image has no frames");
    }
    Ok(Content::Picture(image))
}

fn load_video(bytes: &[u8], renderer: SvgRenderer) -> Result<Video> {
    // ffmpeg must seek in most video files, so it cannot read them from a pipe.
    let file = write_private_file(&std::env::temp_dir(), "pi-media-", "video", bytes)?;
    let mut poster = frame_decoder(&file, 0, &["-frames:v", "1"])
        .output()
        .context("could not run ffmpeg")?;
    if !poster.status.success() {
        bail!("ffmpeg: {}", String::from_utf8_lossy(&poster.stderr).trim());
    }
    if poster.stdout.is_empty() {
        bail!("the video has no frames");
    }
    let frame = decode_frame(std::mem::take(&mut poster.stdout), renderer)?;
    Ok(Video {
        has_sound: has_sound(&file)?,
        file,
        frame,
        position: 0,
        playback: None,
    })
}

fn has_sound(file: &Path) -> Result<bool> {
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a"])
        .args(["-show_entries", "stream=index", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .context("could not run ffprobe")?;
    if !probe.status.success() {
        bail!("ffprobe: {}", String::from_utf8_lossy(&probe.stderr).trim());
    }
    Ok(!probe.stdout.is_empty())
}

/// ffmpeg reading `file` from the frame at `position`.
fn ffmpeg(file: &Path, position: u32, pace: &[&str]) -> Command {
    let seconds = f64::from(position) / f64::from(VIDEO_FPS);
    let mut command = Command::new("ffmpeg");
    command
        .args(["-v", "error", "-nostdin"])
        .args(pace)
        .args(["-ss", &seconds.to_string(), "-i"])
        .arg(file)
        .stdin(Stdio::null());
    command
}

/// Writes BMP frames to its output. Each one carries its own size.
fn frame_decoder(file: &Path, position: u32, options: &[&str]) -> Command {
    // `-re` reads at the speed of playback. The single poster frame needs no pace.
    let pace: &[&str] = if options.is_empty() { &["-re"] } else { &[] };
    let filter = format!("fps={VIDEO_FPS},scale='min({VIDEO_MAX_WIDTH},iw)':-2");
    let mut command = ffmpeg(file, position, pace);
    command
        .args(["-map", "0:v:0", "-vf", &filter])
        .args(options)
        .args(["-c:v", "bmp", "-f", "image2pipe", "-"]);
    command
}

fn play_sound(file: &Path, position: u32) -> io::Result<Child> {
    let output: &[&str] = if cfg!(target_os = "macos") {
        &["-f", "audiotoolbox", "-"]
    } else {
        &["-f", "pulse", "Pi Desktop"]
    };
    ffmpeg(file, position, &["-re"])
        .arg("-vn")
        .args(output)
        .stdout(Stdio::null())
        .spawn()
}

fn play(video: &Video, cx: &mut Context<Media>) -> Result<Playback> {
    // A file, because nothing drains a pipe while the frames are read.
    let errors = tempfile::tempfile()?;
    let mut picture = play_picture(video, errors.try_clone()?)?;
    let output = picture.stdout.take().context("ffmpeg has no output")?;
    let sound = start_sound(video);
    let frames = read_frames(output, cx.svg_renderer());
    Ok(Playback {
        picture,
        sound,
        errors,
        _frames: show_frames(frames, cx),
    })
}

fn play_picture(video: &Video, errors: File) -> Result<Child> {
    frame_decoder(&video.file, video.position, &[])
        .stdout(Stdio::piped())
        .stderr(errors)
        .spawn()
        .context("could not run ffmpeg")
}

/// A machine without a sound server still shows the picture.
fn start_sound(video: &Video) -> Option<Child> {
    if !video.has_sound {
        return None;
    }
    play_sound(&video.file, video.position)
        .inspect_err(|err| log::warn!("Could not play the sound of a video: {err}"))
        .ok()
}

fn show_frames(
    mut frames: mpsc::Receiver<Result<Arc<RenderImage>>>,
    cx: &mut Context<Media>,
) -> Task<()> {
    cx.spawn(async move |media, cx| {
        while let Some(frame) = frames.next().await {
            let shown = media.update(cx, |media, cx| match frame {
                Ok(frame) => media.show_frame(frame, cx),
                Err(err) => media.fail(err, cx),
            });
            if shown.is_err() {
                return;
            }
        }
        let _ = media.update(cx, |media, cx| media.finish_playback(cx));
    })
}

/// Decode frames on their own thread, which blocks while ffmpeg paces them.
fn read_frames(
    mut output: ChildStdout,
    renderer: SvgRenderer,
) -> mpsc::Receiver<Result<Arc<RenderImage>>> {
    let (mut sender, receiver) = mpsc::channel(1);
    std::thread::spawn(move || {
        loop {
            let frame = match read_bmp(&mut output) {
                Ok(Some(bmp)) => decode_frame(bmp, renderer.clone()),
                Ok(None) => return,
                Err(err) => Err(err).context("could not read a video frame"),
            };
            let failed = frame.is_err();
            // The receiver is gone once playback stops.
            if block_on(sender.send(frame)).is_err() || failed {
                return;
            }
        }
    });
    receiver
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    // Not `super::*`: gpui's own `test` macro would replace the standard one.
    use gpui_kit::{
        AppContext as _, Entity, Modifiers, Task, TestAppContext, VisualTestContext, px,
    };

    use super::{Command, Content, Media};
    use crate::app::{
        tasks::api::{Board, Item, Request},
        tests::{click, draw, open_chat},
    };

    fn open<'a>(
        cx: &'a mut TestAppContext,
        bytes: Vec<u8>,
        mime: &str,
    ) -> (Entity<Media>, &'a mut VisualTestContext) {
        // ffmpeg and the frame thread run outside the test scheduler.
        cx.executor().allow_parking();
        cx.update(gpui_kit::component::init);
        let mime = mime.to_string();
        let (media, cx) = cx.add_window_view(|_, cx| Media::new(bytes, mime, None, cx));
        cx.run_until_parked();
        (media, cx)
    }

    fn wait_for(
        media: &Entity<Media>,
        cx: &mut VisualTestContext,
        done: impl Fn(&Content) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !media.read_with(cx, |media, _| done(&media.content)) {
            assert!(Instant::now() < deadline, "media did not reach the state");
            std::thread::sleep(Duration::from_millis(10));
            cx.run_until_parked();
        }
    }

    /// One second of a moving test pattern with a silent sound track.
    fn video() -> Vec<u8> {
        let output = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=800x400:rate=15",
            ])
            .args(["-f", "lavfi", "-i", "anullsrc", "-t", "1"])
            .args(["-f", "matroska", "-"])
            .output()
            .unwrap();
        assert!(output.status.success());
        output.stdout
    }

    fn position(content: &Content) -> Option<(u32, bool)> {
        match content {
            Content::Video(video) => Some((video.position, video.playback.is_some())),
            _ => None,
        }
    }

    #[gpui_kit::test]
    fn a_video_plays_inline_pauses_resumes_and_rewinds(cx: &mut TestAppContext) {
        let (media, cx) = open(cx, video(), "video/x-matroska");
        wait_for(&media, cx, |content| position(content).is_some());
        let poster = media.read_with(cx, |media, _| match &media.content {
            Content::Video(video) => (video.frame.size(0), video.has_sound),
            _ => unreachable!(),
        });
        // Scaled down to the largest width the panel needs.
        assert_eq!(poster.0.map(|side| side.0), gpui_kit::size(640, 320));
        assert!(poster.1);

        let play = cx.debug_bounds("media-play").unwrap().center();
        cx.simulate_click(play, Modifiers::default());
        wait_for(&media, cx, |content| {
            position(content).is_some_and(|(shown, _)| shown >= 3)
        });
        let play = cx.debug_bounds("media-play").unwrap().center();
        cx.simulate_click(play, Modifiers::default());
        let paused = media.read_with(cx, |media, _| position(&media.content).unwrap());
        assert!(paused.0 >= 3 && !paused.1, "{paused:?}");

        let started = Instant::now();
        media.update(cx, |media, cx| media.toggle_playback(cx));
        wait_for(&media, cx, |content| position(content) == Some((0, false)));
        // Only the rest of the video played, at its own speed.
        let rest = Duration::from_secs_f64(f64::from(15 - paused.0) / 15.);
        assert!(started.elapsed() >= rest / 2, "{:?}", started.elapsed());
        assert!(started.elapsed() < rest + Duration::from_secs(3));
    }

    #[gpui_kit::test]
    fn a_picture_is_shown_without_playback_controls(cx: &mut TestAppContext) {
        let png = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "color=size=20x10"])
            .args(["-frames:v", "1", "-c:v", "png", "-f", "image2pipe", "-"])
            .output()
            .unwrap();
        let (media, cx) = open(cx, png.stdout, "image/png");
        wait_for(&media, cx, |content| matches!(content, Content::Picture(_)));
        let drawn = cx.debug_bounds("media-picture").unwrap().size;
        assert_eq!(drawn, gpui_kit::size(px(20.), px(10.)));
        assert!(cx.debug_bounds("media-play").is_none());
    }

    #[gpui_kit::test]
    fn task_and_request_details_open_their_picture_zoom(cx: &mut TestAppContext) {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="36" height="24">
            <rect width="36" height="24" fill="red"/></svg>"#;
        let (window, chat) = open_chat(cx);
        for implementation in [false, true] {
            chat.update(cx, |chat, cx| {
                let project = chat.selected_session().unwrap().cwd.clone();
                chat.tasks.open = true;
                chat.ensure_tasks(cx).update(cx, |panel, cx| {
                    panel.project_key = project;
                    panel.poll = Some(Task::ready(()));
                    panel.implementation = implementation;
                    panel.expanded = Some("proof".into());
                    panel.board = Some(Board {
                        requests: vec![Request {
                            id: "proof".into(),
                            ..Request::default()
                        }],
                        tasks: vec![Item {
                            id: "proof".into(),
                            ..Item::default()
                        }],
                        ..Board::default()
                    });
                    panel.attachments.clear();
                    panel.add_media(Ok(vec![(svg.to_vec(), "image/svg+xml".into())]), cx);
                });
                cx.notify();
            });
            cx.run_until_parked();
            click(cx, window, "media-zoom");
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let shown = visual.debug_bounds("image-preview").unwrap().size;
            assert!(shown.width > px(0.) && shown.height > px(0.));
            visual.simulate_keystrokes("escape");
            draw(&mut visual, window);
            assert!(visual.debug_bounds("image-preview").is_none());
            assert!(visual.debug_bounds("media-zoom").is_some());
        }
    }

    #[gpui_kit::test]
    fn an_unreadable_video_says_why(cx: &mut TestAppContext) {
        let (media, cx) = open(cx, b"not a video".to_vec(), "video/mp4");
        wait_for(&media, cx, |content| matches!(content, Content::Failed(_)));
        assert!(cx.debug_bounds("media-error").is_some());
    }
}
