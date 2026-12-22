//! Attachment chips in the composer.
use super::*;
use crate::app::attach::{self, UploadState};
use std::path::Path;
use std::sync::Arc;

fn attachment_preview(path: &Path) -> AnyElement {
    if attach::image_mime_type(path).is_some() {
        return img(path.to_owned())
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element();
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

impl ChatView {
    /// Attachments as 64 px chips with a remove button.
    pub(super) fn render_attachments(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.composer.files.is_empty() {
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
                .into_any_element(),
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
            .size(rpx(64.))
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
        let theme = cx.theme();
        let owner = self.composer.draft_owner.clone();
        let name = file.file_name().unwrap_or(file.as_os_str()).to_owned();
        div()
            .id("remove-attachment")
            .debug_selector(|| format!("remove-attachment-{ix}"))
            .role(Role::Button)
            .aria_label(format!("Remove {}", name.to_string_lossy()))
            .absolute()
            .top_1()
            .right_1()
            .size(rpx(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .bg(theme.background.opacity(0.8))
            .hover(|el| el.bg(theme.background.opacity(0.9)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.body_view()
                    && this.composer.draft_owner == owner
                    && this.session.selected == owner
                {
                    this.remove_attachment(&file, cx);
                }
            }))
            .child(Icon::new(Lucide::X).size(rpx(12.)))
    }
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
