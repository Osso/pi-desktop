//! The window render: row context, timeline, body, bottom panel and window actions.

use super::*;
use gpui_kit::component::{WindowExt as _, notification::Notification};

impl ChatView {
    /// What the transcript's rows need to render, for `rows`.
    pub(super) fn row_context(&self, rows: &[Row], cx: &mut Context<Self>) -> rows::RowContext {
        let parent = self
            .session
            .child
            .as_ref()
            .map_or("main", |child| child.id.as_str());
        let running_calls = self
            .agents
            .visible(None)
            .filter(|job| job.parent_id.as_deref() == Some(parent))
            .filter_map(|job| job.background_call.as_deref())
            .collect();
        rows::RowContext {
            row_times: self.shown().row_times().to_vec(),
            view: cx.entity().downgrade(),
            expanded: self.row_display.expanded.clone(),
            rollback_session: self
                .session
                .selected
                .clone()
                .filter(|_| self.session.child.is_none() && !self.session.worker_stopped),
            child_tools: self.child_tool_targets().collect(),
            parent_tool: self.parent_tool_target(),
            slots: crate::worklog::slots(rows, &running_calls),
            cwd: self.session_cwd().into(),
            now_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            split_diff: self.diff.split,
        }
    }

    /// Build the scroller only when the transcript is visible.
    pub(super) fn render_timeline(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        // A full-page view can stop the poll without changing the selected child.
        self.schedule_background_poll(cx);
        let rows = self.shown().rows().to_vec();
        // Collapsed mailbox rows show plain previews. Parse the body on first expansion.
        for key in &self.row_display.expanded {
            if let Some(ix) = key
                .strip_prefix("incoming:")
                .and_then(|ix| ix.parse::<usize>().ok())
                && let Some(Row::Incoming(text)) = rows.get(ix)
                && let Some(slot @ None) = self.row_display.markdown.get_mut(ix)
            {
                *slot = Some(image_view::sync_message_markdown(text, None, cx));
            }
        }
        let markdown = self.row_display.markdown.clone();
        let heights = self.row_display.row_heights.clone();
        let row_cx = self.row_context(&rows, cx);
        MessageScroller::new(
            "transcript",
            self.scroller.clone(),
            move |ix, _, cx| match (rows.get(ix), markdown.get(ix)) {
                (Some(row), Some(md)) => {
                    let heights = heights.clone();
                    div()
                        .relative()
                        .child(rows::render_row(ix, row, md.as_ref(), &row_cx, cx))
                        .child(
                            canvas(
                                move |bounds, _, _| heights.record(ix, bounds.size.height),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .into_any_element()
                }
                _ => div().into_any_element(),
            },
        )
        .with_bottom_fade(cx.theme().background)
        .with_row_style(StyleRefinement::default().px_5().pb_0())
        .flex_1()
        .min_h_0()
    }
}

impl ChatView {
    /// Bring the frame's state up to date before anything reads it.
    pub(super) fn sync_before_render(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // gpui-kit does not tie the rem size to the theme's text size: without
        // this, every rem-based size stays at 16 px whatever the zoom.
        window.set_rem_size(cx.theme().font_size);
        for error in self.session_action_errors.drain(..) {
            log::warn!("{error}");
            window.push_notification(Notification::error(error), cx);
        }
        self.sync_questions(window, cx);
        if !self.body_view() {
            // Opening or dismissing a hidden transcript dialog must not move keyboard focus.
            self.sync_dialog(window, cx);
        }
        self.sync_login_inputs(window, cx);
        self.sync_quota_inputs(window, cx);
        self.stop_login_callbacks_off_page();
        self.sync_picker(window, cx);
        self.sync_new_session_machines(window, cx);
        self.sync_summary_edit(window, cx);
        self.swap_draft(window, cx);
        self.apply_composer_restore(window, cx);
        self.finish_window_restore();
    }

    /// With no prompt box, the root keeps the keyboard shortcuts. An open
    /// picker or page input owns the keyboard: it is not in the focus tree
    /// until this frame is drawn, so it would look unfocused here. With
    /// nothing focused at all (gpui blurs the window when the focused
    /// element is released, as a closed menu or panel), the root takes the
    /// keyboard whatever is shown: else no window key reaches the app.
    pub(super) fn keep_root_focus(
        &mut self,
        show_composer: bool,
        questions_visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input_owns_keyboard = show_composer
            || questions_visible
            || self.sessions_view().is_some()
            || self.new_session_shown()
            || self.logins_shown()
            || self.quotas_shown()
            || matches!(self.view, super::View::ProjectMove(_))
            || self.picker.is_some()
            || self.image_viewer.is_open();
        let root_lost_focus =
            self.inbox_list_only() || !self.root_focus.contains_focused(window, cx);
        let nothing_focused = window.focused(cx).is_none();
        if nothing_focused || (!input_owns_keyboard && root_lost_focus) {
            self.root_focus.focus(window, cx);
        }
    }

    /// The main body: a page shown in place of the transcript, or the transcript.
    pub(super) fn render_body(
        &mut self,
        sessions_body: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(sessions) = sessions_body {
            return sessions;
        }
        if let Some(page) = self.render_new_session_page(cx) {
            return page;
        }
        if self.access_requests_shown() {
            return self.render_access_requests(cx);
        }
        if self.logins_shown() {
            return self.render_logins(cx);
        }
        if let super::View::ProjectMove(page) = &self.view {
            return self.render_project_move(page, cx);
        }
        if self.quotas_shown() {
            return self.render_quotas(cx);
        }
        if let Some(inbox) = self.render_inbox_view(cx) {
            return inbox;
        }
        if self.session.loading && self.session.child.is_none() {
            return self.render_loading(cx).into_any_element();
        }
        if self.shown().rows().is_empty() && self.session.child.is_none() {
            return self.render_empty_state(cx).into_any_element();
        }
        div()
            .flex_1()
            .min_h_0()
            .pt_2()
            .flex()
            .flex_col()
            .debug_selector(|| "chat-timeline".into())
            .child(self.render_timeline(cx))
            .into_any_element()
    }

    /// Share only the space left after the header, composer and workflow bars.
    fn body_with_questions(
        &mut self,
        transcript: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.inbox_list_only() {
            return transcript;
        }
        let Some(question) = self.render_questions(cx) else {
            return transcript;
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(transcript)
            .when(!self.body_view(), |el| {
                el.children(self.render_working(cx).map(rows::column))
            })
            .child(v_flex().px_5().pt_2().max_h(relative(0.55)).child(question))
            .into_any_element()
    }

    /// Controls below the transcript and any pending question.
    pub(super) fn render_bottom(
        &mut self,
        show_composer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        use crate::workflows::WidgetPlacement;
        let bottom = v_flex().gap_2();
        if self.body_view() {
            return bottom.children(self.render_inbox_session(show_composer, window, cx));
        }
        let bottom = bottom
            .when(self.questions.is_none(), |el| {
                el.children(self.render_working(cx).map(rows::column))
            })
            .children(self.render_dialog(cx))
            .children(self.render_picker(cx))
            .children(self.render_widgets(WidgetPlacement::AboveEditor, cx))
            .children(self.render_above_composer(cx))
            .children(self.render_worker_stopped(cx));
        match show_composer && !self.session.worker_stopped {
            true => bottom.child(self.render_composer(window, cx)),
            false => bottom,
        }
        .children(self.render_widgets(WidgetPlacement::BelowEditor, cx))
    }

    /// The window-wide keyboard actions.
    pub(super) fn bind_chat_actions(root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(Self::cycle_thinking))
            .on_action(cx.listener(Self::rename_from_keyboard))
            .on_action(cx.listener(|this, _: &picker::QueueFollowUp, window, cx| {
                this.submit_follow_up(window, cx)
            }))
            .on_action(cx.listener(|this, _: &picker::Dequeue, _, cx| this.dequeue(cx)))
            .on_action(|_: &picker::ZoomIn, _, cx| crate::theme::zoom(1, cx))
            .on_action(|_: &picker::ZoomOut, _, cx| crate::theme::zoom(-1, cx))
            .on_action(cx.listener(|this, _: &picker::BackgroundTool, _, cx| {
                this.background_running_tool(cx)
            }))
            .on_action(cx.listener(|this, _: &picker::ToggleSidebar, window, cx| {
                this.toggle_sidebar(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &picker::ToggleDiff, _, cx| this.toggle_diff_panel(cx)),
            )
            .on_action(cx.listener(|this, _: &picker::NewSession, window, cx| {
                this.open_new_session_page(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &picker::ToggleInbox, window, cx| {
                if this.picker.is_none()
                    && this.session.dialog.is_none()
                    && !this.image_viewer.is_open()
                {
                    this.toggle_inbox_view(window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &picker::NextQuestion, _, cx| this.open_next_question(cx)),
            )
            .on_action(
                cx.listener(|this, _: &picker::ToggleSettings, _, cx| this.toggle_settings(cx)),
            )
            .on_action(cx.listener(|this, _: &picker::AllSessions, window, cx| {
                this.toggle_sessions_view(window, cx)
            }))
            .on_action(cx.listener(|this, _: &picker::NextRunning, _, cx| {
                this.switch_running(sidebar::RunningTarget::Step(1), cx)
            }))
            .on_action(cx.listener(|this, _: &picker::PreviousRunning, _, cx| {
                this.switch_running(sidebar::RunningTarget::Step(-1), cx)
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.on_window_key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            }))
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_before_render(window, cx);
        if matches!(self.view, View::Settings) {
            return self.render_settings(window, cx).into_any_element();
        }
        self.settings = Default::default();
        let questions_visible = self.questions.is_some() && !self.inbox_list_only();
        let inbox_session = self.inbox_session().is_some();
        let show_composer = self.composer_visible();
        self.restore_focus_after_navigation(show_composer, window, cx);
        self.keep_root_focus(show_composer, questions_visible, window, cx);
        let (sessions_search, sessions_body) = self.render_sessions_view(cx).unzip();
        let transcript = self.render_body(sessions_body, cx);
        let sidebar = self
            .sidebar
            .is_shown(window.viewport_size().width)
            .then(|| self.render_sidebar(window, cx));
        let diff_panel = self.diff.open.then(|| self.render_diff_panel(cx));
        let body_view = self.body_view();
        let transcript = self.body_with_questions(transcript, cx);
        let bottom = self.render_bottom(show_composer, window, cx);
        let show_bottom = !body_view || inbox_session;
        let column = self.render_transcript_column(
            sessions_search,
            transcript,
            bottom,
            show_bottom,
            body_view,
            cx,
        );
        self.render_chat_root(sidebar, column, diff_panel, window, cx)
            .into_any_element()
    }
}

impl ChatView {
    fn render_chat_root(
        &mut self,
        sidebar: Option<AnyElement>,
        column: Div,
        diff_panel: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let root = v_flex()
            .relative()
            .size_full()
            .key_context(picker::CHAT_CONTEXT)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.attach_files(paths.paths(), cx)
            }))
            .track_focus(&self.root_focus);
        Self::bind_chat_actions(root, cx)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(sidebar)
                    .child(column)
                    .children(diff_panel),
            )
            .children(self.render_image_viewer(window, cx))
    }

    fn render_transcript_column(
        &self,
        sessions_search: Option<AnyElement>,
        transcript: AnyElement,
        bottom: Div,
        show_bottom: bool,
        body_view: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(sessions_search.is_some(), |column| {
                Self::bind_sessions_actions(column, cx)
            })
            .child(self.render_header(sessions_search, cx))
            .when(!body_view, |el| el.children(self.render_agent_details(cx)))
            .child(transcript)
            // The inbox and the sessions list take the whole body;
            // only an inbox question's form shows under them.
            .when(show_bottom, |el| {
                el.child(
                    div()
                        .px_5()
                        .pt_2()
                        .pb_2()
                        .child(rows::column_of(composer_card::COMPOSER_WIDTH, bottom)),
                )
            })
            // Goal and mission under the prompt box, then the
            // footer: both belong to the main body, not the sidebar.
            .when(!body_view, |el| {
                el.children(self.render_goal_and_mission(cx).map(|goal| {
                    div()
                        .px_5()
                        .pb_2()
                        .child(rows::column_of(composer_card::COMPOSER_WIDTH, goal))
                }))
                .children(self.render_footer(cx))
            })
    }
}
