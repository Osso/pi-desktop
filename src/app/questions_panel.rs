//! The `ask_questions` panel: an inbox question or the open session's
//! request, with option keys, one text input per question, and its answer.

use super::hosts::Selected;
use super::*;
use base64::Engine as _;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Enter, MoveDown, MovePageDown, MovePageUp, MoveUp, Paste};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_widgets::Palette;
use std::sync::Arc;

/// An option's picture with the digit beside it. Two fit in the card.
const PICTURED_OPTION_WIDTH: f32 = 380.;

impl ChatView {
    /// The questions the form should show: an inbox question the user
    /// opened, else the open session's active request.
    fn wanted_questions(&self) -> Option<(Option<usize>, &crate::questions::QuestionsRequest)> {
        if matches!(
            self.view,
            View::AccessRequests
                | View::Sessions(_)
                | View::NewSession(_)
                | View::Inbox {
                    open: Some(super::InboxOpen::Secret(..))
                }
        ) {
            return None;
        }
        match self.inbox_open() {
            Some((host, id)) => self
                .hosts
                .question(host, id)
                .map(|q| (Some(host), &q.request)),
            None => match self.session.main.active_questions() {
                Some(request) => Some((None, request)),
                // Asked before this client attached: answer it through the server.
                None => self.session.selected.as_ref().and_then(|s| {
                    self.hosts
                        .session_question(s.host, &s.session_id, &self.closed_questions)
                        .map(|(storage, q)| (Some(storage), &q.request))
                }),
            },
        }
    }

    /// Whether the open session's `ask_questions` call `tool_call_id` waits
    /// for an answer; a form the user closed for it is offered again.
    pub(super) fn reopen_questions_of_call(&mut self, tool_call_id: &str) -> bool {
        if self.session.main.asks_in_call(tool_call_id) {
            return true;
        }
        let Some(selected) = &self.session.selected else {
            return false;
        };
        let listed =
            self.hosts
                .session_question_of_call(selected.host, &selected.session_id, tool_call_id);
        let Some((storage, question)) = listed else {
            return false;
        };
        if let Some(closed) = self.closed_questions.get_mut(&storage) {
            closed.remove(question.id());
        }
        true
    }

    /// Give the keyboard to the questions form's first answer field.
    pub(super) fn focus_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.questions.as_ref().and_then(|p| p.inputs.first());
        if let Some(input) = first {
            self.reveal_question(cx);
            input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn reveal_question(&self, cx: &mut Context<Self>) {
        if !self.body_view() {
            let tail = self.shown().rows().len();
            self.scroller
                .update(cx, |list, cx| list.scroll_to_item(tail, cx));
        }
    }

    /// Rebuild the questions panel when the wanted request changed.
    pub(super) fn sync_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let left_inbox = self.clear_stale_inbox_selection();
        let shown = self
            .questions
            .as_ref()
            .map(|p| (p.inbox, p.form.request.id.as_str()));
        let wanted = self.wanted_questions();
        if wanted.map(|(inbox, r)| (inbox, r.id.as_str())) == shown {
            // A lost answer can return after its form was shown again.
            self.restore_question_draft(window, cx);
            return;
        }
        let wanted = wanted.map(|(inbox, request)| (inbox, request.clone()));
        // The same request by another route (after a reattach, the server's
        // list): keep what was typed, and answer it by the new route.
        if let (Some(panel), Some((inbox, request))) = (self.questions.as_mut(), &wanted)
            && let Some((host, listed_id)) = panel.listing_on_route_change(*inbox, request)
            && let Some(listed) = self.hosts.question(host, listed_id)
            && self
                .session
                .selected
                .as_ref()
                .is_some_and(|s| s.host == host && listed.pending_from_main_session(&s.session_id))
            && same_request(&panel.form.request, request)
        {
            panel.inbox = *inbox;
            panel.form.request = request.clone();
            return;
        }
        let kept_answer = self.keep_replaced_answer(left_inbox, cx);
        self.questions = wanted.map(|(inbox, request)| {
            let owner = self.question_asker(inbox, &request);
            QuestionsPanel::new(owner, inbox, request, window, cx)
        });
        self.load_question_pictures(cx);
        if self.picker.is_none() && !self.new_session_shown() && !self.inbox_list_only() {
            if kept_answer && self.questions.is_none() {
                // The prompt box now holds the answer: a late Ctrl+Enter must not
                // send it. Typing still goes there.
                self.root_focus.focus(window, cx);
            } else {
                self.focus_after_question_change(window, cx);
            }
        }
        self.restore_question_draft(window, cx);
    }

    /// Another form replaces the shown one. True when its question is gone and
    /// its answer went to the prompt box.
    fn keep_replaced_answer(&mut self, left_inbox: bool, cx: &mut Context<Self>) -> bool {
        if left_inbox || self.shown_question_is_gone() {
            return self.keep_answer_of_closed_question(cx);
        }
        self.park_question_draft(cx);
        false
    }

    /// Whether the form's question is no longer open, rather than out of view.
    fn shown_question_is_gone(&self) -> bool {
        let Some(panel) = &self.questions else {
            return false;
        };
        let id = panel.form.request.id.as_str();
        match panel.inbox {
            Some(host) => self.hosts.question(host, id).is_none(),
            None => {
                panel.owner == self.session.selected
                    && self
                        .session
                        .main
                        .questions()
                        .all(|request| request.id != id)
            }
        }
    }

    /// The session that asked; None for an approval, whose answer is no message.
    fn question_asker(
        &self,
        inbox: Option<usize>,
        request: &crate::questions::QuestionsRequest,
    ) -> Option<Selected> {
        if request.is_approval() {
            return None;
        }
        let Some(host) = inbox else {
            return self.session.selected.clone();
        };
        let (host, session_id) = self.hosts.question_session(host, &request.id)?;
        Some(Selected { host, session_id })
    }

    pub(super) fn focus_after_question_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.image_viewer.keeps_focus() {
            return;
        }
        if self.questions.is_some() {
            self.focus_questions(window, cx);
        } else if !self.body_view() {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// Answer questions from the keyboard: Up/Down highlight an option,
    /// Enter picks it, 1-9 pick that option of the current question (while
    /// its Other field is empty), Ctrl+Enter sends the answers, Esc closes.
    /// Typing goes to the Other field. True when handled.
    pub(super) fn on_questions_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.inbox_list_only() {
            return false;
        }
        let Some(panel) = self.questions.as_ref() else {
            return false;
        };
        let m = &keystroke.modifiers;
        let key = keystroke.key.as_str();
        if key == "enter" && m.control && !m.alt && !m.shift {
            self.finish_questions(true, window, cx);
            return true;
        }
        if m.control || m.alt || m.platform {
            return false;
        }
        if key == "escape" {
            self.finish_questions(false, window, cx);
            return true;
        }
        // Typed into the composer or another panel, the keys are text.
        let form_has_keys =
            panel.focus.contains_focused(window, cx) || self.root_focus.is_focused(window);
        form_has_keys && self.on_option_key(key, m.shift, window, cx)
    }

    /// Textarea actions run before the panel's key listener. Only an empty Other
    /// field yields its navigation keys to the option list.
    fn capture_option_key(
        &mut self,
        qi: usize,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = &self.questions else { return };
        if !self.body_view() && matches!(key, "pageup" | "pagedown") {
            self.scroll_page(if key == "pageup" { -1. } else { 1. }, window, cx);
            cx.stop_propagation();
            return;
        }
        if panel.input_owns_keys(qi, panel.inputs[qi].read(cx)) {
            return;
        }
        if self.on_option_key(key, false, window, cx) {
            cx.stop_propagation();
        }
    }

    /// Up/Down highlight an option, Enter picks it, 1-9 pick that option of
    /// the current question. True when handled.
    fn on_option_key(
        &mut self,
        key: &str,
        shift: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.questions.as_mut() else {
            return false;
        };
        let pick = match key {
            "pageup" | "pagedown" if !shift && panel.scroll.max_offset().y > px(0.) => {
                let page = panel.scroll.bounds().size.height * 0.9;
                let mut offset = panel.scroll.offset();
                offset.y += if key == "pageup" { page } else { -page };
                panel.scroll.set_offset(offset);
                cx.notify();
                return true;
            }
            "up" | "down" => {
                panel.cursor =
                    step_option(&panel.form.request.questions, panel.cursor, key == "down");
                cx.notify();
                return true;
            }
            "enter" if !shift => panel.cursor,
            key => panel.numbered_pick(key, window, cx),
        };
        let Some((qi, oi)) = pick else {
            return false;
        };
        self.pick_option(qi, oi, cx);
        true
    }

    /// Choose option `oi` of question `qi` and move the highlight there; a
    /// single-choice question then hands it to the next question.
    fn pick_option(&mut self, qi: usize, oi: usize, cx: &mut Context<Self>) {
        let Some(panel) = self.questions.as_mut() else {
            return;
        };
        let question = &panel.form.request.questions[qi];
        let label = question.options[oi].label.clone();
        let multi = question.multi_select;
        panel.form.choose(qi, &label);
        let questions = &panel.form.request.questions;
        panel.cursor = match multi {
            true => Some((qi, oi)),
            false => (qi + 1..questions.len())
                .find(|&next| !questions[next].options.is_empty())
                .map(|next| (next, 0))
                .or(Some((qi, oi))),
        };
        cx.notify();
    }

    fn choose(&mut self, question: usize, label: &str, cx: &mut Context<Self>) {
        if let Some(panel) = self.questions.as_mut() {
            panel.form.choose(question, label);
            cx.notify();
        }
    }

    fn paste_answer_image(&mut self, qi: usize, cx: &mut Context<Self>) {
        let Some(ClipboardEntry::Image(image)) = cx
            .read_from_clipboard()
            .and_then(|item| item.entries.into_iter().next())
        else {
            return;
        };
        cx.stop_propagation();
        let Some(panel) = self.questions.as_mut() else {
            return;
        };
        if panel.is_approval(&self.hosts) {
            panel.image_error = Some("Approval questions do not accept images.");
            cx.notify();
            return;
        }
        if panel.images.iter().map(Vec::len).sum::<usize>() >= 4 {
            panel.image_error = Some("Attach up to four images per question form.");
            cx.notify();
            return;
        }
        let bytes = panel
            .images
            .iter()
            .flatten()
            .map(|image| image.bytes.len())
            .sum::<usize>();
        if bytes + image.bytes.len() > 4 * 1024 * 1024 {
            panel.image_error = Some("Images must total 4 MiB or less per question form.");
            cx.notify();
            return;
        }
        if !matches!(
            image.format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::Webp
        ) {
            panel.image_error = Some("Paste a PNG, JPEG, GIF or WebP image.");
            cx.notify();
            return;
        }
        panel.image_error = None;
        panel.images[qi].push(Arc::new(image));
        cx.notify();
    }

    /// Copy the "Other"/free-text inputs into the form.
    pub(super) fn read_question_inputs(&mut self, cx: &App) {
        if let Some(panel) = self.questions.as_mut() {
            let mut number = 0;
            for (i, input) in panel.inputs.iter().enumerate() {
                let value = input.read(cx).value();
                if panel.images[i].is_empty() {
                    panel.form.set_other(i, &value);
                    continue;
                }
                let mut text = value.to_string();
                for _ in &panel.images[i] {
                    number += 1;
                    text.push_str(&format!(" [image {number}]"));
                }
                panel.form.set_other(i, &text);
            }
        }
    }

    /// Send the answers (once complete) or a cancellation for the active request.
    pub(super) fn finish_questions(
        &mut self,
        answered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.read_question_inputs(cx);
        let Some(panel) = self.questions.as_ref() else {
            return;
        };
        if answered && !panel.form.is_complete() {
            return;
        }
        let closed = match panel.inbox {
            Some(host) => self.close_inbox_questions(host, answered, cx),
            None => self.close_live_questions(answered, cx),
        };
        if !closed {
            return;
        }
        self.questions = None;
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// An inbox question: the answer goes to its machine; closing the form
    /// leaves it open there, except a Secrets Broker approval, which closing
    /// denies at once. False when the answer cannot be sent.
    fn close_inbox_questions(
        &mut self,
        host: usize,
        answered: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.questions.as_ref() else {
            return false;
        };
        let id = &panel.form.request.id;
        if self.hosts.question(host, id).is_none() {
            // The next render says that the question is gone and keeps the answer.
            cx.notify();
            return false;
        }
        let cancel = !answered && panel.form.request.is_approval();
        let sent = match (answered, cancel) {
            (true, _) => self.hosts.answer_with_images(
                host,
                id,
                panel.form.answers(),
                panel.encoded_images(),
            ),
            (false, true) => self.hosts.cancel(host, id),
            (false, false) => Ok(()),
        };
        if let Err(error) = sent {
            self.notice(error, true, cx);
            return false;
        }
        let id = id.clone();
        if answered {
            self.remember_sent_answer(cx);
        } else if !cancel {
            self.park_question_draft(cx);
        }
        self.closed_questions.entry(host).or_default().insert(id);
        if let View::Inbox { open } = &mut self.view {
            *open = None;
        }
        if answered || cancel {
            self.flush(cx);
        }
        true
    }

    /// Respond to the session's live request. False when the form shows a
    /// request the session has already withdrawn or replaced, or when the
    /// response cannot be sent.
    fn close_live_questions(&mut self, answered: bool, cx: &mut Context<Self>) -> bool {
        let Some(panel) = self.questions.as_ref() else {
            return false;
        };
        let id = &panel.form.request.id;
        if self
            .session
            .main
            .active_questions()
            .is_none_or(|active| active.id != *id)
        {
            cx.notify();
            return false;
        }
        let response = panel.live_response(answered);
        let id = id.clone();
        // Before the send, which can find out that the link has ended.
        if answered {
            self.remember_sent_answer(cx);
        }
        if let Err(error) = self.queue_rpc(response, cx) {
            if let Some(selected) = &self.session.selected {
                self.sent_answers.remove(&(selected.host, id));
            }
            self.notice(error, true, cx);
            return false;
        }
        self.session.main.close_questions(&id);
        // The server lists the live dialog until it receives the response.
        if let Some(selected) = &self.session.selected {
            self.closed_questions
                .entry(selected.host)
                .or_default()
                .insert(format!("{}:{id}", selected.session_id));
        }
        true
    }

    pub(super) fn render_questions(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.read_question_inputs(cx);
        let panel = self.questions.as_ref()?;
        let form = &panel.form;
        let source = panel
            .inbox
            .map(|host| self.inbox_source(host, &form.request.id));
        Some(
            question_card(cx)
                .id(&panel.focus)
                .track_focus(&panel.focus)
                .gap_3()
                .min_h_0()
                .w_full()
                .max_w(rpx(composer_card::COMPOSER_WIDTH))
                .mx_auto()
                .child(panel.render_content(source, &self.hosts, self.body_view(), cx))
                .children(
                    panel
                        .image_error
                        .map(|error| div().text_sm().text_color(tokens::error(cx)).child(error)),
                )
                .child(panel.render_actions(cx))
                .into_any_element(),
        )
    }
}

/// A flat card, slightly lighter than the page. Its answers carry the lines.
fn question_card(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex().p_3().rounded_lg().bg(theme
        .colors
        .background
        .blend(theme.foreground.opacity(0.045)))
}

fn question_title(qi: usize, count: usize, header: Option<&str>) -> String {
    match (header, count) {
        (Some(header), 1) => header.to_owned(),
        (Some(header), _) => format!("Question {} of {count} · {header}", qi + 1),
        (None, 1) => String::new(),
        (None, _) => format!("Question {} of {count}", qi + 1),
    }
}

/// The longest first paragraph that reads as a heading.
const MAX_LEAD_CHARS: usize = 200;

/// The first paragraph, shown with emphasis, and the text after it. A long
/// first paragraph or a code block gets no emphasis.
fn split_lead(text: &str) -> (Option<&str>, Option<&str>) {
    let text = text.trim();
    let (lead, details) = match text.split_once("\n\n") {
        Some((lead, details)) => (lead, Some(details)),
        None => (text, None),
    };
    if lead.contains("```") || lead.chars().count() > MAX_LEAD_CHARS {
        return (None, Some(text));
    }
    (Some(lead), details)
}

fn render_question_title(title: String, cx: &App) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tokens::awaiting_input(cx))
        .child(title)
}

/// A press that moved selected text of the option instead of picking it.
fn is_drag(event: &ClickEvent) -> bool {
    let ClickEvent::Mouse(click) = event else {
        return false;
    };
    (click.up.position - click.down.position).magnitude() > 4.
}

/// One flat answer with a bar at its left; only a pointed-at, highlighted or
/// picked answer has a tint.
fn option_row(picked: bool, highlighted: bool, p: &Palette) -> Div {
    let hover = p.hover;
    h_flex()
        .max_w_full()
        .items_start()
        .gap(rpx(8.))
        .px(rpx(8.))
        .py(rpx(3.))
        .border_l_2()
        .border_color(p.text.opacity(0.22))
        .cursor_pointer()
        .map(|row| match (picked, highlighted) {
            (true, _) => row.bg(p.accent.opacity(0.14)).border_color(p.accent),
            (false, true) => row.bg(hover),
            (false, false) => row.hover(move |row| row.bg(hover)),
        })
}

/// The label with its description below.
fn option_text(label: &str, description: Option<Div>, p: &Palette) -> Div {
    v_flex()
        .min_w_0()
        .flex_1()
        .gap(rpx(2.))
        .child(option_title(label, p))
        .children(description)
}

fn option_description(text: impl IntoElement, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(tokens::muted_text(cx))
        .child(text)
}

/// The digit that picks the option, or a check once it is picked.
fn option_mark(oi: usize, picked: bool, p: &Palette) -> Div {
    let mark = h_flex()
        .flex_none()
        .justify_center()
        .size(rpx(20.))
        .text_xs();
    if picked {
        return mark
            .text_color(p.accent_text())
            .child(Icon::new(IconName::Check).size(rpx(14.)));
    }
    let digit = (oi < 9).then(|| (oi + 1).to_string());
    mark.text_color(p.text_muted).children(digit)
}

/// The label; the asker's "(Recommended)" ending shows as a tag.
fn option_title(label: &str, p: &Palette) -> Div {
    let (name, recommended) = split_recommended(label);
    h_flex()
        .flex_wrap()
        .gap_x(rpx(8.))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .child(div().min_w_0().child(name.to_owned()))
        .when(recommended, |title| {
            title.child(
                div()
                    .text_xs()
                    .text_color(p.text_muted)
                    .child("Recommended"),
            )
        })
}

fn split_recommended(label: &str) -> (&str, bool) {
    match label.strip_suffix("(Recommended)") {
        Some(name) if !name.trim().is_empty() => (name.trim_end(), true),
        _ => (label, false),
    }
}

/// The open `ask_questions` request with one text input per question.
pub(super) struct QuestionsPanel {
    /// The session that asked; None for an approval.
    pub(super) owner: Option<Selected>,
    pub(super) form: QuestionsForm,
    /// Tracked by the whole panel: its option keys apply while it holds the keyboard.
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The machine of an inbox question; None for the open session's request.
    pub(super) inbox: Option<usize>,
    pub(super) inputs: Vec<Entity<TextareaState>>,
    pub(super) images: Vec<Vec<Arc<Image>>>,
    image_error: Option<&'static str>,
    pub(super) pictures: question_pictures::QuestionPictures,
    /// The option Up/Down highlights and Enter picks: (question, option).
    cursor: Option<(usize, usize)>,
    _subscriptions: Vec<Subscription>,
}

impl QuestionsPanel {
    /// The answer with its pictures, or the refusal to answer.
    fn live_response(&self, answered: bool) -> Value {
        if !answered {
            return self.form.cancel_response();
        }
        let mut response = self.form.response();
        let images = self.encoded_images();
        if !images.is_empty() {
            response["images"] = Value::Array(images);
        }
        response
    }

    fn encoded_images(&self) -> Vec<Value> {
        let mut images = Vec::new();
        for (question, attachments) in self.form.request.questions.iter().zip(&self.images) {
            for image in attachments {
                let data = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
                let mime = image.format.mime_type();
                let mut content = json!({"question":question.question,"mimeType":mime});
                content["data"] = Value::String(data);
                images.push(content);
            }
        }
        images
    }

    pub(super) fn is_approval(&self, hosts: &Hosts) -> bool {
        self.form.request.is_approval()
            || self
                .inbox
                .and_then(|host| hosts.question(host, &self.form.request.id))
                .is_some_and(|question| question.authsudo)
    }

    fn quick_replies(&self, qi: usize) -> Div {
        let replies = [
            (
                "restriction",
                "Why this restriction?",
                "Where does this restriction come from? It shouldn’t exist.",
            ),
            (
                "decide",
                "You decide",
                "Choose the best answer based on the available evidence and proceed.",
            ),
        ];
        h_flex()
            .flex_wrap()
            .gap_1()
            .children(replies.map(|(id, label, text)| {
                let input = self.inputs[qi].clone();
                Button::new((id, qi))
                    .small()
                    .ghost()
                    .label(label)
                    .debug_selector(move || format!("quick-{id}-{qi}"))
                    .on_click(move |_, window, cx| {
                        input.update(cx, |input, cx| {
                            input.focus(window, cx);
                            input.insert(text.to_owned(), window, cx);
                        });
                    })
            }))
    }

    /// Where links and pictures of the question come from.
    pub(super) fn link_origin(&self) -> image_view::LinkOrigin {
        self.inbox.map_or(image_view::LinkOrigin::Session, |host| {
            image_view::LinkOrigin::Inbox {
                host,
                question_id: self.form.request.id.clone(),
            }
        })
    }

    fn render_content(
        &self,
        source: Option<String>,
        hosts: &Hosts,
        standalone: bool,
        cx: &Context<ChatView>,
    ) -> impl IntoElement + use<> {
        let show_replies = !self.is_approval(hosts);
        let origin = self.link_origin();
        let view = cx.weak_entity();
        let questions = self
            .form
            .request
            .questions
            .iter()
            .enumerate()
            .map(|(qi, q)| {
                self.render_question(qi, q, &view, &origin, cx)
                    .when(show_replies, |row| row.child(self.quick_replies(qi)))
            });
        let content = v_flex()
            .flex_none()
            .pr_3()
            .gap_3()
            .children(source.map(|label| {
                div()
                    .text_xs()
                    .text_color(tokens::muted_text(cx))
                    .child(label)
            }))
            .children(questions);
        content.when(standalone, |content| self.scroll_area(content))
    }

    fn scroll_area(&self, content: Div) -> Div {
        let area = v_flex()
            .id("questions-scroll")
            .debug_selector(|| "question-scroll".into())
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(content);
        let bar = Scrollbar::vertical(&self.scroll)
            .mode(ScrollbarMode::Always)
            .viewport_from_layout();
        v_flex()
            .relative()
            .min_h_0()
            .child(area)
            .child(div().absolute().inset_0().child(bar))
    }

    fn render_actions(&self, cx: &Context<ChatView>) -> Div {
        let dismiss = if self.inbox.is_some() {
            "Close"
        } else {
            "Cancel"
        };
        h_flex()
            .gap_2()
            .justify_end()
            .flex_none()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(tokens::muted_text(cx))
                    .child("1–9 pick  ·  ↑↓ Enter pick  ·  Ctrl+Enter answer  ·  Esc close"),
            )
            .child(Button::new("questions-cancel").label(dismiss).on_click(
                cx.listener(|this, _, window, cx| this.finish_questions(false, window, cx)),
            ))
            .child(
                Button::new("questions-submit")
                    .debug_selector(|| "question-submit".into())
                    .label("Answer")
                    .primary()
                    .disabled(!self.form.is_complete())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.finish_questions(true, window, cx)),
                    ),
            )
    }

    fn render_question(
        &self,
        qi: usize,
        question: &crate::questions::Question,
        view: &WeakEntity<ChatView>,
        origin: &image_view::LinkOrigin,
        cx: &Context<ChatView>,
    ) -> Div {
        let count = self.form.request.questions.len();
        let title = question_title(qi, count, question.header.as_deref());
        let options = question
            .options
            .iter()
            .enumerate()
            .map(|(oi, option)| self.render_option(qi, oi, option, view, origin, cx));
        let described = question.options.iter().any(|o| o.description.is_some());
        let pictured = question.options.iter().any(|o| o.image.is_some());
        let options = match (pictured, described) {
            // Side by side, to compare the pictures.
            (true, _) => h_flex()
                .flex_wrap()
                .items_start()
                .gap(rpx(10.))
                .children(options.map(|row| row.w(rpx(PICTURED_OPTION_WIDTH)).max_w_full())),
            (false, true) => v_flex()
                .gap(rpx(10.))
                .children(options.map(|row| row.w_full())),
            (false, false) => h_flex().flex_wrap().gap(rpx(6.)).children(options),
        };
        // One question needs no box inside the panel's own.
        v_flex()
            .gap_2()
            .when(count > 1, |el| {
                el.p_3()
                    .rounded_md()
                    .border_l_4()
                    .border_color(tokens::awaiting_input(cx))
                    .bg(cx.theme().foreground.opacity(0.04))
            })
            .when(!title.is_empty(), |el| {
                el.child(render_question_title(title, cx))
            })
            .child(self.render_question_text(qi, question, view, origin))
            .children(question.image.as_deref().and_then(|path| {
                let id = format!("question-picture-{qi}");
                self.pictures
                    .render(path, id, question_pictures::QUESTION_PICTURE, cx)
            }))
            .when(question.multi_select, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(tokens::muted_text(cx))
                        .child("Choose any"),
                )
            })
            .child(options)
            .child(self.answer_input(qi, cx))
            .when(!self.images[qi].is_empty(), |row| {
                row.child(self.answer_images(qi, cx))
            })
    }

    fn answer_input(&self, qi: usize, cx: &Context<ChatView>) -> Div {
        div()
            .capture_action(cx.listener(move |this, _: &MovePageUp, window, cx| {
                this.capture_option_key(qi, "pageup", window, cx);
            }))
            .capture_action(cx.listener(move |this, _: &MovePageDown, window, cx| {
                this.capture_option_key(qi, "pagedown", window, cx);
            }))
            .capture_action(cx.listener(move |this, _: &MoveUp, window, cx| {
                this.capture_option_key(qi, "up", window, cx);
            }))
            .capture_action(cx.listener(move |this, _: &MoveDown, window, cx| {
                this.capture_option_key(qi, "down", window, cx);
            }))
            .capture_action(cx.listener(move |this, enter: &Enter, window, cx| {
                if !enter.shift {
                    this.capture_option_key(qi, "enter", window, cx);
                }
            }))
            .capture_action(
                cx.listener(move |this, _: &Paste, _, cx| this.paste_answer_image(qi, cx)),
            )
            .child(super::field::field(
                Textarea::new(&self.inputs[qi]),
                &self.inputs[qi],
                cx,
            ))
    }

    fn answer_images(&self, qi: usize, cx: &Context<ChatView>) -> Div {
        let chips = self.images[qi].iter().enumerate().map(|(index, image)| {
            let id = format!("question-image-remove-{qi}-{index}");
            let pasted = image.clone();
            let remove = Button::new(SharedString::from(id.clone()))
                .label("Remove")
                .ghost()
                .debug_selector(move || id.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(panel) = &mut this.questions
                        && let Some(images) = panel.images.get_mut(qi)
                        && images
                            .get(index)
                            .is_some_and(|image| Arc::ptr_eq(image, &pasted))
                    {
                        images.remove(index);
                        panel.image_error = None;
                        cx.notify();
                    }
                }));
            h_flex()
                .gap_1()
                .child(
                    img(image.clone())
                        .size(rpx(64.))
                        .object_fit(ObjectFit::Contain),
                )
                .child(remove)
        });
        h_flex().flex_wrap().gap_2().children(chips)
    }

    fn render_question_text(
        &self,
        qi: usize,
        question: &crate::questions::Question,
        view: &WeakEntity<ChatView>,
        origin: &image_view::LinkOrigin,
    ) -> Div {
        let (lead, details) = split_lead(&question.question);
        let id = format!("question-{}-{qi}", self.form.request.id);
        // Selectable, so the text can be copied.
        v_flex()
            .gap_2()
            .text_sm()
            .debug_selector(move || format!("question-text-{qi}"))
            .children(lead.map(|lead| {
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(selectable_text(format!("{id}-lead"), lead, view, origin))
            }))
            .children(details.map(|details| {
                div()
                    .debug_selector(move || format!("question-details-{qi}"))
                    .child(selectable_text(id.clone(), details, view, origin))
            }))
    }

    /// One option as one target: its digit, its label and its description.
    fn render_option(
        &self,
        qi: usize,
        oi: usize,
        option: &crate::questions::Choice,
        view: &WeakEntity<ChatView>,
        origin: &image_view::LinkOrigin,
        cx: &Context<ChatView>,
    ) -> Stateful<Div> {
        let p = Palette::of(cx);
        let picked = self.form.is_selected(qi, &option.label);
        let label = option.label.clone();
        let description = option.description.as_ref().map(|description| {
            let id = format!("question-{}-{qi}-{oi}", self.form.request.id);
            option_description(selectable_text(id, description, view, origin), cx)
                .debug_selector(move || format!("question-description-{qi}-{oi}"))
        });
        option_row(picked, self.cursor == Some((qi, oi)), &p)
            .id(("question-option", qi * 16 + oi))
            .debug_selector(move || format!("question-choice-{qi}-{oi}"))
            .role(Role::Button)
            .aria_label(super::dialog::option_label(oi, &option.label))
            .aria_toggled(picked.into())
            .focusable()
            .tab_stop(true)
            .focus_visible(|row| row.border_color(p.accent))
            // The answer field keeps the keyboard.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, event, _, cx| {
                if !is_drag(event) {
                    this.choose(qi, &label, cx);
                }
            }))
            .child(option_mark(oi, picked, &p))
            .child(option_text(&option.label, description, &p).children(
                option.image.as_deref().and_then(|path| {
                    let id = format!("question-picture-{qi}-{oi}");
                    self.pictures
                        .render(path, id, question_pictures::OPTION_PICTURE, cx)
                }),
            ))
    }

    /// Free text and started Other answers keep navigation keys and digits.
    fn input_owns_keys(&self, qi: usize, input: &TextareaState) -> bool {
        self.form.request.questions[qi].options.is_empty()
            || !self.images[qi].is_empty()
            || input.text().len() != 0
    }

    fn numbered_pick(&self, key: &str, window: &Window, cx: &App) -> Option<(usize, usize)> {
        let digit = key.parse::<usize>().ok().filter(|d| (1..=9).contains(d))?;
        // A free-text field or a started Other answer owns its digits,
        // even when the next unanswered question has numbered options.
        if self.inputs.iter().enumerate().any(|(qi, input)| {
            let input = input.read(cx);
            input.focus_handle(cx).is_focused(window) && self.input_owns_keys(qi, input)
        }) {
            return None;
        }
        let pick = numbered_option(&self.form, self.cursor, digit);
        // A digit typed into a started Other answer is text.
        if pick.is_some_and(|(qi, _)| self.inputs[qi].read(cx).text().len() != 0) {
            return None;
        }
        pick
    }

    fn new(
        owner: Option<Selected>,
        inbox: Option<usize>,
        request: crate::questions::QuestionsRequest,
        window: &mut Window,
        cx: &mut Context<ChatView>,
    ) -> Self {
        let inputs = Self::create_inputs(&request, window, cx);
        let subscriptions = inputs
            .iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter {
                        secondary: true, ..
                    } = event
                    {
                        this.finish_questions(true, window, cx);
                    }
                    cx.notify();
                })
            })
            .collect();
        QuestionsPanel {
            owner,
            form: QuestionsForm::new(request),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            inbox,
            images: vec![Vec::new(); inputs.len()],
            image_error: None,
            pictures: Default::default(),
            inputs,
            cursor: None,
            _subscriptions: subscriptions,
        }
    }

    fn create_inputs(
        request: &crate::questions::QuestionsRequest,
        window: &mut Window,
        cx: &mut Context<ChatView>,
    ) -> Vec<Entity<TextareaState>> {
        request
            .questions
            .iter()
            .map(|q| {
                let placeholder = if q.options.is_empty() {
                    "Answer"
                } else {
                    "Other: write your own answer"
                };
                // Shift+Enter adds a line; Enter stays the form's key.
                cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, 8)
                        .submit_on_enter(true)
                        .placeholder(placeholder)
                })
            })
            .collect()
    }

    /// Only a switch between a live dialog and a listed question can transfer a draft.
    fn listing_on_route_change<'a>(
        &'a self,
        inbox: Option<usize>,
        request: &'a crate::questions::QuestionsRequest,
    ) -> Option<(usize, &'a str)> {
        match (self.inbox, inbox) {
            (None, Some(host)) => Some((host, &request.id)),
            (Some(host), None) => Some((host, &self.form.request.id)),
            _ => None,
        }
    }
}

/// Whether `a` and `b` are one `ask_questions` request: the same call, or
/// the session's dialog `a` as the server lists it (`<session>:<id>`).
pub(super) fn same_request(
    a: &crate::questions::QuestionsRequest,
    b: &crate::questions::QuestionsRequest,
) -> bool {
    let listed_as = |dialog: &str, listed: &str| {
        listed
            .strip_suffix(dialog)
            .is_some_and(|session| session.ends_with(':'))
    };
    let same_call = match (&a.tool_call_id, &b.tool_call_id) {
        (Some(a), Some(b)) => a == b,
        _ => listed_as(&a.id, &b.id) || listed_as(&b.id, &a.id),
    };
    same_call && a.questions == b.questions
}

/// Move one option down or up, wrapping past questions with no options.
pub(super) fn step_option(
    questions: &[crate::questions::Question],
    cursor: Option<(usize, usize)>,
    down: bool,
) -> Option<(usize, usize)> {
    let cursor =
        cursor.filter(|&(q, o)| questions.get(q).is_some_and(|item| o < item.options.len()));
    if let Some((q, o)) = cursor {
        if down && o + 1 < questions[q].options.len() {
            return Some((q, o + 1));
        }
        if !down && o > 0 {
            return Some((q, o - 1));
        }
    }
    let start = cursor.map_or(0, |(q, _)| if down { q + 1 } else { q });
    let mut wrapped = (start..questions.len())
        .chain(0..start)
        .filter(|&q| !questions[q].options.is_empty());
    if down {
        wrapped.next().map(|q| (q, 0))
    } else {
        wrapped
            .next_back()
            .map(|q| (q, questions[q].options.len() - 1))
    }
}

/// The option digit `digit` (1-based) picks: in the highlighted question,
/// else the first unanswered one, else the first.
pub(super) fn numbered_option(
    form: &QuestionsForm,
    cursor: Option<(usize, usize)>,
    digit: usize,
) -> Option<(usize, usize)> {
    let questions = &form.request.questions;
    let qi = cursor
        .map(|(qi, _)| qi)
        .or_else(|| (0..questions.len()).find(|&i| !form.is_answered(i)))
        .unwrap_or(0);
    let oi = digit.checked_sub(1)?;
    (oi < questions.get(qi)?.options.len()).then_some((qi, oi))
}
