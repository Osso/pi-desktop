//! The window render: row context, timeline, body, bottom panel and window actions.

use super::composer::Pending;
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
        let chat = cx.entity();
        MessageScroller::new(
            "transcript",
            self.scroller.clone(),
            move |ix, window, cx| {
                let content = if ix == rows.len() {
                    chat.update(cx, |chat, cx| chat.conversation_controls(window, cx))
                        .into_any_element()
                } else {
                    rows::render_row(ix, &rows[ix], markdown[ix].as_ref(), &row_cx, cx)
                        .into_any_element()
                };
                let heights = heights.clone();
                div()
                    .relative()
                    .child(content)
                    .child(
                        canvas(
                            move |bounds, _, _| heights.record(ix, bounds.size.height),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .into_any_element()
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
        self.open_restored_session(cx);
        self.sync_questions(window, cx);
        for error in self.session_action_errors.drain(..) {
            log::warn!("{error}");
            window.push_notification(Notification::error(error), cx);
        }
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
        self.submit_after_wake(window, cx);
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
        let input_owns_keyboard = self.tasks.focused(window, cx)
            || show_composer
            || questions_visible
            || self.sessions_view().is_some()
            || self.new_session_shown()
            || self.logins_shown()
            || self.quotas_shown()
            || self.subscriptions_shown()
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
        window: &Window,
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
        if let View::Subscriptions(timeline) = self.view {
            return self.render_subscriptions(timeline, cx);
        }
        if let Some(inbox) = self.render_inbox_view(cx) {
            return self.body_with_questions(inbox, cx);
        }
        if self.session.loading && self.session.child.is_none() {
            return self.render_loading(cx).into_any_element();
        }
        if self.shown().rows().is_empty()
            && self.session.child.is_none()
            && self.questions.is_none()
        {
            return v_flex()
                .flex_1()
                .min_h_0()
                .child(self.render_empty_state(cx))
                .child(
                    div()
                        .px_5()
                        .py_2()
                        .child(self.conversation_controls(window, cx)),
                )
                .into_any_element();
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

    /// Only the Inbox has a separate list above the question.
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
            .child(v_flex().px_5().pt_2().min_h_0().child(question))
            .into_any_element()
    }

    /// The messages the shown agent has not read, at the end of its transcript.
    fn render_pending_messages(&self, window: &Window, cx: &App) -> Option<Div> {
        let (name, messages): (_, Vec<_>) = match self.session.child {
            Some(_) => {
                let steers = self.pending_steers().into_iter();
                let steers = steers.map(|text| (Pending::Steer, text, None));
                ("pending-steers", steers.collect())
            }
            None => ("queued-messages", self.composer.queue.pending().collect()),
        };
        (!messages.is_empty()).then(|| {
            let bubbles = messages
                .into_iter()
                .enumerate()
                .map(|(ix, (kind, text, sent_at))| {
                    rows::pending_bubble(ix, kind, text, sent_at, cx)
                });
            rows::column(
                v_flex()
                    .id(name)
                    .debug_selector(|| name.into())
                    .gap_2()
                    .max_h(window.viewport_size().height * 0.4)
                    .overflow_y_scroll()
                    .children(bubbles),
            )
        })
    }

    fn conversation_controls(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        use crate::workflows::WidgetPlacement;
        let bottom = v_flex()
            .gap_2()
            .children(self.render_pending_messages(window, cx))
            .children(self.render_working(cx))
            .children(self.render_questions(cx))
            .children(self.render_widgets(WidgetPlacement::AboveEditor, cx))
            .children(self.render_suggestions(cx))
            .children(self.render_worker_stopped(cx));
        let controls = match self.composer_visible() && !self.needs_resume() {
            true => bottom.child(self.render_composer(window, cx)),
            false => bottom,
        }
        .children(self.render_widgets(WidgetPlacement::BelowEditor, cx))
        .children(self.render_goal_and_mission(cx));
        rows::column_of(composer_card::COMPOSER_WIDTH, controls)
    }

    /// The keys that do nothing while an enlarged image covers the window.
    fn bind_model_and_slot_actions(root: Div, cx: &mut Context<Self>) -> Div {
        fn on<A: Action>(
            root: Div,
            cx: &mut Context<ChatView>,
            run: fn(&mut ChatView, &A, &mut Context<ChatView>),
        ) -> Div {
            root.on_action(cx.listener(move |this, action: &A, _, cx| {
                if !this.image_viewer.is_open() {
                    run(this, action, cx);
                }
            }))
        }
        let root = on(root, cx, |this, _: &picker::PickModel, cx| {
            this.request_composer_model_picker("", cx)
        });
        let root = on(root, cx, |this, _: &picker::NextModel, cx| {
            this.cycle_model(false, cx)
        });
        let root = on(root, cx, |this, _: &picker::PreviousModel, cx| {
            this.cycle_model(true, cx)
        });
        let root = on(root, cx, |this, _: &picker::ToggleTools, cx| {
            this.toggle_all_tools(cx)
        });
        let root = on(root, cx, |this, _: &picker::ToggleTasks, cx| {
            if !this.subscriptions_shown() && this.selected_session().is_some() {
                this.toggle_tasks(cx);
            }
        });
        let root = on(root, cx, |this, action: &picker::OpenRunning, cx| {
            this.switch_running(sidebar::RunningTarget::Number(action.0), cx)
        });
        on(root, cx, |this, action: &picker::ShowAgent, cx| {
            this.select_slot(action.0, cx)
        })
    }

    /// The window-wide keyboard actions.
    pub(super) fn bind_chat_actions(root: Div, cx: &mut Context<Self>) -> Div {
        Self::bind_model_and_slot_actions(root, cx)
            .on_action(cx.listener(Self::cycle_thinking))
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

impl ChatView {
    fn sync_render_tick(&mut self, sidebar_shown: bool, cx: &mut Context<Self>) {
        if matches!(self.view, View::Settings | View::Walkthrough(_)) {
            self.render_tick = None;
            return;
        }
        let now = sidebar::unix_now();
        let page_timer = self.new_session_start_host().is_some() || self.transcript_needs_tick(now);
        let job_timer = (!self.body_view()
            && self
                .shown_agent()
                .is_some_and(|job| job.has_background_timer()))
            || (sidebar_shown && self.sidebar_has_job_timer());
        let update_timer = (0..self.links.len()).any(|ix| self.hub_updating(ix, now))
            || (0..self.hosts.list.len()).any(|ix| self.machine_updating(ix, now));
        if page_timer || job_timer || update_timer || self.hub_retry_counting_down(sidebar_shown) {
            self.schedule_tick(now, cx);
        } else {
            self.render_tick = None;
        }
    }

    fn hub_retry_counting_down(&self, sidebar_shown: bool) -> bool {
        let now = std::time::Instant::now();
        let mut errors = (0..self.hosts.accounts.len()).filter(|&ix| self.link_error(ix).is_some());
        let retry_pending = |ix: usize| {
            self.links
                .get(ix)
                .and_then(|link| link.retry_at)
                .is_some_and(|at| at > now)
        };
        if sidebar_shown {
            errors.any(retry_pending)
        } else {
            // Without the sidebar, only the first hub error has a header tooltip.
            errors.next().is_some_and(retry_pending)
        }
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(video) = self.full_task_video(cx) {
            return video;
        }
        self.sync_before_render(window, cx);
        let sidebar_shown = self.sidebar.is_shown(window.viewport_size().width);
        self.sync_render_tick(sidebar_shown, cx);
        if matches!(self.view, View::Settings) {
            return self.render_settings(window, cx).into_any_element();
        }
        self.settings = Default::default();
        if let View::Walkthrough(page) = &self.view {
            let column = v_flex().flex_1().min_w_0().h_full().child(page.clone());
            let panel = self.task_panel(cx);
            return self
                .render_chat_root(None, column, panel, window, cx)
                .into_any_element();
        }
        self.render_conversation(sidebar_shown, window, cx)
    }
}

impl ChatView {
    fn render_conversation(
        &mut self,
        sidebar_shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let questions_visible = self.questions.is_some() && !self.inbox_list_only();
        let show_composer = self.composer_visible();
        self.restore_focus_after_navigation(show_composer, window, cx);
        self.keep_root_focus(show_composer, questions_visible, window, cx);
        let (sessions_search, sessions_body) = self.render_sessions_view(cx).unzip();
        let transcript = self.render_body(sessions_body, window, cx);
        let sidebar = sidebar_shown.then(|| self.render_sidebar(window, cx));
        let side_panel = self
            .task_panel(cx)
            .or_else(|| self.diff.open.then(|| self.render_diff_panel(cx)));
        let column = self.render_transcript_column(sessions_search, transcript, window, cx);
        self.render_chat_root(sidebar, column, side_panel, window, cx)
            .into_any_element()
    }

    fn render_chat_root(
        &mut self,
        sidebar: Option<AnyElement>,
        column: Div,
        side_panel: Option<AnyElement>,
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
                    .child(super::link_menu::with_link_menu(column, cx.weak_entity()))
                    .children(side_panel),
            )
            .children(self.task_delivery_status(cx))
            .children(self.render_image_viewer(window, cx))
    }

    fn render_transcript_column(
        &mut self,
        sessions_search: Option<AnyElement>,
        transcript: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let body_view = self.body_view();
        let bottom = if body_view {
            self.render_inbox_session(self.composer_visible(), window, cx)
        } else {
            self.render_dialog(cx).or_else(|| self.render_picker(cx))
        };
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
            .when_some(bottom, |el, bottom| {
                el.child(
                    div()
                        .px_5()
                        .pt_2()
                        .pb_2()
                        .child(rows::column_of(composer_card::COMPOSER_WIDTH, bottom)),
                )
            })
            .when(!body_view, |el| el.children(self.render_footer(cx)))
    }
}
