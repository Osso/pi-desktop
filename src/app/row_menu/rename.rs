use super::*;

impl ChatView {
    /// A dialog with the session's name; Enter or Rename saves it, as the
    /// sessions list's rename does.
    pub(super) fn open_rename_dialog(
        &mut self,
        host: usize,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.hosts.list[host]
            .session(&session_id)
            .and_then(|s| s.name.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Session name");
            state.set_value(current, window, cx);
            state
        });
        // Lives as long as the input, which the dialog holds.
        cx.subscribe_in(&input, window, {
            let session_id = session_id.clone();
            move |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let name = input.read(cx).value().to_string();
                    this.rename_session(host, &session_id, &name, cx);
                    window.close_dialog(cx);
                }
            }
        })
        .detach();
        self.show_rename_alert(host, session_id, &input, window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
    }
}
