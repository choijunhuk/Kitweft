use super::*;

impl Pane {
    pub(super) fn can_dock(self) -> bool {
        matches!(
            self,
            Self::Control
                | Self::Workflow
                | Self::Monitor
                | Self::Usage
                | Self::Memory
                | Self::Recovery
                | Self::Providers
        )
    }
}
impl Workspace {
    pub(super) fn docked_panel(
        &self,
        pane: Pane,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let label = TOOLS.iter().find(|(p, _)| *p == pane)?.1;
        let mut panel = div()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_none()
            .border_l_1()
            .border_color(rgb(EDGE))
            .overflow_hidden();
        let title = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .p_2()
            .child(div().text_color(rgb(MINT)).child(locale::tr(label)))
            .child(
                button("Expand panel")
                    .on_click(cx.listener(move |s, _, _, cx| s.show_tool(pane, cx))),
            )
            .child(button("Unpin panel").on_click(cx.listener(|s, _, _, cx| {
                s.dock = None;
                cx.notify();
            })));
        if width < 900. {
            return Some(panel.w(px(138.)).child(title));
        }
        panel = panel.w(px((width * 0.43).clamp(420., 680.))).child(title);
        let content = div()
            .id("docked-content")
            .flex_1()
            .min_h_0()
            .overflow_x_scroll()
            .child({
                let view = div().h_full().min_w(px(640.)).w_full();
                match pane {
                    Pane::Control => view.child(self.mission.clone()),
                    Pane::Workflow => view.child(self.workflow.clone()),
                    Pane::Monitor => view.child(self.monitor.clone()),
                    Pane::Usage => view.child(self.usage.clone()),
                    Pane::Memory => view.child(self.memory.clone()),
                    Pane::Recovery => view.child(self.return_panel(cx)),
                    Pane::Providers => view.child(self.providers.clone()),
                    _ => return None,
                }
            });
        Some(panel.child(content))
    }
}
