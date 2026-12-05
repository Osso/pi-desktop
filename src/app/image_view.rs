//! The image viewer and shared Markdown link handling.

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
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

use super::ChatView;

const READ_ID_PREFIX: &str = "image-read-";
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const OVERLAY_MARGIN: f32 = 24.;

enum ImageRef<'a> {
    Web(Url, ImageFormat),
    File(&'a str, ImageFormat),
}

impl<'a> ImageRef<'a> {
    fn parse(reference: &'a str) -> Option<Self> {
        if let Ok(url) = Url::parse(reference) {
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
        Node::InlineCode(code) if is_bare_file_link(&code.value) => {
            output.push_str(&source[*copied..start]);
            append_link(output, raw, &code.value);
            *copied = end;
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

fn is_bare_file_link(text: &str) -> bool {
    is_file_path(text) && (is_image_ref(text) || is_pdf_path(text))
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
        if let Some(destination) = bare_link_destination(label) {
            output.push_str(&source[*copied..offset]);
            append_link(output, &escape_link_label(label), &destination);
            *copied = offset + label.len();
        }
        offset += token.len();
    }
}

fn bare_link_destination(text: &str) -> Option<Cow<'_, str>> {
    if is_bare_file_link(text) {
        return Some(Cow::Borrowed(text));
    }
    let host = text.split(['/', '?', '#']).next()?;
    let (_, suffix) = host.rsplit_once('.')?;
    let has_domain_labels = host.split('.').all(is_domain_label);
    let has_letter_suffix = suffix.bytes().all(|b| b.is_ascii_alphabetic());
    if !(has_domain_labels && has_letter_suffix) {
        return None;
    }
    let has_path = text[host.len()..].starts_with('/');
    (has_path || is_common_web_suffix(suffix)).then(|| Cow::Owned(format!("https://{text}")))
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
    Local(PathBuf, ImageFormat),
    Remote(oneshot::Receiver<Value>, ImageFormat),
}

impl ImageSource {
    async fn load(
        self,
        renderer: SvgRenderer,
        executor: BackgroundExecutor,
    ) -> Result<Arc<RenderImage>> {
        let (bytes, format) = match self {
            Self::Web(url, format) => (fetch_image(url)?, format),
            Self::Local(path, format) => {
                let bytes =
                    std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
                (bytes, format)
            }
            Self::Remote(response, format) => {
                let timeout = executor.timer(LOAD_TIMEOUT);
                match select(response, timeout).await {
                    Either::Left((response, _)) => decode_read_response(&response?, format)?,
                    Either::Right(_) => bail!("the session did not finish reading the image"),
                }
            }
        };
        let image = Image::from_bytes(format, bytes).to_image_data(renderer)?;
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
        if let LinkOrigin::Inbox { host, question_id } = origin
            && !self.inbox_session_open(*host, question_id)
        {
            bail!("Open the question's session to view its image.");
        }
        let host = self
            .selected_host()
            .ok_or_else(|| anyhow!("Open the session to view its image."))?;
        if host.local {
            let path = if let Some(relative) = home_relative_path(path) {
                let home = std::env::home_dir()
                    .ok_or_else(|| anyhow!("Could not find the home directory"))?;
                home.join(relative)
            } else {
                PathBuf::from(self.session_cwd()).join(path)
            };
            return Ok((ImageSource::Local(path, format), None));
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
            ImageSource::Remote(receiver, format),
            Some(PendingRead { id, response }),
        ))
    }

    pub(super) fn inbox_session_open(&self, host: usize, question_id: &str) -> bool {
        let Some(question) = self.hosts.question(host, question_id) else {
            return false;
        };
        let Some(selected) = &self.selected else {
            return false;
        };
        // The Supervisor stores escalated questions on its own machine.
        let same_account = self.hosts.list[host].account == self.hosts.list[selected.host].account;
        selected.session_id == question.session_id
            && (selected.host == host || (question.review == "escalated" && same_account))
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
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;

    use super::{
        ChatView, LinkOrigin, STANDARD, fetch_image, is_image_ref, linkify_markdown, open_link,
    };
    use crate::app::tests::{draw, open_chat};
    use base64::Engine as _;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Entity, TestAppContext, VisualTestContext, point, px,
        size,
    };
    use serde_json::json;

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8DwHwQBEPgD/U6VwW8AAAAASUVORK5CYII=";

    #[test]
    fn image_references_use_the_path_suffix_not_the_query_or_fragment() {
        for reference in [
            "https://example.com/shot.PNG?key=jpg#preview",
            "http://example.com/shot.jpg",
            "~/shot.JPEG",
            "/tmp/shot.Gif",
            "shot.webp",
            "/tmp/shot.bmp",
            "https://example.com/shot.svg",
        ] {
            assert!(is_image_ref(reference), "{reference}");
        }
        for reference in [
            "https://example.com/readme?img=shot.png",
            "https://example.png",
            "https://example.com/img.png/",
            "/tmp/shot.png.txt",
            "ftp://example.com/img.png",
        ] {
            assert!(!is_image_ref(reference), "{reference}");
        }
    }

    #[test]
    fn linkifies_bare_paths_and_path_code_spans_without_rewriting_existing_links_or_blocks() {
        let source = "See (/tmp/a.png), ~/B.JPG, and `/tmp/has spaces.svg`.\n\n[link](/tmp/already.png) <https://host/a.gif> https://host/b.webp\n\n```sh\necho /tmp/ignore.bmp\n```\n\n    /tmp/indented.bmp\n\n`cat /tmp/ignore.png` or relative/skip.png.";
        let links = linkify_markdown(source);
        assert_eq!(
            links,
            "See ([/tmp/a.png](</tmp/a.png>)), [\\~/B.JPG](<~/B.JPG>), and [`/tmp/has spaces.svg`](</tmp/has spaces.svg>).\n\n[link](/tmp/already.png) <https://host/a.gif> https://host/b.webp\n\n```sh\necho /tmp/ignore.bmp\n```\n\n    /tmp/indented.bmp\n\n`cat /tmp/ignore.png` or relative/skip.png."
        );
    }

    fn markdown_links(source: &str) -> Vec<(String, String)> {
        fn collect_links(node: &markdown::mdast::Node, links: &mut Vec<(String, String)>) {
            if let markdown::mdast::Node::Link(link) = node {
                links.push((node.to_string(), link.url.clone()));
            }
            if let Some(children) = node.children() {
                for child in children {
                    collect_links(child, links);
                }
            }
        }
        let tree =
            markdown::to_mdast(&linkify_markdown(source), &markdown::ParseOptions::gfm()).unwrap();
        let mut links = Vec::new();
        collect_links(&tree, &mut links);
        links
    }

    #[test]
    fn pdf_paths_in_prose_and_inline_code_are_links_not_images() {
        let source = "Both copies identical (`5185…6077`): `/home/test/Downloads/report.pdf` and `/shared/Review copy.PDF`, 1 page. See also /tmp/third.pdf.\n\n```sh\ncat /tmp/skip.pdf\n```";
        let paths = [
            "/home/test/Downloads/report.pdf",
            "/shared/Review copy.PDF",
            "/tmp/third.pdf",
        ];
        assert_eq!(
            markdown_links(source),
            paths.map(|p| (p.to_owned(), p.to_owned()))
        );
        assert!(paths.iter().all(|p| !is_image_ref(p)));
    }

    #[test]
    fn sentence_endings_do_not_hide_a_later_link() {
        let prose = "First sentence. Second sentence.\nA new paragraph.\tDone.";
        assert_eq!(linkify_markdown(prose), prose);
        let mixed = format!("{prose} More at example.org.");
        assert_eq!(
            markdown_links(&mixed),
            [("example.org".into(), "https://example.org".into())]
        );
    }

    #[test]
    fn linkifies_the_amo_title_without_linking_the_jwt_issuer() {
        let title = "AMO API key (JWT issuer, like user:12345:67) from addons.mozilla.org/developers/addon/api/key/";
        assert_eq!(
            markdown_links(title),
            vec![(
                "addons.mozilla.org/developers/addon/api/key/".into(),
                "https://addons.mozilla.org/developers/addon/api/key/".into(),
            )]
        );
    }

    #[test]
    fn preserves_http_schemes_and_link_targets_without_trailing_punctuation() {
        let source = "(https://example.com/guide). http://example.org/help:, example.net;, \
                      (example.internal/guide?name=abc&show=all): www.example.com.";
        let expected = [
            ("https://example.com/guide", "https://example.com/guide"),
            ("http://example.org/help", "http://example.org/help"),
            ("example.net", "https://example.net"),
            (
                "example.internal/guide?name=abc&show=all",
                "https://example.internal/guide?name=abc&show=all",
            ),
            ("www.example.com", "https://www.example.com"),
        ];
        assert_eq!(
            markdown_links(source),
            expected.map(|(label, url)| (label.to_owned(), url.to_owned()))
        );
    }

    #[test]
    fn does_not_link_filenames_versions_code_or_existing_link_labels() {
        let source = "foo.rs, chapter.md, v1.2.3, or 1.2.3/path. [example.com](http://example.net) \
                      and `example.com https://example.org`.\n\n```sh\ncurl example.com\n```";
        assert_eq!(
            markdown_links(source),
            vec![("example.com".into(), "http://example.net".into())]
        );
    }

    #[test]
    fn a_failed_remote_read_reports_the_tool_error_instead_of_decoding_it() {
        let response = json!({"success": true, "data": {"result": {
            "isError": true, "content": [{"type": "text", "text": "Permission denied: preview"}]
        }}});
        for format in [gpui_kit::ImageFormat::Svg, gpui_kit::ImageFormat::Png] {
            let error = super::decode_read_response(&response, format).unwrap_err();
            assert_eq!(error.to_string(), "Permission denied: preview");
        }
    }

    #[test]
    fn remote_text_svg_accepts_complete_markup_and_rejects_truncated_markup() {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
        let mut response =
            json!({"success":true,"data":{"result":{"content":[{"type":"text","text":svg}]}}});
        let format = gpui_kit::ImageFormat::Svg;
        assert_eq!(
            super::decode_read_response(&response, format).unwrap(),
            (svg.as_bytes().to_vec(), format)
        );
        response["data"]["result"]["details"] = json!({"truncation":{"truncated":true}});
        assert_eq!(
            super::decode_read_response(&response, format)
                .unwrap_err()
                .to_string(),
            "the SVG exceeds the session's read limit"
        );
    }

    #[test]
    fn web_image_fetch_keeps_the_query_string() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!(
            "http://{}/preview.png?revision=2",
            listener.local_addr().unwrap()
        );
        let png = STANDARD.decode(PNG).unwrap();
        let body = png.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut reader = BufReader::new(&mut stream);
            reader.read_line(&mut request).unwrap();
            assert_eq!(request, "GET /preview.png?revision=2 HTTP/1.1\r\n");
            while request != "\r\n" {
                request.clear();
                assert_ne!(reader.read_line(&mut request).unwrap(), 0);
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        });
        assert_eq!(fetch_image(url.parse().unwrap()).unwrap(), png);
        server.join().unwrap();
    }

    fn invoke_message_link(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        chat: &Entity<ChatView>,
        path: &str,
    ) {
        cx.update_window(window, |_, window, cx| {
            open_link(&chat.downgrade(), &LinkOrigin::Session, path, window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        draw(cx, window);
    }

    fn assert_decoded(chat: &Entity<ChatView>, cx: &mut TestAppContext) {
        chat.read_with(cx, |chat, _| {
            let image = chat
                .image_viewer
                .open
                .as_ref()
                .unwrap()
                .image
                .as_ref()
                .unwrap();
            assert_eq!(image.size(0).map(|dimension| dimension.0), size(2, 1));
            assert_eq!(
                image.as_bytes(0),
                Some([0, 0, 255, 255, 0, 255, 0, 255].as_slice())
            );
        });
    }

    #[gpui_kit::test]
    fn clicking_a_local_pdf_preserves_the_filename_in_the_opened_url(cx: &mut TestAppContext) {
        let home = std::env::home_dir().unwrap();
        for (path, expected) in [
            ("~/report.pdf", home.join("report.pdf")),
            (
                "~//Review #1 – 50%20.PDF",
                home.join("Review #1 – 50%20.PDF"),
            ),
            ("~///docs/notes.pdf", home.join("docs/notes.pdf")),
        ] {
            assert_pdf_click_opens_path(cx, path, &expected);
        }
    }

    fn assert_pdf_click_opens_path(
        cx: &mut TestAppContext,
        path: &str,
        expected: &std::path::Path,
    ) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].local = true;
            chat.apply_rpc(json!({"type":"message_end", "message":{"role":"assistant", "content":[{"type":"text","text":format!("`{path}`")}]}}), cx);
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        click_first_text(&mut visual, "message-text-0");
        let opened =
            reqwest::Url::parse(&cx.opened_url().expect("system opener received a URL")).unwrap();
        assert_eq!(opened.fragment(), None);
        assert_eq!(opened.to_file_path().unwrap(), expected, "clicked {path}");
    }

    #[gpui_kit::test]
    #[ignore = "requires two different test PDFs at PI_DESKTOP_TEST_PDF on this computer and agent-server"]
    fn clicking_remote_pdf_over_ssh_opens_the_remote_fixture(cx: &mut TestAppContext) {
        let path = std::env::var("PI_DESKTOP_TEST_PDF").unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"%PDF-1.4\nlocal test fixture\n"
        );
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.apply_rpc(json!({"type":"message_end", "message":{"role":"assistant", "content":[{"type":"text","text":format!("`{path}`")}]}}), cx);
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        click_first_text(&mut visual, "message-text-0");
        let opened = reqwest::Url::parse(&cx.opened_url().expect("remote copy opened"))
            .unwrap()
            .to_file_path()
            .unwrap();
        assert_ne!(opened, std::path::Path::new(&path));
        assert_eq!(
            std::fs::read(&opened).unwrap(),
            b"%PDF-1.4\nremote test fixture\n"
        );
    }

    #[gpui_kit::test]
    fn a_local_message_image_opens_and_escape_or_the_backdrop_closes_it(cx: &mut TestAppContext) {
        let home = std::env::home_dir().unwrap();
        let directory = tempfile::tempdir_in(&home).unwrap();
        let path = directory.path().join("preview.png#draft?2.PNG");
        std::fs::write(&path, STANDARD.decode(PNG).unwrap()).unwrap();
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].local = true;
            let link = format!("`~//{}`", path.strip_prefix(&home).unwrap().display());
            chat.apply_rpc(
                json!({"type": "message_end", "message": {"role": "assistant",
                "content": [{"type": "text", "text": link}]}}),
                cx,
            );
            chat.main.set_running(true);
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        click_first_text(&mut visual, "message-text-0");
        assert_decoded(&chat, &mut visual);
        draw(&mut visual, window);
        visual.simulate_keystrokes("escape");
        chat.read_with(&visual, |chat, _| {
            assert!(!chat.image_viewer.is_open());
            assert!(chat.main.is_running());
        });

        draw(&mut visual, window);
        click_first_text(&mut visual, "message-text-0");
        draw(&mut visual, window);
        let center = visual.debug_bounds("image-preview").unwrap().center();
        visual.simulate_click(center, Default::default());
        assert_decoded(&chat, &mut visual);
        visual.simulate_click(point(px(4.), px(4.)), Default::default());
        assert!(!chat.read_with(&visual, |chat, _| chat.image_viewer.is_open()));
    }

    fn click_first_text(visual: &mut VisualTestContext, selector: &'static str) {
        let bounds = visual.debug_bounds(selector).unwrap();
        // Click past both the row padding and the inline-code chip's leading padding.
        let on_text = point(bounds.left() + px(16.), bounds.center().y);
        visual.simulate_click(on_text, Default::default());
        visual.run_until_parked();
    }

    #[gpui_kit::test]
    fn an_inbox_pdf_opens_only_for_the_selected_session(cx: &mut TestAppContext) {
        for (session, expected) in [("s2", None), ("s1", Some("file:///tmp/review.pdf"))] {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, cx| {
                chat.hosts.list[0].local = true;
                show_inbox_link(chat, cx, session, "`/tmp/review.pdf`");
            });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            click_first_text(&mut visual, "question-text-0");
            assert_eq!(
                cx.opened_url().as_deref(),
                expected,
                "question from {session}"
            );
            visual.update(|window, cx| {
                assert_eq!(
                    window.notifications(cx).len(),
                    usize::from(expected.is_none())
                )
            });
        }
    }

    fn show_inbox_link(
        chat: &mut ChatView,
        cx: &mut gpui_kit::Context<ChatView>,
        session: &str,
        link: &str,
    ) {
        let question = json!({"questionId": format!("{session}:q1"), "sessionId": session, "state": "pending",
            "questions": [{"question": link, "options": [{"label": "Done"}]}]});
        let message = json!({"type": "question_updated", "revision": 10, "question": question});
        for event in chat.hosts.receive(0, message) {
            chat.on_hub_event(0, event, cx);
        }
        chat.open_next_question(cx);
    }

    #[gpui_kit::test]
    fn an_unopened_inbox_session_cannot_read_an_image_from_the_open_session(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            show_inbox_link(chat, cx, "s2", "[Review the screenshot](/tmp/preview.png)");
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        click_first_text(&mut visual, "question-text-0");
        assert!(!chat.read_with(&visual, |chat, _| chat.image_viewer.is_open()));
        chat.update(&mut visual, |chat, _| {
            assert!(chat.hosts.take_outbox(0).is_empty())
        });
        visual.update(|window, cx| assert_eq!(window.notifications(cx).len(), 1));
    }

    fn deliver_remote_read(
        cx: &mut TestAppContext,
        chat: &Entity<ChatView>,
        request: &serde_json::Value,
        result: serde_json::Value,
    ) {
        let reply = json!({"type":"response", "command":"call_tool", "id":request["command"]["id"],
            "success":true, "data":{"result":result}});
        let response = json!({"type":"response", "command":"session_rpc", "id":request["id"],
            "success":true, "data":{"response":reply}});
        chat.update(cx, |chat, cx| {
            for event in chat.hosts.receive(0, response) {
                chat.on_hub_event(0, event, cx);
            }
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_remote_image_preview_accepts_only_its_own_read_reply(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| chat.links.clear());
        draw(cx, window);
        invoke_message_link(cx, window, &chat, "~/first.png");
        let [first]: [serde_json::Value; 1] = chat
            .update(cx, |chat, _| chat.hosts.take_outbox(0))
            .try_into()
            .unwrap();
        invoke_message_link(cx, window, &chat, "~/remote.svg");
        let [request]: [serde_json::Value; 1] = chat
            .update(cx, |chat, _| chat.hosts.take_outbox(0))
            .try_into()
            .unwrap();
        assert_eq!(request["type"], "session_rpc");
        assert_eq!(request["sessionId"], "s1");
        let command = &request["command"];
        assert_eq!(command["toolName"], "read");
        assert_eq!(command["params"]["path"], "~/remote.svg");
        deliver_remote_read(
            cx,
            &chat,
            &first,
            json!({"isError":true,"content":[{"type":"text","text":"first.png is missing"}]}),
        );
        assert!(chat.read_with(cx, |chat, _| chat.image_viewer.is_open()));
        cx.update_window(window, |_, window, cx| {
            assert!(window.notifications(cx).is_empty())
        })
        .unwrap();
        // The second path suggests SVG, but its read returns PNG bytes and a text note.
        deliver_remote_read(
            cx,
            &chat,
            &request,
            json!({"content":[
                {"type":"text", "text":"Read image file [image/png]"},
                {"type":"image", "mimeType":"image/png", "data":PNG}
            ]}),
        );
        assert_decoded(&chat, cx);
    }
}
