use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::background;
use kitweft_core::profiles::{Listing, Profile, Store};
use std::path::PathBuf;

pub struct PrepareService(pub Profile);
impl EventEmitter<PrepareService> for Profiles {}

fn apply_listing(current: &mut Vec<Profile>, listing: Listing, message: &str) -> String {
    *current = listing.profiles;
    if listing.invalid.is_empty() {
        message.into()
    } else {
        format!(
            "{message} · Damaged profiles skipped: {}",
            listing.invalid.join(", ")
        )
    }
}

pub struct Profiles {
    root: PathBuf,
    name: Entity<TextInput>,
    command: Entity<TextInput>,
    port: Entity<TextInput>,
    profiles: Vec<Profile>,
    pending: Option<Profile>,
    login: Option<kitweft_core::profiles::login::Review>,
    checking: bool,
    owned: Option<String>,
    restarts: u8,
    idle: u16,
    status: String,
}
impl Profiles {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let (profiles, status) = match Store::open(&root).and_then(|store| store.list()) {
            Ok(listing) => {
                let mut profiles = Vec::new();
                let status = apply_listing(
                    &mut profiles,
                    listing,
                    "Profiles are local user settings. Nothing runs when loaded.",
                );
                (profiles, status)
            }
            Err(error) => (Vec::new(), format!("Could not read profiles · {error}")),
        };
        Self {
            root,
            name: cx.new(|cx| TextInput::new(cx, "Name")),
            command: cx.new(|cx| TextInput::new(cx, "Command")),
            port: cx.new(|cx| TextInput::new(cx, "Required free TCP port (optional)")),
            profiles,
            pending: None,
            login: None,
            checking: false,
            owned: None,
            restarts: 0,
            idle: 0,
            status,
        }
    }
    pub fn busy(&self, cx: &App) -> bool {
        self.checking
            || self.pending.is_some()
            || self.login.is_some()
            || !self.name.read(cx).value().is_empty()
            || !self.command.read(cx).value().is_empty()
            || !self.port.read(cx).value().is_empty()
    }
    fn clear_fields(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        self.login = None;
        self.pending = None;
        self.name
            .update(cx, |field, cx| field.set(String::new(), cx));
        self.command
            .update(cx, |field, cx| field.set(String::new(), cx));
        self.port
            .update(cx, |field, cx| field.set(String::new(), cx));
        self.status = "Fields cleared".into();
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        self.login = None;
        self.pending = None;
        self.status = match Store::open(&self.root).and_then(|store| store.list()) {
            Ok(listing) => apply_listing(&mut self.profiles, listing, "Profiles refreshed"),
            Err(error) => format!("Could not read profiles · {error}"),
        };
        cx.notify();
    }
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        if self.name.read(cx).is_composing()
            || self.command.read(cx).is_composing()
            || self.port.read(cx).is_composing()
        {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        let command = self.command.read(cx).value().to_owned();
        let port_text = self.port.read(cx).value().trim().to_owned();
        let port = if port_text.is_empty() {
            Ok(None)
        } else {
            port_text
                .parse::<u16>()
                .map(Some)
                .map_err(|_| "Enter a TCP port from 1 to 65535")
        };
        self.status = match port.map_err(str::to_owned).and_then(|port| {
            Store::open(&self.root)
                .and_then(|store| store.save(&name, &command, port))
                .map_err(|error| error.to_string())
        }) {
            Ok(()) => {
                let refreshed = Store::open(&self.root).and_then(|store| store.list());
                self.name
                    .update(cx, |field, cx| field.set(String::new(), cx));
                self.command
                    .update(cx, |field, cx| field.set(String::new(), cx));
                self.port
                    .update(cx, |field, cx| field.set(String::new(), cx));
                match refreshed {
                    Ok(listing) => apply_listing(
                        &mut self.profiles,
                        listing,
                        &format!("Saved {name} · No command started"),
                    ),
                    Err(error) => format!("Saved {name} · List refresh failed: {error}"),
                }
            }
            Err(error) => error,
        };
        cx.notify();
    }
    pub(super) fn recover_supervisor(
        &mut self,
        name: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) -> std::io::Result<()> {
        if self.busy(cx) {
            return Err(std::io::Error::other(
                "Finish the current profile review first",
            ));
        }
        let profile = Store::open(&self.root)?.get(name)?;
        let state = background::status(&profile)?
            .filter(|s| s.running && s.heartbeat_fresh && s.id == id)
            .ok_or_else(|| {
                std::io::Error::other("Background run changed or stopped. Reload the summary.")
            })?;
        self.status = format!(
            "Supervisor {} responding · PID {} · service readiness unverified",
            state.id, state.pid
        );
        self.owned = Some(state.id);
        self.pending = Some(profile);
        self.restarts = 0;
        self.idle = 0;
        cx.notify();
        Ok(())
    }
    fn review_load(&mut self, name: String, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        self.owned = None;
        self.restarts = 0;
        self.idle = 0;
        self.login = None;
        self.pending = None;
        self.status = match Store::open(&self.root).and_then(|store| store.get(&name)) {
            Ok(profile) => {
                self.pending = Some(profile);
                "Review command and TCP condition before loading".into()
            }
            Err(error) => format!("Could not load profile · {error}"),
        };
        cx.notify();
    }
    fn review_login(&mut self, confirm: bool, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        if self.name.read(cx).is_composing() {
            return;
        }
        let profile = self.pending.clone();
        let root = self.root.clone();
        let name = self.name.read(cx).value().trim().to_owned();
        let previous = self.login.take();
        if confirm && previous.is_none() {
            return;
        }
        let restarts = self.restarts;
        let idle = self.idle;
        self.checking = true;
        self.status = super::locale::tr("Checking login settings…").into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            use kitweft_core::profiles::login::Review;
            if let Some(plan) = previous.filter(|_| confirm) {
                if let Some(profile) = &profile {
                    plan.apply(profile, restarts, idle)?;
                } else {
                    plan.remove(&root, &name)?;
                }
                let msg = if plan.removing() {
                    "Login entry removed. Running services are unchanged."
                } else {
                    "Login entry saved. No service started now."
                };
                Ok::<_, std::io::Error>((None, msg))
            } else {
                let plan = match &profile {
                    Some(profile) => Review::prepare(profile, restarts, idle)?,
                    None => Review::removal(&root, &name)?,
                };
                Ok((Some(plan), "Check the login entry before confirming."))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.checking = false;
                match result {
                    Ok((plan, message)) => {
                        s.login = plan;
                        s.status = super::locale::tr(message).into();
                    }
                    Err(e) => s.status = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn login_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div().flex().flex_col().gap_2().flex_none();
        if let Some(review) = &self.login {
            panel.child(review.description())
                .when(!review.removing(),|p|p.child(div().text_color(rgb(0xffbc87)).child(super::locale::tr("Trust only known projects. The command runs at login, even if project scripts change."))))
                .child(div().flex().flex_wrap().gap_2()
                    .child(button(if review.removing(){"Remove login entry"}else{"Enable at login"}).on_click(cx.listener(|s,_,_,cx|s.review_login(true,cx))))
                    .child(button("Cancel").id("cancel-login").on_click(cx.listener(|s,_,_,cx|{s.login=None;s.status.clear();cx.notify();}))))
        } else {
            panel.child(
                div().child(
                    button("Review login startup")
                        .on_click(cx.listener(|s, _, _, cx| s.review_login(false, cx))),
                ),
            )
        }
    }

    fn supervise(&mut self, start: bool, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        let Some(profile) = self.pending.clone() else {
            return;
        };
        self.login = None;
        let restarts = self.restarts;
        let idle = self.idle;
        self.checking = true;
        self.owned = None;
        self.status = "Checking supervisor…".into();
        cx.notify();
        let expected = profile.clone();
        let job = cx.background_executor().spawn(async move {
            if start {
                background::start(&profile, restarts, idle).map(Some)
            } else {
                background::status(&profile)
            }
        });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |s, cx| {
                s.checking = false;
                if s.pending.as_ref() == Some(&expected) {
                    s.status = match outcome {
                        Ok(Some(state)) if state.running && state.heartbeat_fresh => {
                            s.owned = Some(state.id.clone());
                            format!(
                                "Supervisor {} responding · PID {} · service readiness unverified",
                                state.id, state.pid
                            )
                        }
                        Ok(Some(_)) => {
                            "Previous supervisor record · ownership not confirmed".into()
                        }
                        Ok(None) => "No supervisor record for this command".into(),
                        Err(e) => format!("Supervisor unavailable · {e}"),
                    };
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn stop_supervised(&mut self, cx: &mut Context<Self>) {
        let (Some(profile), Some(id)) = (&self.pending, self.owned.take()) else {
            return;
        };
        self.status = match background::stop(profile, &id) {
            Ok(true) => "Stop requested · check supervisor again to confirm exit".into(),
            Ok(false) => "Ownership changed · no stop request sent".into(),
            Err(e) => e.to_string(),
        };
        cx.notify();
    }
    fn confirm_load(&mut self, cx: &mut Context<Self>) {
        self.login = None;
        let Some(profile) = self.pending.take() else {
            return;
        };
        self.status = match Store::open(&self.root).and_then(|store| store.get(&profile.name)) {
            Ok(current) if current == profile => match current.check_preconditions() {
                Ok(()) => {
                    cx.emit(PrepareService(current));
                    "Command prepared for review · Nothing started".into()
                }
                Err(error) => format!("TCP condition failed · {error}"),
            },
            Ok(_) => "Profile changed · Review it again".into(),
            Err(error) => format!("Profile unavailable · {error}"),
        };
        cx.notify();
    }
}
impl Render for Profiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_2();
        for (index, profile) in self.profiles.iter().enumerate() {
            let name = profile.name.clone();
            list =
                list.child(
                    div()
                        .id(("service-profile", index))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(130.))
                                .text_color(rgb(MINT))
                                .child(profile.name.clone()),
                        )
                        .children(profile.command.split_whitespace().next().and_then(|cmd| {
                            super::provider_icon::icon(cmd.trim_end_matches(".exe"))
                        }))
                        .child(div().flex_1().truncate().child(profile.command.clone()))
                        .child(
                            button("Review load")
                                .id(("profile-review", index))
                                .on_click(
                                    cx.listener(move |s, _, _, cx| s.review_load(name.clone(), cx)),
                                ),
                        ),
                );
        }
        let mut page = div()
            .id("service-profiles-panel")
            .size_full()
            .p_3()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(0x11161c))
            .child(
                div()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Service profiles")),
            )
            .child(div().text_color(rgb(MUTED)).child(self.status.clone()))
            .child(
                div()
                    .child(super::locale::tr("Name"))
                    .child(div().h(px(28.)).child(self.name.clone())),
            )
            .child(
                div()
                    .child(super::locale::tr("Command"))
                    .child(div().h(px(28.)).child(self.command.clone())),
            )
            .child(
                div()
                    .child(super::locale::tr("Required free TCP port (optional)"))
                    .child(div().h(px(28.)).child(self.port.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button("Save profile").on_click(cx.listener(|s, _, _, cx| s.save(cx))))
                    .child(
                        button("Clear fields")
                            .on_click(cx.listener(|s, _, _, cx| s.clear_fields(cx))),
                    )
                    .child(button("Refresh").on_click(cx.listener(|s, _, _, cx| s.refresh(cx)))),
            )
            .child(list)
            .when(self.pending.is_none() && !self.checking, |page| {
                if self.login.is_some() {
                    page.child(self.login_controls(cx))
                } else {
                    page.child(
                        button("Review removal by name")
                            .on_click(cx.listener(|s, _, _, cx| s.review_login(false, cx))),
                    )
                }
            });
        if let Some(profile) = &self.pending
            && !self.checking
        {
            page = page.child(
                div()
                    .border_t_1()
                    .border_color(rgb(EDGE))
                    .pt_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(format!("Project · {}", profile.project.display()))
                    .child(format!("Command · {}", profile.command))
                    .child(format!(
                        "Required free TCP port · {}",
                        profile
                            .required_free_tcp_port
                            .map_or("none".into(), |port| port.to_string())
                    ))
                    .child(self.login_controls(cx))
                    .child(super::locale::tr("Background services survive app exit. Output is discarded. Idle time counts silence, including quiet work."))
                    .child(div().flex().flex_wrap().gap_2()
                        .child(button("Check supervisor").on_click(cx.listener(|s,_,_,cx|s.supervise(false,cx))))
                        .when(self.owned.is_some(),|d| d.child(button("Request stop").on_click(cx.listener(|s,_,_,cx|s.stop_supervised(cx)))))
                        .when(self.owned.is_none(),|d|d.child(button(match self.restarts {1=>"Restarts · 1",2=>"Restarts · 2",3=>"Restarts · 3",_=>"Restarts · off"}).on_click(cx.listener(|s,_,_,cx|{s.login=None;s.restarts=(s.restarts+1)%4;cx.notify();})))
                        .child(button(match self.idle {300=>"Idle stop · 5 min",900=>"Idle stop · 15 min",3600=>"Idle stop · 60 min",_=>"Idle stop · off"}).on_click(cx.listener(|s,_,_,cx|{s.login=None;s.idle=match s.idle{0=>300,300=>900,900=>3600,_=>0};cx.notify();})))
                        .child(button("Trust & start in background").on_click(cx.listener(|s,_,_,cx|s.supervise(true,cx))))))
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(super::locale::tr("Loading prepares the command. It does not start the service.")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("Confirm load")
                                    .on_click(cx.listener(|s, _, _, cx| s.confirm_load(cx))),
                            )
                            .child(button("Keep current command").on_click(cx.listener(
                                |s, _, _, cx| {
                                    s.login=None;
                                    s.pending = None;
                                    cx.notify();
                                },
                            ))),
                    ),
            );
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Profiles {
    pub(super) fn status_pending(&self) -> bool {
        self.checking
    }
    pub(super) fn test_preview_login(&mut self, cx: &mut Context<Self>) {
        self.review_load("fixture".into(), cx);
        assert!(self.pending.is_some(), "{}", self.status);
        self.review_login(false, cx);
    }
    pub(super) fn test_cancel_login(&mut self, cx: &mut Context<Self>) {
        let review = self.login.as_ref().expect(&self.status);
        assert!(!review.removing());
        assert!(review.description().contains("fixture"));
        self.clear_fields(cx);
        assert!(self.login.is_none());
    }
}
