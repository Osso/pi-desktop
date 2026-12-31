//! The image viewer and shared Markdown link handling.

use std::{borrow::Cow, path::Path, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail};
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _,
    notification::Notification,
    text::{TextView, TextViewState},
};
use gpui_kit::*;
use markdown::{ParseOptions, mdast::Node, to_mdast};
use reqwest::Url;

use super::{ChatView, linked_file::LinkedFile, tasks::zoom::Zoom};

const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const OVERLAY_MARGIN: Pixels = px(24.);

enum ImageRef<'a> {
    Web(Url, ImageFormat),
    File(&'a str, ImageFormat),
}

impl<'a> ImageRef<'a> {
    fn parse(reference: &'a str) -> Option<Self> {
        // A URL parser treats the drive letter in C:\Pictures\shot.png as a scheme.
        if !is_windows_drive_path(reference)
            && let Ok(url) = Url::parse(reference)
        {
            if !matches!(url.scheme(), "http" | "https") {
                return None;
            }
            let format = image_format(url.path())?;
            return Some(Self::Web(url, format));
        }
        Some(Self::File(reference, image_format(reference)?))
    }
}

fn image_format(path: &str) -> Option<ImageFormat> {
    let (_, extension) = path.rsplit_once('.')?;
    match extension.to_ascii_lowercase().as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::Webp),
        "bmp" => Some(ImageFormat::Bmp),
        "svg" => Some(ImageFormat::Svg),
        _ => None,
    }
}

/// The format by the first bytes, for the kinds that `ask_questions` accepts.
fn picture_format(data: &[u8]) -> Option<ImageFormat> {
    match data {
        [0x89, b'P', b'N', b'G', ..] => Some(ImageFormat::Png),
        [0xff, 0xd8, 0xff, ..] => Some(ImageFormat::Jpeg),
        [b'G', b'I', b'F', b'8', ..] => Some(ImageFormat::Gif),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some(ImageFormat::Webp),
        _ => None,
    }
}

fn is_image_ref(reference: &str) -> bool {
    ImageRef::parse(reference).is_some()
}

pub(super) fn sync_message_markdown(
    text: &str,
    cached: Option<Entity<TextViewState>>,
    cx: &mut App,
) -> Entity<TextViewState> {
    let text = linkify_markdown(text);
    match cached {
        Some(state) => {
            state.update(cx, |state, cx| state.set_text(&text, cx));
            state
        }
        None => cx.new(|cx| TextViewState::markdown(&text, cx)),
    }
}

pub(super) fn linkify_markdown(source: &str) -> Cow<'_, str> {
    // A period ending a sentence cannot introduce a domain or file suffix.
    let possible_link = source.match_indices('.').any(|(dot, _)| {
        source
            .as_bytes()
            .get(dot + 1)
            .is_some_and(|next| !next.is_ascii_whitespace())
    });
    if !possible_link {
        return Cow::Borrowed(source);
    }
    let Ok(tree) = to_mdast(source, &ParseOptions::gfm()) else {
        return Cow::Borrowed(source);
    };
    let mut output = String::new();
    let mut copied = 0;
    linkify_node(&tree, source, &mut output, &mut copied);
    if copied == 0 {
        return Cow::Borrowed(source);
    }
    output.push_str(&source[copied..]);
    Cow::Owned(output)
}

fn linkify_node(node: &Node, source: &str, output: &mut String, copied: &mut usize) {
    let Some(position) = node.position() else {
        return;
    };
    let start = position.start.offset;
    let end = position.end.offset;
    let raw = &source[start..end];
    match node {
        Node::Text(_) => linkify_text(raw, source, start, output, copied),
        Node::InlineCode(code) => {
            if let Some(paths) = file_link_paths(&code.value) {
                output.push_str(&source[*copied..start]);
                match paths.as_slice() {
                    [path] => append_link(output, raw, path),
                    _ => append_links(output, &paths, |path| format!("`{path}`")),
                }
                *copied = end;
            }
        }
        // GFM already handles HTTP(S), but gives bare www links an HTTP destination.
        Node::Link(link) if link.url.strip_prefix("http://") == Some(raw) => {
            output.push_str(&source[*copied..start]);
            // Escape the first dot so GFM does not create a nested HTTP link in the label.
            let label = escape_link_label(raw).replacen('.', "\\.", 1);
            append_link(output, &label, &format!("https://{raw}"));
            *copied = end;
        }
        Node::Image(image) if is_bare_file_link(&image.url) => {
            output.push_str(&source[*copied..start]);
            append_image_link(output, image, raw);
            *copied = end;
        }
        Node::Link(_) | Node::LinkReference(_) | Node::Image(_) | Node::ImageReference(_) => {}
        _ => {
            if let Some(children) = node.children() {
                for child in children {
                    linkify_node(child, source, output, copied);
                }
            }
        }
    }
}

fn is_pdf_path(text: &str) -> bool {
    Path::new(text)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn is_file_path(text: &str) -> bool {
    (text.starts_with('/') || text.starts_with("~/"))
        && !text.starts_with("//")
        && !text.contains(['\n', '\r'])
}

fn is_windows_drive_path(text: &str) -> bool {
    matches!(text.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

fn is_bare_file_link(text: &str) -> bool {
    if is_windows_drive_path(text) {
        return !text.contains(['\n', '\r']) && is_image_ref(text);
    }
    is_file_path(text) && (is_image_ref(text) || is_pdf_path(text))
}

/// Agents often name several files with a shell brace pattern such as
/// `/proof/{before,after}/shot.png`. No file has that literal name, so link
/// each expanded path instead.
fn file_link_paths(text: &str) -> Option<Vec<String>> {
    let paths = expand_braces(text);
    paths
        .iter()
        .all(|path| is_bare_file_link(path))
        .then_some(paths)
}

fn expand_braces(text: &str) -> Vec<String> {
    let group = text.find('{').and_then(|open| {
        let close = open + text[open..].find('}')?;
        let alternatives = &text[open + 1..close];
        alternatives
            .contains(',')
            .then(|| (&text[..open], alternatives, &text[close + 1..]))
    });
    let Some((head, alternatives, tail)) = group else {
        return vec![text.to_owned()];
    };
    alternatives
        .split(',')
        .flat_map(|alternative| expand_braces(&format!("{head}{alternative}{tail}")))
        .collect()
}

fn link_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '`' | '*' | '[' | ']' | '(' | ')' | '<' | '>' | '\'' | '"'
        )
}

fn linkify_text(text: &str, source: &str, start: usize, output: &mut String, copied: &mut usize) {
    let mut offset = start;
    for token in text.split_inclusive(link_delimiter) {
        let label = token
            .trim_end_matches(link_delimiter)
            .trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let links = match file_link_paths(label) {
            Some(paths) => Some(paths),
            None => web_link_destination(label).map(|url| vec![url]),
        };
        if let Some(links) = links {
            output.push_str(&source[*copied..offset]);
            match links.as_slice() {
                [link] => append_link(output, &escape_link_label(label), link),
                _ => append_links(output, &links, |path| escape_link_label(path)),
            }
            *copied = offset + label.len();
        }
        offset += token.len();
    }
}

fn web_link_destination(text: &str) -> Option<String> {
    let host = text.split(['/', '?', '#']).next()?;
    let (_, suffix) = host.rsplit_once('.')?;
    let has_domain_labels = host.split('.').all(is_domain_label);
    let has_letter_suffix = suffix.bytes().all(|b| b.is_ascii_alphabetic());
    if !(has_domain_labels && has_letter_suffix) {
        return None;
    }
    let has_path = text[host.len()..].starts_with('/');
    (has_path || is_common_web_suffix(suffix)).then(|| format!("https://{text}"))
}

fn is_domain_label(label: &str) -> bool {
    !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

// Without a path, use common web suffixes, not every registered TLD: some
// registered TLDs are also common file extensions, such as .rs and .md.
fn is_common_web_suffix(suffix: &str) -> bool {
    const SUFFIXES: &[&str] = &[
        "ai", "app", "au", "biz", "ca", "cloud", "co", "com", "de", "dev", "edu", "eu", "fr",
        "gov", "info", "io", "jp", "me", "mil", "net", "online", "org", "store", "tech", "uk",
        "us", "xyz",
    ];
    SUFFIXES
        .iter()
        .any(|known| known.eq_ignore_ascii_case(suffix))
}

fn escape_link_label(path: &str) -> String {
    let mut label = String::new();
    for ch in path.chars() {
        if matches!(ch, '\\' | '[' | ']' | '_' | '~' | '&') {
            label.push('\\');
        }
        label.push(ch);
    }
    label
}

fn append_links(output: &mut String, paths: &[String], label: impl Fn(&str) -> String) {
    for (index, path) in paths.iter().enumerate() {
        if index > 0 {
            output.push_str(", ");
        }
        append_link(output, &label(path), path);
    }
}

fn append_link(output: &mut String, label: &str, path: &str) {
    output.push('[');
    output.push_str(label);
    output.push_str("](<");
    for ch in path.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '\\' => output.push_str("&#92;"),
            _ => output.push(ch),
        }
    }
    output.push_str(">)");
}

/// The text view would look for the file on this computer, not on the session's machine.
fn append_image_link(output: &mut String, image: &markdown::mdast::Image, raw: &str) {
    if image.alt.is_empty() {
        append_link(output, &escape_link_label(&image.url), &image.url);
    } else {
        output.push_str(&raw["!".len()..]);
    }
}

#[derive(Clone)]
pub(super) enum LinkOrigin {
    Session,
    Inbox { host: usize, question_id: String },
}

pub(super) fn with_image_links(
    text: TextView,
    view: &WeakEntity<ChatView>,
    origin: LinkOrigin,
) -> TextView {
    let view = view.clone();
    text.on_link_click(move |url, event, window, cx| {
        // Match TextView's default activation rules, including ignoring right clicks.
        let activate = match event {
            ClickEvent::Mouse(click) => {
                matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
            }
            ClickEvent::Keyboard(_) => true,
            ClickEvent::Touch(click) => !click.long_press,
        };
        if activate {
            open_link(&view, &origin, url, window, cx);
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
struct TrackerLink<'a> {
    id: &'a str,
    walkthrough: bool,
}

impl<'a> TrackerLink<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        // Check the original text so URL normalization cannot repair an invalid link.
        let (kind, id) = url.strip_prefix("pi://")?.split_once('/')?;
        let (prefix, suffix) = id.split_once('-')?;
        match (kind, prefix) {
            ("task" | "walkthrough", "lt") | ("request" | "walkthrough", "req") => {}
            _ => return None,
        }
        let valid_suffix = suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if suffix.is_empty() || !valid_suffix {
            return None;
        }
        Some(Self {
            id,
            walkthrough: kind == "walkthrough",
        })
    }
}

fn is_pi_link(url: &str) -> bool {
    url.split_once(':')
        .is_some_and(|(scheme, _)| scheme.trim_ascii_start().eq_ignore_ascii_case("pi"))
}

fn open_pi_link(view: &WeakEntity<ChatView>, url: &str, window: &mut Window, cx: &mut App) {
    let Some(link) = TrackerLink::parse(url) else {
        window.push_notification(Notification::error("Invalid Pi tracker link."), cx);
        return;
    };
    if let Err(err) = view.update(cx, |chat, cx| {
        chat.open_tracker_link(link.id.to_owned(), link.walkthrough, cx);
    }) {
        log::warn!("Could not open Pi tracker link: {err}");
    }
}

fn open_link(
    view: &WeakEntity<ChatView>,
    origin: &LinkOrigin,
    url: &str,
    window: &mut Window,
    cx: &mut App,
) {
    if is_pi_link(url) {
        open_pi_link(view, url, window, cx);
        return;
    }
    if is_file_path(url) && is_pdf_path(url) {
        if let Err(err) = view.update(cx, |chat, cx| chat.open_pdf(url, origin, window, cx)) {
            log::warn!("Could not open PDF link: {err}");
        }
        return;
    }
    let Some(reference) = ImageRef::parse(url) else {
        cx.open_url(url);
        return;
    };
    if let Err(err) = view.update(cx, |chat, cx| {
        chat.open_image(reference, origin, window, cx)
    }) {
        log::warn!("Could not open image link: {err}");
    }
}

enum ImageSource {
    Web(Url, ImageFormat),
    File(LinkedFile, ImageFormat),
    /// An image the transcript already holds.
    Shown(Arc<Image>),
    Loaded(Arc<RenderImage>),
    /// A picture of a question, whatever its file name.
    Question(LinkedFile),
}

impl ImageSource {
    async fn load(
        self,
        renderer: SvgRenderer,
        executor: BackgroundExecutor,
    ) -> Result<Arc<RenderImage>> {
        let bytes = |format, bytes| Arc::new(Image::from_bytes(format, bytes));
        let image = match self {
            Self::Shown(image) => image,
            Self::Loaded(image) => return Ok(image),
            Self::Question(file) => {
                let data = file.load(executor).await?.data;
                let format = picture_format(&data).context("not a PNG, JPEG, GIF or WebP file")?;
                bytes(format, data)
            }
            Self::Web(url, format) => bytes(format, fetch_image(url)?),
            Self::File(file, format) => {
                let content = file.load(executor).await?;
                let sent = content.mime_type.as_deref();
                let format = sent.and_then(ImageFormat::from_mime_type).unwrap_or(format);
                bytes(format, content.data)
            }
        };
        let image = image.to_image_data(renderer)?;
        if image.frame_count() == 0 {
            bail!("the image has no frames");
        }
        Ok(image)
    }
}

fn fetch_image(url: Url) -> Result<Vec<u8>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(LOAD_TIMEOUT)
        .build()?;
    let response = client
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(reqwest::Error::without_url)?;
    Ok(response
        .bytes()
        .map_err(reqwest::Error::without_url)?
        .to_vec())
}

struct Overlay {
    image: Option<Arc<RenderImage>>,
    previous_focus: Option<FocusHandle>,
    zoom: Option<Zoom>,
    _load: Option<Task<()>>,
}

pub(super) struct ImageViewer {
    focus: FocusHandle,
    open: Option<Overlay>,
}

impl ImageViewer {
    /// An open picture keeps the keyboard. The question that asked for it gets
    /// it when the picture closes.
    pub(super) fn keeps_focus(&mut self) -> bool {
        let Some(overlay) = &mut self.open else {
            return false;
        };
        overlay.previous_focus = None;
        true
    }

    pub(super) fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            open: None,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

impl ChatView {
    fn open_image(
        &mut self,
        reference: ImageRef<'_>,
        origin: &LinkOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = match reference {
            ImageRef::Web(url, format) => Ok(ImageSource::Web(url, format)),
            ImageRef::File(path, format) => self
                .linked_file(path, origin, cx)
                .map(|file| ImageSource::File(file, format)),
        };
        match source {
            Ok(source) => self.load_image(source, window, cx),
            Err(err) => show_image_error(&err, window, cx),
        }
    }

    /// Enlarge an image the transcript already shows.
    pub(super) fn show_image(
        &mut self,
        image: Arc<Image>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_image(ImageSource::Shown(image), window, cx);
    }

    pub(super) fn show_loaded_image(
        &mut self,
        image: Arc<RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_image(ImageSource::Loaded(image), window, cx);
    }

    /// Read the picture file that `origin` names as `path`, without opening it.
    pub(super) fn load_picture_file(
        &mut self,
        path: &str,
        origin: &LinkOrigin,
        cx: &mut Context<Self>,
    ) -> Result<Task<Result<Arc<RenderImage>>>> {
        let source = ImageSource::Question(self.linked_file(path, origin, cx)?);
        let executor = cx.background_executor().clone();
        Ok(executor.spawn(source.load(cx.svg_renderer(), executor.clone())))
    }

    fn load_image(&mut self, source: ImageSource, window: &mut Window, cx: &mut Context<Self>) {
        let renderer = cx.svg_renderer();
        let executor = cx.background_executor().clone();
        let loading = executor.spawn(source.load(renderer, executor.clone()));
        let load = cx.spawn_in(window, async move |view, cx| {
            let result = loading.await;
            let _ = view.update_in(cx, |chat, window, cx| {
                chat.finish_image_load(result, window, cx)
            });
        });
        self.open_image_overlay(
            Overlay {
                image: None,
                previous_focus: None,
                zoom: None,
                _load: Some(load),
            },
            window,
            cx,
        );
    }

    pub(super) fn show_task_image(
        &mut self,
        image: Arc<RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_image_overlay(
            Overlay {
                image: Some(image),
                previous_focus: None,
                zoom: Some(Zoom::default()),
                _load: None,
            },
            window,
            cx,
        );
    }

    fn open_image_overlay(
        &mut self,
        mut overlay: Overlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_image(window, cx);
        overlay.previous_focus = window.focused(cx);
        self.image_viewer.open = Some(overlay);
        window.focus(&self.image_viewer.focus, cx);
        cx.notify();
    }

    pub(super) fn task_image_zoom(&mut self) -> Option<&mut Zoom> {
        self.image_viewer.open.as_mut()?.zoom.as_mut()
    }

    fn finish_image_load(
        &mut self,
        result: Result<Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(overlay) = &mut self.image_viewer.open else {
            return;
        };
        match result {
            Ok(image) => {
                overlay.image = Some(image);
                cx.notify();
            }
            Err(err) => {
                self.close_image(window, cx);
                show_image_error(&err, window, cx);
            }
        }
    }

    pub(super) fn close_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(overlay) = self.image_viewer.open.take() {
            match &overlay.previous_focus {
                Some(focus) => window.focus(focus, cx),
                None => self.focus_after_question_change(window, cx),
            }
            cx.notify();
        }
    }

    pub(super) fn render_image_viewer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let overlay = self.image_viewer.open.as_ref()?;
        let content = match (&overlay.image, &overlay.zoom) {
            (Some(image), Some(zoom)) => zoom.render(image, window, cx).into_any_element(),
            (Some(image), None) => render_image(image, window.viewport_size()),
            (None, _) => div()
                .occlude()
                .px_4()
                .py_2()
                .rounded_md()
                .bg(cx.theme().background)
                .child("Loading image…")
                .into_any_element(),
        };
        Some(
            div()
                .id("image-viewer")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .track_focus(&self.image_viewer.focus)
                .child(
                    div()
                        .id("image-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(black().opacity(0.8))
                        .role(Role::Button)
                        .aria_label("Close image")
                        // A press at its centre would hit the image. The viewer covers the
                        // window, so nothing can cover the backdrop.
                        .on_a11y_action(AccessibleAction::Click, {
                            let chat = cx.entity().downgrade();
                            move |_, window, cx| {
                                chat.update(cx, |chat, cx| chat.close_image(window, cx))
                                    .ok();
                            }
                        })
                        .on_click(cx.listener(|chat, _, window, cx| chat.close_image(window, cx))),
                )
                .child(content)
                .into_any_element(),
        )
    }
}

fn show_image_error(err: &anyhow::Error, window: &mut Window, cx: &mut App) {
    window.push_notification(
        Notification::error(format!("Could not view image: {err:#}")),
        cx,
    );
}

fn render_image(image: &Arc<RenderImage>, viewport: Size<Pixels>) -> AnyElement {
    let natural = image.size(0).map(|dimension| px(dimension.0 as f32));
    let available = viewport.map(|dimension| (dimension - 2. * OVERLAY_MARGIN).max(px(1.)));
    let shown = fit_image(natural, available);
    img(image.clone())
        .w(shown.width)
        .h(shown.height)
        .occlude()
        .debug_selector(|| "image-preview".into())
        .into_any_element()
}

pub(super) fn fit_image(natural: Size<Pixels>, available: Size<Pixels>) -> Size<Pixels> {
    let scale = (available.width / natural.width)
        .min(available.height / natural.height)
        .min(1.);
    natural.map(|side| side * scale)
}

#[cfg(test)]
mod tests;
