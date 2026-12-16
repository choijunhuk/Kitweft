use super::{MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::service_chain::{Report, Review};
use std::{path::PathBuf, sync::Arc};
pub struct ServiceChains {
    root: PathBuf,
    order: Entity<TextInput>,
    reviewed: Option<(String, Arc<Review>)>,
    lines: Vec<String>,
    note: String,
    running: bool,
}
fn parse(text: &str) -> Result<Vec<(String, u16)>, &'static str> {
    if text.len() > 512 {
        return Err("Chain is too long");
    }
    let mut selected = Vec::new();
    for raw in text.split(',') {
        let (name, port) = raw
            .trim()
            .split_once(':')
            .ok_or("Enter name:port pairs separated by commas")?;
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("Invalid saved profile name");
        }
        let port = port.trim().parse::<u16>().map_err(|_| "Invalid TCP port")?;
        if port == 0 {
            return Err("Use nonzero TCP ports");
        }
        selected.push((name.to_owned(), port));
    }
    if selected.is_empty() || selected.len() > 8 {
        return Err("Select 1 to 8 services");
    }
    Ok(selected)
}
impl ServiceChains {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            order: cx.new(|cx| TextInput::new(cx, "Service readiness chain")),
            reviewed: None,
            lines: Vec::new(),
            note: "Choose saved profiles and their saved ports in start order".into(),
            running: false,
        }
    }
    pub fn busy(&self) -> bool {
        self.running
    }
    fn preview(&mut self, cx: &mut Context<Self>) {
        if self.running || self.order.read(cx).is_composing() {
            return;
        }
        self.reviewed = None;
        self.lines.clear();
        let input = self.order.read(cx).value().to_owned();
        self.note = match parse(&input).and_then(|pairs| {
            Review::plan(&self.root, &pairs).map_err(|_| "Saved profiles or ports unavailable")
        }) {
            Ok(review) => {
                self.lines = review
                    .steps
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        format!(
                            "{}. {} · loopback {} · {}",
                            i + 1,
                            s.profile.name,
                            s.port,
                            s.profile.command
                        )
                    })
                    .collect();
                self.reviewed = Some((input, Arc::new(review)));
                "Review each saved command and port before Start chain".into()
            }
            Err(e) => e.into(),
        };
        cx.notify();
    }
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some((reviewed, review)) = &self.reviewed else {
            self.note = "Preview the chain first".into();
            cx.notify();
            return;
        };
        if self.order.read(cx).value() != reviewed || self.order.read(cx).is_composing() {
            self.reviewed = None;
            self.note = "Selection changed · preview again".into();
            cx.notify();
            return;
        }
        let review = review.clone();
        self.reviewed = None;
        self.running = true;
        self.note = "Starting reviewed service chain…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move { review.run() });
        cx.spawn(async move |this, cx| {
            let report: Report = job.await;
            let _ = this.update(cx, |s, cx| {
                s.running = false;
                s.lines = report
                    .started
                    .iter()
                    .map(|r| format!("Started {} · port {} · run {}", r.name, r.port, r.id))
                    .collect();
                s.note = match report.failed {
                    Some(error) => {
                        format!("Chain stopped · {error}. Earlier started services remain running.")
                    }
                    None => "All reviewed services reported ready".into(),
                };
                cx.notify();
            });
        })
        .detach();
    }
}
impl Render for ServiceChains {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div()
            .id("service-chains")
            .size_full()
            .overflow_y_scroll()
            .p_5()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .text_lg()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Service readiness chain")),
            )
            .child(div().text_color(rgb(MUTED)).child(super::locale::tr(
                "Saved profiles only · name:port, name:port · no automatic restart",
            )))
            .child(div().h(px(30.)).bg(rgb(0x17232b)).child(self.order.clone()))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Preview chain").on_click(cx.listener(|s, _, _, cx| s.preview(cx))),
                    )
                    .child(
                        button("Start reviewed chain")
                            .on_click(cx.listener(|s, _, _, cx| s.start(cx))),
                    ),
            )
            .child(div().text_color(rgb(MUTED)).child(self.note.clone()));
        for line in &self.lines {
            page = page.child(div().py_1().child(line.clone()));
        }
        page
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn rejects_ambiguous_pairs() {
        assert!(super::parse("db:5432,api:8080").is_ok());
        for s in ["", "db", "db:0", "db:xyz", "db:1,"] {
            assert!(super::parse(s).is_err());
        }
    }
}
