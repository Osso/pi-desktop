//! The image viewer and shared Markdown link handling.

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::{channel::oneshot, future::Either, future::select};
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _,
    notification::Notification,
    text::{TextView, TextViewState},
};
use gpui_kit::*;
use markdown::{ParseOptions, mdast::Node, to_mdast};
use reqwest::Url;
use serde_json::{Value, json};

use super::{
    ChatView,
    linked_file::{LinkSource, remote_cat, ssh, ssh_destination},
};

const READ_ID_PREFIX: &str = "image-read-";
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const OVERLAY_MARGIN: f32 = 24.;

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

/// Keep a `~/` file link relative even if another slash follows the home prefix.
pub(super) fn home_relative_path(path: &str) -> Option<&str> {
    path.strip_prefix("~/")
        .map(|rest| rest.trim_start_matches('/'))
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

fn open_link(
    view: &WeakEntity<ChatView>,
    origin: &LinkOrigin,
    url: &str,
    window: &mut Window,
    cx: &mut App,
) {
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
    File {
        path: String,
        machine: String,
        format: ImageFormat,
        read: FileRead,
    },
    /// An image the transcript already holds.
    Shown(Arc<Image>),
}

enum FileRead {
    Local(PathBuf),
    /// The open session's `read` tool.
    Session(oneshot::Receiver<Value>),
    /// A command that writes the file to its standard output.
    Ssh(Command),
}

impl FileRead {
    async fn load(
        self,
        format: ImageFormat,
        executor: BackgroundExecutor,
    ) -> Result<(Vec<u8>, ImageFormat)> {
        match self {
            Self::Local(path) => Ok((std::fs::read(path)?, format)),
            Self::Session(response) => {
                let timeout = executor.timer(LOAD_TIMEOUT);
                match select(response, timeout).await {
                    Either::Left((response, _)) => decode_read_response(&response?, format),
                    Either::Right(_) => bail!("the session did not finish reading the image"),
                }
            }
            Self::Ssh(mut command) => {
                let output = command.output().context("start ssh")?;
                if !output.status.success() {
                    bail!(
                        "{} ({})",
                        String::from_utf8_lossy(&output.stderr).trim(),
                        output.status
                    );
                }
                Ok((output.stdout, format))
            }
        }
    }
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
            Self::Web(url, format) => bytes(format, fetch_image(url)?),
            Self::File {
                path,
                machine,
                format,
                read,
            } => {
                let (data, format) = read
                    .load(format, executor)
                    .await
                    .with_context(|| format!("could not read {path} on {machine}"))?;
                bytes(format, data)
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

fn decode_read_response(response: &Value, format: ImageFormat) -> Result<(Vec<u8>, ImageFormat)> {
    if response["success"] != true {
        bail!(
            "{}",
            response["error"]
                .as_str()
                .unwrap_or("the session could not read the file")
        );
    }
    let result = &response["data"]["result"];
    let content = result["content"]
        .as_array()
        .ok_or_else(|| anyhow!("the session did not return image content"))?;
    let first_text = || content.iter().find_map(|block| block["text"].as_str());
    if result["isError"] == true {
        bail!(
            "{}",
            first_text()
                .filter(|text| !text.is_empty())
                .unwrap_or("the session could not read the file")
        );
    }
    if let Some(image) = content.iter().find(|block| block["type"] == "image") {
        return decode_image_block(image);
    }
    if format == ImageFormat::Svg {
        // With no image block, Pi can return SVG markup subject to its text size limit.
        if result["details"]["truncation"]["truncated"] == true {
            bail!("the SVG exceeds the session's read limit");
        }
        if let Some(text) = first_text() {
            return Ok((text.as_bytes().to_vec(), format));
        }
    }
    bail!("the session did not return an image")
}

fn decode_image_block(image: &Value) -> Result<(Vec<u8>, ImageFormat)> {
    let mime = image["mimeType"].as_str().unwrap_or_default();
    let format = ImageFormat::from_mime_type(mime)
        .ok_or_else(|| anyhow!("unsupported image type: {mime}"))?;
    let data = image["data"]
        .as_str()
        .ok_or_else(|| anyhow!("the session did not return image bytes"))?;
    Ok((
        STANDARD
            .decode(data)
            .context("invalid image data from the session")?,
        format,
    ))
}

struct PendingRead {
    id: String,
    response: oneshot::Sender<Value>,
}

struct Overlay {
    image: Option<Arc<RenderImage>>,
    previous_focus: Option<FocusHandle>,
    read: Option<PendingRead>,
    _load: Task<()>,
}

pub(super) struct ImageViewer {
    focus: FocusHandle,
    open: Option<Overlay>,
    next_read: u64,
}

impl ImageViewer {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            open: None,
            next_read: 0,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub(super) fn receive_rpc(&mut self, event: &Value) -> bool {
        let Some(id) = event["id"]
            .as_str()
            .filter(|id| id.starts_with(READ_ID_PREFIX))
        else {
            return false;
        };
        if event["type"] != "response" || event["command"] != "call_tool" {
            return false;
        }
        if let Some(overlay) = &mut self.open
            && overlay.read.as_ref().is_some_and(|read| read.id == id)
            && let Some(read) = overlay.read.take()
        {
            let _ = read.response.send(event.clone());
        }
        true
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
            ImageRef::Web(url, format) => Ok((ImageSource::Web(url, format), None)),
            ImageRef::File(path, format) => self.file_image_source(path, format, origin, cx),
        };
        let (source, read) = match source {
            Ok(source) => source,
            Err(err) => {
                show_image_error(&err, window, cx);
                return;
            }
        };
        self.load_image(source, read, window, cx);
    }

    /// Enlarge an image the transcript already shows.
    pub(super) fn show_image(
        &mut self,
        image: Arc<Image>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_image(ImageSource::Shown(image), None, window, cx);
    }

    fn load_image(
        &mut self,
        source: ImageSource,
        read: Option<PendingRead>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_image(window, cx);
        let previous_focus = window.focused(cx);
        let renderer = cx.svg_renderer();
        let executor = cx.background_executor().clone();
        let loading = executor.spawn(source.load(renderer, executor.clone()));
        let load = cx.spawn_in(window, async move |view, cx| {
            let result = loading.await;
            let _ = view.update_in(cx, |chat, window, cx| {
                chat.finish_image_load(result, window, cx)
            });
        });
        self.image_viewer.open = Some(Overlay {
            image: None,
            previous_focus,
            read,
            _load: load,
        });
        window.focus(&self.image_viewer.focus, cx);
        cx.notify();
    }

    fn file_image_source(
        &mut self,
        path: &str,
        format: ImageFormat,
        origin: &LinkOrigin,
        cx: &mut Context<Self>,
    ) -> Result<(ImageSource, Option<PendingRead>)> {
        let LinkSource { host, cwd, open } = self.link_source(origin)?;
        let machine = host.host_id.clone();
        let file = |read| ImageSource::File {
            path: path.to_owned(),
            machine,
            format,
            read,
        };
        if host.local {
            let local = if let Some(relative) = home_relative_path(path) {
                let home = std::env::home_dir()
                    .ok_or_else(|| anyhow!("Could not find the home directory"))?;
                home.join(relative)
            } else {
                Path::new(&cwd).join(path)
            };
            return Ok((file(FileRead::Local(local)), None));
        }
        if !open {
            let destination = ssh_destination(host, &self.hosts.accounts[host.account])?;
            let remote = if path.starts_with('/') || path.starts_with("~/") {
                path.to_owned()
            } else {
                format!("{cwd}/{path}")
            };
            let command = remote_cat(ssh(), &destination, &remote);
            return Ok((file(FileRead::Ssh(command)), None));
        }
        self.image_viewer.next_read += 1;
        let id = format!("{READ_ID_PREFIX}{}", self.image_viewer.next_read);
        self.queue_rpc(
            json!({"type": "call_tool", "id": id, "toolName": "read", "params": {"path": path}}),
            cx,
        )
        .map_err(anyhow::Error::msg)?;
        let (response, receiver) = oneshot::channel();
        Ok((
            file(FileRead::Session(receiver)),
            Some(PendingRead { id, response }),
        ))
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
            let focus = overlay.previous_focus.as_ref().unwrap_or(&self.root_focus);
            window.focus(focus, cx);
            cx.notify();
        }
    }

    pub(super) fn render_image_viewer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let overlay = self.image_viewer.open.as_ref()?;
        let content = match &overlay.image {
            Some(image) => render_image(image, window.viewport_size()),
            None => div()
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
    let available = viewport.map(|dimension| (dimension - px(2. * OVERLAY_MARGIN)).max(px(1.)));
    let scale = (available.width / natural.width)
        .min(available.height / natural.height)
        .min(1.);
    img(image.clone())
        .w(natural.width * scale)
        .h(natural.height * scale)
        .occlude()
        .debug_selector(|| "image-preview".into())
        .into_any_element()
}

#[cfg(test)]
mod tests;
