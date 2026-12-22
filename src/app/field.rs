//! Text inputs drawn as wells whose edge lights up while they have the focus.

use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::*;
use gpui_widgets::{Metal as _, Palette};

/// gpui-kit's text controls, which draw a border and focus ring of their own.
pub(super) trait TextControl: Styled + IntoElement + 'static {
    fn without_border(self) -> Self;
}

impl TextControl for Input {
    fn without_border(self) -> Self {
        self.bordered(false)
    }
}

impl TextControl for Textarea {
    fn without_border(self) -> Self {
        self.bordered(false)
    }
}

#[derive(IntoElement)]
pub(super) struct Field<E: TextControl> {
    input: E,
    focus: FocusHandle,
}

/// `input` as a well; `state` tells whether it has the focus.
pub(super) fn field<E: TextControl>(
    input: E,
    state: &Entity<impl Focusable>,
    cx: &App,
) -> Field<E> {
    Field {
        input,
        focus: state.focus_handle(cx),
    }
}

impl<E: TextControl> RenderOnce for Field<E> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        self.input.without_border().well(&Palette::of(cx), focused)
    }
}
