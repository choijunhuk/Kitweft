use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::monitor::{self, Process, Reservation};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq)]
enum PortAction {
    Check,
    Reserve,
    Suggest,
}

pub struct Monitor {
    root: PathBuf,
    items: Vec<Process>,
    port_field: Entity<TextInput>,
    held: Option<Reservation>,
    status: String,
    busy: bool,
}

impl Monitor {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            items: Vec::new(),
            port_field: cx.new(|cx| TextInput::new(cx, "Port")),
            held: None,
            status: "Refresh to inspect processes without command arguments".into(),
            busy: false,
        }
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = "Reading process and listener state…".into();
        let root = self.root.clone();
        let result = cx
            .background_executor()
            .spawn(async move { monitor::sample(&root) });
        cx.spawn(async move |this, cx| {
            let processes = result.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match processes {
                    Ok(items) => {
                        panel.status = format!(
                            "{} processes · {} with workspace cwd",
                            items.len(),
                            items.iter().filter(|item| item.cwd_inside_project).count()
                        );
                        panel.items = items;
                    }
                    Err(error) => panel.status = format!("Inventory unavailable · {error}"),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn port_number(&self, cx: &App) -> Result<u16, &'static str> {
        let field = self.port_field.read(cx);
        if field.is_composing()
            || field.value().is_empty()
            || field.value().len() > 5
            || !field.value().bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err("Enter a port from 0 to 65535");
        }
        field
            .value()
            .parse()
            .map_err(|_| "Enter a port from 0 to 65535")
    }
    fn port_action(&mut self, action: PortAction, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let port = match self.port_number(cx) {
            Ok(port) => port,
            Err(e) => {
                self.status = e.into();
                cx.notify();
                return;
            }
        };
        if self.held.is_some() && action != PortAction::Check {
            self.status = "Release the current reservation first".into();
            cx.notify();
            return;
        }
        if port == 0 && action == PortAction::Check {
            self.status = "Reserve port 0 to request an available number.".into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.status = format!("Checking loopback port {port}…");
        let job = cx.background_executor().spawn(async move {
            if action == PortAction::Suggest {
                monitor::suggest(port)
            } else {
                monitor::reserve(port)
            }
        });
        cx.spawn(async move |this,cx| {
            let result=job.await;
            let _=this.update(cx, |panel,cx| {
                panel.busy=false;
                panel.status=match result {
                    Ok(held) if action==PortAction::Check => {
                        drop(held);
                        format!("Loopback port {port} was available at last check.")
                    }
                    Ok(held)=>{
                        let selected=held.port();
                        let addresses=if held.ipv6_reserved() {"IPv4 and IPv6"} else {"IPv4 only"};
                        if panel.port_number(cx).ok()==Some(port) {
                            panel.port_field.update(cx,|field,cx|field.set(selected.to_string(),cx));
                        }
                        panel.held=Some(held);
                        format!("Reserved loopback port {selected} · {addresses}. Release before starting the service.")
                    }
                    Err(e)=>format!("Port {port} unavailable · {e}"),
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    fn check_ready(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self
            .held
            .as_ref()
            .is_some_and(|reservation| self.port_number(cx).ok() == Some(reservation.port()))
        {
            self.status = "Release this app's reservation before checking service readiness".into();
            cx.notify();
            return;
        }
        let Ok(port) = self.port_number(cx) else {
            self.status = "Enter a service port".into();
            cx.notify();
            return;
        };
        self.busy = true;
        self.status = format!("Waiting for loopback service on {port}…");
        let job = cx
            .background_executor()
            .spawn(async move { monitor::wait_ready(port, std::time::Duration::from_secs(3)) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.status = match result {
                    Ok(true) => format!("Loopback port {port} accepts connections. Check process association separately."),
                    Ok(false) => format!("Loopback port {port} did not become ready within 3 seconds"),
                    Err(error) => format!("Readiness check failed · {error}"),
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    fn release_port(&mut self, cx: &mut Context<Self>) {
        self.held.take();
        self.status = "Reservation released".into();
        cx.notify();
    }
}

fn memory(bytes: Option<u64>) -> String {
    bytes.map_or_else(
        || "RSS unavailable".into(),
        |bytes| format!("{} MiB RSS", bytes / 1_048_576),
    )
}
impl Render for Monitor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list(
            "processes",
            self.items.len(),
            cx.processor(|panel, range: std::ops::Range<usize>, _, _| {
                range
                    .map(|i| {
                        let process = &panel.items[i];
                        let cpu = process.cpu_percent.map_or_else(
                            || "CPU unavailable".into(),
                            |value| format!("{value:.1}% CPU"),
                        );
                        let ports = if process.ports.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "TCP {}",
                                process
                                    .ports
                                    .iter()
                                    .map(u16::to_string)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        };
                        div()
                            .id(("process", i))
                            .h(px(48.))
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_3()
                            .border_b_1()
                            .border_color(rgb(EDGE))
                            .text_sm()
                            .child(
                                div()
                                    .w(px(76.))
                                    .text_color(rgb(if process.cwd_inside_project {
                                        MINT
                                    } else {
                                        MUTED
                                    }))
                                    .child(if process.cwd_inside_project {
                                        super::locale::tr("Project cwd")
                                    } else {
                                        super::locale::tr("Unknown")
                                    }),
                            )
                            .child(div().w(px(72.)).child(format!("PID {}", process.pid)))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .child(process.name.clone()),
                            )
                            .child(div().w(px(90.)).text_color(rgb(MUTED)).child(cpu))
                            .child(
                                div()
                                    .w(px(92.))
                                    .text_color(rgb(MUTED))
                                    .child(memory(process.rss_bytes)),
                            )
                            .child(
                                div()
                                    .w(px(110.))
                                    .truncate()
                                    .text_color(rgb(MUTED))
                                    .child(ports),
                            )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1();
        div().id("monitor").size_full().flex().flex_col().p_4().gap_3()
            .child(div().flex().items_center().gap_3()
                .child(div().text_lg().text_color(rgb(MINT)).child(super::locale::tr("Processes & ports")))
                .child(button("Refresh").on_click(cx.listener(|panel, _, _, cx| panel.refresh(cx)))))
            .child(div().text_sm().text_color(rgb(MUTED)).child(super::locale::tr("Project cwd is a location hint. It does not grant ownership or permission to stop a process.")))
            .child(div().text_sm().text_color(rgb(MINT)).child(self.status.clone()))
            .child(div().flex().items_center().gap_2()
                .child(div().w(px(110.)).h(px(30.)).bg(rgb(0x17232b)).child(self.port_field.clone()))
                .child(button("Check port").on_click(cx.listener(|panel, _, _, cx| panel.port_action(PortAction::Check,cx))))
                .child(button("Suggest + reserve").on_click(cx.listener(|panel, _, _, cx| panel.port_action(PortAction::Suggest,cx))))
                .child(button("Wait ready").on_click(cx.listener(|panel, _, _, cx| panel.check_ready(cx))))
                .when(self.held.is_none(), |row| row.child(button("Reserve loopback").on_click(cx.listener(|panel, _, _, cx| panel.port_action(PortAction::Reserve,cx)))))
                .when(self.held.is_some(), |row| row.child(button("Release").on_click(cx.listener(|panel, _, _, cx| panel.release_port(cx)))))
                .child(div().text_sm().text_color(rgb(MUTED)).child(self.held.as_ref().map_or_else(|| "No reservation".into(), |held| format!("127.0.0.1:{}{} held", held.port(), if held.ipv6_reserved() { " / [::1]" } else { "" })))))
            .child(list)
    }
}
