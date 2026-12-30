//! Server-owned prompts never use a session RPC or a composer draft.
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use gpui_widgets::Button;

use super::{ChatView, InboxOpen, View, field, header, rpx};
use crate::server::BrokerPrompt;

pub(super) struct BrokerPanel {
    host: usize,
    id: String,
    context: BrokerPrompt,
    pub(super) input: Entity<InputState>,
    _enter: Subscription,
}

impl ChatView {
    fn selected_broker(&self) -> Option<(usize, &str, &BrokerPrompt)> {
        let InboxOpen::Secret(host, session, id) = self.inbox_entry()? else {
            return None;
        };
        let prompt = self.hosts.list[*host]
            .secret_prompts
            .iter()
            .find(|p| p.session_id == *session && p.dialog_id == *id)?;
        Some((*host, id, prompt.broker.as_ref()?))
    }

    pub(super) fn sync_broker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.selected_broker();
        let shown = self
            .broker
            .as_ref()
            .map(|p| (p.host, p.id.as_str(), &p.context));
        if wanted == shown {
            return;
        }
        let next = wanted.map(|(host, id, context)| (host, id.to_owned(), context.clone()));
        self.clear_broker(window, cx);
        let Some((host, id, context)) = next else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        let enter = cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_broker(input.entity_id(), false, window, cx);
                }
            },
        );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.broker = Some(BrokerPanel {
            host,
            id,
            context,
            input,
            _enter: enter,
        });
    }

    fn clear_broker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.broker.take() {
            panel
                .input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn submit_broker(
        &mut self,
        field: EntityId,
        cancel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = &self.broker else { return };
        if panel.input.entity_id() != field
            || self.selected_broker() != Some((panel.host, &panel.id, &panel.context))
        {
            return;
        }
        let value = (!cancel).then(|| panel.input.read(cx).value().to_string());
        match self
            .hosts
            .answer_secret_prompt(panel.host, &panel.id, value)
        {
            Ok(()) => {
                self.clear_broker(window, cx);
                self.view = View::Inbox { open: None };
                self.flush(cx);
            }
            Err(error) => self.session_action_errors.push(error),
        }
        cx.notify();
    }

    pub(super) fn render_broker(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let panel = self.broker.as_ref()?;
        let broker = &panel.context;
        let field_id = panel.input.entity_id();
        let actions = h_flex()
            .gap_2()
            .justify_end()
            .child(
                Button::new("broker-cancel")
                    .debug_selector(|| "broker-cancel".into())
                    .label("Cancel")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.submit_broker(field_id, true, window, cx)
                    })),
            )
            .child(
                Button::new("broker-send")
                    .label("Send to broker")
                    .primary()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.submit_broker(field_id, false, window, cx)
                    })),
            );
        let card = header::panel(cx)
            .w_full()
            .max_w(rpx(540.))
            .gap_3()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Secrets Broker"),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(format!("Host: {}", broker.host_id))
                    .child(format!("Command: {}", broker.command))
                    .child(format!("Purpose: {}", broker.purpose))
                    .child(self.broker_root(panel, cx)),
            )
            .child(field::field(Input::new(&panel.input), &panel.input, cx))
            .child(actions);
        Some(
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .px_5()
                .child(card)
                .into_any_element(),
        )
    }

    fn broker_root(&self, panel: &BrokerPanel, cx: &Context<Self>) -> AnyElement {
        let root = &panel.context.root_ref;
        let Some((host, session)) = self.hosts.broker_root_session(panel.host, root) else {
            return div().child(format!("Session: {root}")).into_any_element();
        };
        let id = session.session_id.clone();
        h_flex()
            .gap_1()
            .child("Session:")
            .child(
                div()
                    .id("broker-root")
                    .debug_selector(|| "broker-root".into())
                    .cursor_pointer()
                    .underline()
                    .child(session.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.open_session(host, &id, cx))),
            )
            .into_any_element()
    }
}
