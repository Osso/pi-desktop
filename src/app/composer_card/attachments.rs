//! Attachment chips in the composer.
use super::*;
use crate::app::attach::{self, UploadState};
use crate::email_client::subject_and_sender;
use std::path::Path;
use std::sync::Arc;

fn attachment_preview(path: &Path) -> AnyElement {
    if attach::image_mime_type(path).is_some() {
        return img(path.to_owned())
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element();
    }
    if let Some((subject, sender)) = subject_and_sender(path) {
        return email_preview(subject, sender);
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    v_flex()
        .size_full()
        .p_1()
        .pt(rpx(22.))
        .items_center()
        .gap_1()
        .child(Icon::new(Lucide::File).size(rpx(16.)))
        .child(
            div()
                .w_full()
                .text_size(rems(0.625))
                .text_center()
                .truncate()
                .child(name),
        )
        .into_any_element()
}

/// Subject over sender, clear of the remove button.
fn email_preview(subject: &str, sender: &str) -> AnyElement {
    v_flex()
        .size_full()
        .p_2()
        .pr(rpx(28.))
        .justify_center()
        .gap_1()
        .text_size(rems(0.75))
        .child(div().w_full().truncate().child(subject.to_owned()))
        .child(
            div()
                .w_full()
                .truncate()
                .opacity(0.7)
                .child(sender.to_owned()),
        )
        .into_any_element()
}

impl ChatView {
    /// Attachments as 64 px chips with a remove button.
    pub(super) fn render_attachments(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let reads = &self.composer.emails.reads;
        let reading: Vec<_> = reads
            .iter()
            .filter(|read| read.owner == self.composer.draft_owner)
            .map(|read| self.render_email_read(read.id, cx))
            .collect();
        if self.composer.files.is_empty() && reading.is_empty() {
            return None;
        }
        let chips = self
            .composer
            .files
            .iter()
            .enumerate()
            .map(|(ix, path)| self.render_attachment_chip(ix, path, cx));
        Some(
            h_flex()
                .id(SharedString::from(format!(
                    "attachments:{:?}",
                    self.composer.draft_owner
                )))
                .mb_3()
                .flex_wrap()
                .gap_2()
                .children(chips)
                .children(reading)
                .into_any_element(),
        )
    }

    /// An email on its way: a chip with a spinner; × cancels it.
    fn render_email_read(&self, id: u64, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let tip = "Reading the email from Email Client...";
        div()
            .id(("email-read", id))
            .debug_selector(|| "email-read".into())
            .relative()
            .size(rpx(64.))
            .rounded_lg()
            .border_1()
            .border_color(theme.border.opacity(0.8))
            .bg(theme.background)
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
            })
            .child(attachment_spinner(cx))
            .child(
                remove_button(cx)
                    .debug_selector(|| "cancel-email-read".into())
                    .aria_label("Cancel reading the email")
                    .on_click(cx.listener(move |this, _, _, cx| this.cancel_email_read(id, cx))),
            )
    }

    fn render_attachment_chip(&self, ix: usize, path: &Path, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let state = self.upload_state(path);
        let copying = matches!(state, Some(UploadState::Copying(_)));
        let file = Arc::<Path>::from(path);
        let tip = attachment_tooltip(path, state);
        div()
            .id(file.clone())
            .relative()
            .h(rpx(64.))
            .w(rpx(if subject_and_sender(path).is_some() {
                220.
            } else {
                64.
            }))
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(match state {
                Some(UploadState::Failed(_)) => theme.danger,
                _ => theme.border.opacity(0.8),
            })
            .bg(theme.background)
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
            .child(render_attachment_preview(path, copying))
            .when(copying, |el| el.child(attachment_spinner(cx)))
            .child(self.render_remove_attachment(ix, file, cx))
    }

    fn render_remove_attachment(
        &self,
        ix: usize,
        file: Arc<Path>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let owner = self.composer.draft_owner.clone();
        let name = file.file_name().unwrap_or(file.as_os_str()).to_owned();
        remove_button(cx)
            .debug_selector(|| format!("remove-attachment-{ix}"))
            .aria_label(format!("Remove {}", name.to_string_lossy()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.body_view()
                    && this.composer.draft_owner == owner
                    && this.session.selected == owner
                {
                    this.remove_attachment(&file, cx);
                }
            }))
    }
}

/// The × in the corner of a chip.
fn remove_button(cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let background = theme.background;
    div()
        .id("remove-attachment")
        .role(Role::Button)
        .absolute()
        .top_1()
        .right_1()
        .size(rpx(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(background.opacity(0.8))
        .hover(move |el| el.bg(background.opacity(0.9)))
        .cursor_pointer()
        .child(Icon::new(Lucide::X).size(rpx(12.)))
}

fn attachment_tooltip(path: &Path, state: Option<&UploadState>) -> String {
    match state {
        Some(UploadState::Failed(error)) => format!("{}\n{error}", path.display()),
        Some(UploadState::Copying(_)) => format!("{}\nCopying...", path.display()),
        _ => path.display().to_string(),
    }
}

fn render_attachment_preview(path: &Path, copying: bool) -> Div {
    div()
        .size_full()
        .when(copying, |el| el.opacity(0.5))
        .child(attachment_preview(path))
}

fn attachment_spinner(cx: &Context<ChatView>) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(Spinner::new().color(cx.theme().foreground))
}
