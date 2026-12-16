use super::*;
use layout::Preset;

fn rect(bounds: Bounds<Pixels>) -> [i32; 4] {
    [
        bounds.origin.x,
        bounds.origin.y,
        bounds.size.width,
        bounds.size.height,
    ]
    .map(|v| f32::from(v).round() as i32)
}
pub(super) fn launch(
    root: PathBuf,
    initial_file: Option<PathBuf>,
    preset: Option<Preset>,
    entry: launcher::Entry,
    cx: &mut App,
) -> Result<(), String> {
    let mut options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1100.), px(720.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("Kitweft".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut pane = Pane::Files;
    let mut dock = None;
    if let Some(p) = &preset {
        pane = TOOLS
            .iter()
            .find(|(_, name)| *name == p.tool)
            .map(|(pane, _)| *pane)
            .ok_or("Saved tool unavailable")?;
        if let Some(name) = &p.dock {
            dock = Some(
                TOOLS
                    .iter()
                    .find(|(tool, label)| tool.can_dock() && *label == name)
                    .map(|(tool, _)| *tool)
                    .ok_or("Unsupported saved dock")?,
            );
        }
        let displays = cx.displays();
        let screens = displays
            .iter()
            .map(|d| rect(d.visible_bounds()))
            .collect::<Vec<_>>();
        if let Some((i, [x, y, width, height])) = layout::place(p.bounds, &screens) {
            options.display_id = Some(displays[i].id());
            options.window_bounds = Some(WindowBounds::Windowed(Bounds {
                origin: point(px(x as f32), px(y as f32)),
                size: size(px(width as f32), px(height as f32)),
            }));
        }
    }
    cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| Workspace::new(root, cx));
        window.focus(&view.read(cx).focus.clone(), cx);
        view.update(cx, |s, cx| {
            if let Some(p) = preset {
                s.local_layout = true;
                s.dock = dock;
                s.explorer = p.explorer;
                if pane != Pane::Files {
                    s.show_tool(pane, cx);
                }
            }
            if let Some(file) = initial_file {
                s.open_file(file, window, cx);
            }
            entry.open(s, window, cx);
        });
        #[cfg(feature = "startup-probe")]
        startup_probe(&view, window);
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |s, cx| s.can_switch(cx)).unwrap_or(true)
        });
        view
    })
    .detach_and_log_err(cx);
    Ok(())
}

impl Workspace {
    fn current_layout(&self, window: &Window) -> Preset {
        let tool = TOOLS
            .iter()
            .find(|(pane, _)| *pane == self.pane)
            .map_or("Files", |(_, n)| *n);
        Preset {
            dock: self.dock.and_then(|d| {
                TOOLS
                    .iter()
                    .find(|(pane, _)| *pane == d)
                    .map(|(_, name)| name.to_string())
            }),
            tool: tool.to_owned(),
            explorer: self.explorer,
            bounds: rect(window.bounds()),
        }
    }
    fn save_layout(&mut self, w: &Window, cx: &mut Context<Self>) {
        let next = self.current_layout(w);
        let key = self.layout_key;
        let previous = match self.replace_layout.take() {
            Some((slot, prior, expected)) if slot == key && next == expected => Some(prior),
            _ => match layout::preset(&self.root, key) {
                Ok(Some(prior)) => {
                    self.notice = format!(
                        "Replace preset {key} · {} with {}? Confirm without moving the window.",
                        prior.tool, next.tool
                    );
                    self.replace_layout = Some((key, prior, next));
                    cx.notify();
                    return;
                }
                Ok(None) => None,
                Err(e) => {
                    self.notice = e.to_string();
                    cx.notify();
                    return;
                }
            },
        };
        self.notice = match layout::save_preset(&self.root, key, previous.as_ref(), &next) {
            Ok(()) => format!("Saved preset {key} · tool, explorer and window position"),
            Err(e) => e.to_string(),
        };
        cx.notify();
    }
    pub(super) fn window_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .gap_2()
            .child(
                button("New tool window").on_click(cx.listener(|s, _, w, cx| {
                    let mut layout = s.current_layout(w);
                    layout.bounds[0] = layout.bounds[0].saturating_add(32);
                    layout.bounds[1] = layout.bounds[1].saturating_add(32);
                    s.notice = launch(
                        s.root.clone(),
                        None,
                        Some(layout),
                        launcher::Entry::Workspace,
                        cx,
                    )
                    .err()
                    .unwrap_or_default();
                    cx.notify();
                })),
            )
            .child(
                button(match self.layout_key {
                    "A" => "Preset A",
                    "B" => "Preset B",
                    _ => "Preset C",
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    s.layout_key = match s.layout_key {
                        "A" => "B",
                        "B" => "C",
                        _ => "A",
                    };
                    s.replace_layout = None;
                    cx.notify();
                })),
            )
            .child(
                button(if self.replace_layout.is_some() {
                    "Confirm replacement"
                } else {
                    "Save layout"
                })
                .on_click(cx.listener(|s, _, w, cx| s.save_layout(w, cx))),
            )
            .child(button("Open layout").on_click(cx.listener(|s, _, _, cx| {
                s.replace_layout = None;
                s.notice = match layout::preset(&s.root, s.layout_key) {
                    Ok(Some(p)) => launch(
                        s.root.clone(),
                        None,
                        Some(p),
                        launcher::Entry::Workspace,
                        cx,
                    )
                    .err()
                    .unwrap_or_default(),
                    Ok(None) => "No layout saved in this slot".into(),
                    Err(e) => e.to_string(),
                };
                cx.notify();
            })))
    }
}

#[cfg(feature = "startup-probe")]
fn startup_probe(view: &Entity<Workspace>, window: &Window) {
    let Some(value) = std::env::var_os("KITWEFT_PROBE_SECONDS") else {
        return;
    };
    let seconds = match value.to_str() {
        Some("0") => 0,
        Some("70") => 70,
        _ => return,
    };
    let weak = view.downgrade();
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| {
            let keys = if cfg!(target_os = "macos") {
                "cmd-k"
            } else {
                "ctrl-k"
            };
            let opening = std::time::Instant::now();
            window.dispatch_keystroke(Keystroke::parse(keys).expect("command shortcut"), cx);
            window.on_next_frame(move |window, cx| {
                if !weak
                    .upgrade()
                    .is_some_and(|view| view.read(cx).palette_open)
                {
                    eprintln!("Command palette did not open");
                    cx.quit();
                    return;
                }
                println!("KITWEFT_INPUT_READY {}", opening.elapsed().as_nanos());
                let closing = std::time::Instant::now();
                window.dispatch_keystroke(Keystroke::parse("escape").expect("escape"), cx);
                window.on_next_frame(move |_, cx| {
                    if weak.upgrade().is_none_or(|view| view.read(cx).palette_open) {
                        eprintln!("Command palette did not close");
                        cx.quit();
                        return;
                    }
                    println!("KITWEFT_IDLE_START {}", closing.elapsed().as_nanos());
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(seconds))
                            .await;
                        cx.update(|cx| cx.quit());
                    })
                    .detach();
                });
            });
        });
    });
}
