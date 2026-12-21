//! Building blocks of the Settings pages (docs/specs/34-settings.md §3):
//! page header, cards, rows, the pill switch, steppers, buttons, colour
//! fields and the swatch grid. They only draw; callers attach listeners.

use gpui::{
    div, prelude::*, px, AnyElement, App, Div, ElementId, FontWeight, Hsla, SharedString, Stateful,
};
use nf_theme::Rgba;

use crate::theme::{to_hsla, Colors};

/// Bold page title and one muted line.
pub fn page_header(title: &'static str, subtitle: impl Into<SharedString>, theme: &Colors) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text)
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child(subtitle.into()),
        )
}

/// A full-width card: header (title + optional subtitle), a hairline, then
/// the rows separated by hairlines.
pub fn card(
    title: &'static str,
    subtitle: Option<SharedString>,
    rows: Vec<AnyElement>,
    theme: &Colors,
) -> Div {
    let border = theme.border;
    let mut body = div().flex().flex_col();
    for (i, row) in rows.into_iter().enumerate() {
        body = body.child(
            div()
                .when(i > 0, |d| d.border_t_1().border_color(border))
                .child(row),
        );
    }
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface.opacity(0.2))
        .child(
            div()
                .px(px(16.))
                .py(px(10.))
                .flex()
                .flex_row()
                .items_baseline()
                .gap(px(8.))
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(title),
                )
                .children(
                    subtitle.map(|s| div().text_size(px(12.)).text_color(theme.text_dim).child(s)),
                ),
        )
        .child(body)
}

/// Title + description on the left, `control` on the right.
pub fn row(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
    theme: &Colors,
) -> Div {
    row_with_note(title, description, None, control, theme)
}

/// A row whose description may be replaced by a warning in the error
/// colour.
pub fn row_with_note(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    warning: Option<SharedString>,
    control: impl IntoElement,
    theme: &Colors,
) -> Div {
    let description: SharedString = description.into();
    div()
        .px(px(16.))
        .py(px(12.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(16.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_color(theme.text).child(title.into()))
                .child(match warning {
                    Some(w) => div().text_size(px(12.)).text_color(theme.error).child(w),
                    None => div()
                        .text_size(px(12.))
                        .text_color(theme.text_muted)
                        .child(description),
                }),
        )
        .child(div().flex_none().child(control))
}

/// The 38 × 20 pill switch with a white 16 px knob.
pub fn switch(id: impl Into<ElementId>, on: bool, theme: &Colors) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(38.))
        .h(px(20.))
        .flex_none()
        .rounded_full()
        .p(px(1.))
        .flex()
        .flex_row()
        .when(on, |d| d.justify_end())
        .bg(if on { theme.accent } else { theme.surface })
        .border_1()
        .border_color(if on {
            theme.accent
        } else {
            theme.border_strong
        })
        .cursor_pointer()
        .child(div().size(px(16.)).rounded_full().bg(gpui::white()))
}

/// A 24 × 24 stepper button ("−" / "+").
pub fn step_button(id: impl Into<ElementId>, glyph: &'static str, theme: &Colors) -> Stateful<Div> {
    let hover = theme.hover;
    div()
        .id(id)
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .text_color(theme.text)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(glyph)
}

/// The value between two stepper buttons (40 px, centred).
pub fn step_value(label: impl Into<SharedString>, theme: &Colors) -> Div {
    div()
        .w(px(40.))
        .text_center()
        .text_color(theme.text)
        .child(label.into())
}

/// A secondary button.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    theme: &Colors,
) -> Stateful<Div> {
    let hover = theme.hover;
    div()
        .id(id)
        .px(px(12.))
        .py(px(4.))
        .rounded(px(6.))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border_strong)
        .text_color(theme.text)
        .text_size(px(12.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(label.into())
}

/// An accent-filled button with white text.
pub fn accent_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    theme: &Colors,
) -> Stateful<Div> {
    let accent = theme.accent;
    div()
        .id(id)
        .px(px(12.))
        .py(px(4.))
        .rounded(px(6.))
        .bg(accent)
        .text_color(theme.on_accent)
        .text_size(px(12.))
        .cursor_pointer()
        .hover(move |s| s.bg(accent.opacity(0.85)))
        .child(label.into())
}

/// Reset / Remove: hover fill and border; on hover border and text turn
/// the destructive red.
pub fn destructive_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    theme: &Colors,
) -> Stateful<Div> {
    let red = theme.destructive_hover;
    div()
        .id(id)
        .px(px(12.))
        .py(px(5.))
        .rounded(px(6.))
        .bg(theme.hover)
        .border_1()
        .border_color(theme.border_strong)
        .text_color(theme.text)
        .text_size(px(12.))
        .cursor_pointer()
        .hover(move |s| s.border_color(red).text_color(red))
        .child(label.into())
}

/// A small coloured dot for previews, outlined in `outline`.
pub fn color_dot(color: Rgba, size: f32, outline: Hsla) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .bg(to_hsla(color))
        .border_1()
        .border_color(outline)
}

/// The `#rrggbb` field. While editing it shows the typed digits with a
/// caret and an accent border (error colour after a rejected entry).
pub fn hex_field(
    id: impl Into<ElementId>,
    value: Rgba,
    editing: Option<(&str, bool)>,
    theme: &Colors,
) -> Stateful<Div> {
    let (text, border, color) = match editing {
        Some((typed, error)) => (
            format!("#{typed}│"),
            if error { theme.error } else { theme.accent },
            theme.text,
        ),
        None => (value.to_hex(), theme.border_strong, theme.text),
    };
    div()
        .id(id)
        .w(px(96.))
        .h(px(26.))
        .px(px(8.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .bg(theme.background)
        .border_1()
        .border_color(border)
        .cursor_text()
        .child(color_dot(value, 12., theme.border_strong))
        .child(
            div()
                .font_family("Menlo")
                .text_size(px(12.))
                .text_color(color)
                .child(text),
        )
}

/// The 85-swatch grid. `current` gets an accent outline; clicking calls
/// `on_pick`.
pub fn swatch_grid(
    id: &'static str,
    current: Option<Rgba>,
    theme: &Colors,
    on_pick: impl Fn(Rgba, &mut App) + Clone + 'static,
) -> Div {
    let accent = theme.accent;
    let border = theme.border;
    div().flex().flex_row().flex_wrap().gap(px(4.)).children(
        nf_theme::swatches::swatches()
            .into_iter()
            .enumerate()
            .map(move |(i, color)| {
                let selected = current.map(Rgba::opaque) == Some(color);
                let on_pick = on_pick.clone();
                div()
                    .id((id, i))
                    .size(px(22.))
                    .rounded(px(5.))
                    .bg(to_hsla(color))
                    .border_2()
                    .border_color(if selected { accent } else { border })
                    .cursor_pointer()
                    .hover(move |s| s.border_color(accent))
                    .on_click(move |_, _, cx| on_pick(color, cx))
            }),
    )
}

/// Dim helper text.
pub fn note(text: impl Into<SharedString>, theme: &Colors) -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme.text_dim)
        .child(text.into())
}
