use super::*;

impl ChatView {
    pub(in crate::app) fn create_rename_input(
        &self,
        host: usize,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let current = self.hosts.list[host]
            .session(session_id)
            .and_then(|s| s.name.clone())
            .unwrap_or_default();
        cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Session name");
            state.set_value(current, window, cx);
            state
        })
    }

    pub(in crate::app) fn rename_session(
        &mut self,
        host: usize,
        session_id: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        match self.hosts.rename_session(host, session_id, name) {
            Ok(()) => self.flush(cx),
            Err(error) => self
                .session_action_errors
                .push(format!("Could not rename the session: {error}")),
        }
        cx.notify();
    }

    /// A dialog with the session's name; Enter or Rename saves it, as the
    /// sessions list's rename does.
    pub(in crate::app) fn open_rename_dialog(
        &mut self,
        host: usize,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.create_rename_input(host, &session_id, window, cx);
        self.show_rename_alert(host, session_id, &input, window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
    }
}
