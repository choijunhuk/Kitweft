use super::*;
use gpui::AnimationExt as _;
use kitweft_core::theme::Theme;
use std::cell::Cell;

thread_local! {static ACTIVE:Cell<Theme>=Cell::new(Theme::load().unwrap_or_default());}
pub fn current() -> Theme {
    ACTIVE.get()
}
pub fn accent(t: Theme) -> u32 {
    match t.accent {
        "sky" => 0x87cefa,
        "amber" => 0xffcf72,
        "lilac" => 0xd9b2ff,
        _ => MINT,
    }
}
pub fn brand(t: Theme) -> AnyElement {
    let brand = div()
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(accent(t)))
        .text_lg()
        .child(if t.icons { "◇ Kitweft" } else { "Kitweft" });
    if t.motion && kitweft_core::resources::limit(3) > 1 {
        brand
            .with_animation(
                "brand-enter",
                Animation::new(std::time::Duration::from_millis(180)),
                |el, d| el.opacity(0.75 + 0.25 * d),
            )
            .into_any_element()
    } else {
        brand.into_any_element()
    }
}

pub struct Appearance {
    editor: Entity<TextInput>,
    previous: Theme,
    review: Option<Theme>,
    status: String,
}
impl Appearance {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let previous = current();
        let editor = cx.new(|cx| TextInput::new(cx, "Workspace appearance"));
        editor.update(cx, |i, cx| i.set(previous.portable(), cx));
        Self {
            editor,
            previous,
            review: None,
            status: Theme::load()
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default(),
        }
    }
    pub fn dirty(&self, cx: &App) -> bool {
        self.editor.read(cx).is_composing()
            || Theme::parse(self.editor.read(cx).value()).ok() != Some(self.previous)
    }
    fn edit(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.editor.update(cx, |i, cx| i.set(theme.portable(), cx));
        self.review = None;
        self.status.clear();
        cx.notify();
    }
    fn apply(&mut self, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        if editor.is_composing() {
            return;
        }
        self.status = match Theme::parse(editor.value()) {
            Err(e) => {
                self.review = None;
                e.to_string()
            }
            Ok(next) if self.review != Some(next) => {
                self.review = Some(next);
                "Review the settings below before applying them to all windows.".into()
            }
            Ok(next) => match next.save(self.previous) {
                Ok(()) => {
                    ACTIVE.set(next);
                    self.previous = next;
                    self.edit(next, cx);
                    cx.refresh_windows();
                    "Theme saved".into()
                }
                Err(e) => {
                    self.review = None;
                    e.to_string()
                }
            },
        };
        cx.notify();
    }
}
impl Render for Appearance {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let parsed = Theme::parse(self.editor.read(cx).value()).ok();
        let confirmed = self.review.is_some() && self.review == parsed;
        let mut panel=div().id("theme").size_full().overflow_y_scroll().flex().flex_col().gap_3().p_4()
            .child(super::locale::tr("Workspace appearance"))
            .child(super::locale::tr("Edit the theme or paste a shared JSON theme. These settings affect all local windows."))
            .child(super::locale::tr("accent = mint, sky, amber, lilac · font = system, mono, serif · toolbar opacity = 75–100"))
            .child(super::locale::tr("compact, icons and motion accept true or false. Low-resource mode disables the title animation."))
            .child(div().h(px(128.)).bg(rgb(0x17222e)).child(self.editor.clone()))
            .child(self.status.clone());
        if let Some(t) = parsed {
            panel = panel.child(
                div()
                    .bg(rgb(0x141c24))
                    .p_2()
                    .child(brand(t))
                    .child(t.portable()),
            );
        }
        panel.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    button(if confirmed {
                        "Apply theme"
                    } else {
                        "Review theme"
                    })
                    .on_click(cx.listener(|s, _, _, cx| s.apply(cx))),
                )
                .child(
                    button("Copy active theme").on_click(cx.listener(|_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(current().portable()))
                    })),
                )
                .child(button("Default draft").on_click(cx.listener(|s, _, _, cx| {
                    if !s.editor.read(cx).is_composing() {
                        s.edit(Theme::default(), cx);
                    }
                })))
                .child(
                    button("Discard theme draft").on_click(cx.listener(|s, _, _, cx| {
                        if !s.editor.read(cx).is_composing() {
                            match Theme::load() {
                                Ok(value) => {
                                    s.previous = value;
                                    ACTIVE.set(value);
                                    s.edit(value, cx);
                                    cx.refresh_windows();
                                }
                                Err(e) => {
                                    s.status = e.to_string();
                                    cx.notify();
                                }
                            }
                        }
                    })),
                ),
        )
    }
}
