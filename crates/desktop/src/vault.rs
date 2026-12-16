use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::secure_service::Grant;
use kitweft_core::vault::{Reference, SystemStore, Vault as SecretVault};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::PathBuf,
};

pub struct Vault {
    root: PathBuf,
    name: Entity<TextInput>,
    references: Vec<Reference>,
    bindings: BTreeMap<String, BTreeSet<String>>,
    profiles: Vec<&'static str>,
    selected_profile: Option<&'static str>,
    pending_launch: Option<Grant>,
    pending_remove: Option<String>,
    busy: bool,
    message: String,
}

impl Vault {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let profiles = kitweft_core::session::profiles(&root);
        Self {
            root,
            name: cx.new(|cx| TextInput::new(cx, "Secret name")),
            references: Vec::new(),
            bindings: BTreeMap::new(),
            selected_profile: profiles.first().copied(),
            pending_launch: None,
            profiles,
            pending_remove: None,
            busy: false,
            message: "References appear after Refresh. No secret values are displayed.".into(),
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    fn operation(
        &mut self,
        task: impl FnOnce(&SecretVault<SystemStore>) -> io::Result<String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.pending_launch = None;
        self.message = "Working with the system vault…".into();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move {
            let vault = SecretVault::<SystemStore>::system(&root)?;
            let message = task(&vault)?;
            let references = vault.references()?;
            let bindings = vault.bindings()?;
            Ok::<_, io::Error>((message, references, bindings))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok((message, references, bindings)) => {
                        panel.message = message;
                        panel.references = references;
                        panel.bindings = bindings;
                    }
                    Err(error) => panel.message = format!("Vault operation failed · {error}"),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.operation(|_| Ok("References refreshed".into()), cx);
    }

    fn register(&mut self, cx: &mut Context<Self>) {
        if self.name.read(cx).is_composing() {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        self.operation(
            move |vault| {
                vault.register(&name)?;
                Ok(format!(
                    "Reference {name} registered. Store its value through the CLI."
                ))
            },
            cx,
        );
    }

    fn confirm_remove(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(name) = self.pending_remove.take() else {
            return;
        };
        self.operation(
            move |vault| {
                vault.remove(&name)?;
                Ok(format!("Reference {name} removed"))
            },
            cx,
        );
    }

    fn toggle_binding(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(profile) = self.selected_profile else {
            return;
        };
        let assigned = self
            .bindings
            .get(profile)
            .is_some_and(|items| items.contains(&name));
        self.pending_launch = None;
        self.operation(
            move |vault| {
                if assigned {
                    vault.unbind(profile, &name)?
                } else {
                    vault.bind(profile, &name)?
                }
                Ok(format!(
                    "{name} {} {profile}",
                    if assigned { "unbound from" } else { "bound to" }
                ))
            },
            cx,
        );
    }

    fn prepare_launch(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(profile) = self.selected_profile else {
            return;
        };
        self.pending_launch = None;
        self.busy = true;
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { Grant::review(&SecretVault::system(&root)?, &root, profile) });
        cx.spawn(async move|this,cx|{
            let review=job.await;
            let _=this.update(cx,|panel,cx|{
                panel.busy=false;
                match review {
                    Ok(grant) if panel.selected_profile==Some(profile) && panel.bindings.get(profile).is_some_and(|names|names.iter().eq(grant.names()))=>{
                        panel.pending_launch=Some(grant);
                        panel.message="Check the profile and named secrets. Protected services have no terminal input or output.".into();
                    }
                    Ok(_)=>panel.message="Profile or bindings changed. Refresh and review again.".into(),
                    Err(err)=>panel.message=err.to_string(),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn confirm_launch(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(grant) = self.pending_launch.take() else {
            return;
        };
        let Some(profile) = self.selected_profile else {
            return;
        };
        if grant.command() != profile {
            return;
        }
        let Some(names) = self.bindings.get(profile) else {
            return;
        };
        if names.is_empty()
            || !names.iter().eq(grant.names())
            || names.iter().any(|name| {
                !self
                    .references
                    .iter()
                    .any(|reference| reference.name == *name && reference.stored == Some(true))
            })
        {
            self.message = "Store every bound secret before starting this profile.".into();
            cx.notify();
            return;
        }
        cx.emit(PrepareProfileLaunch(grant));
        self.message = format!(
            "{profile} launch requested with {} vault references",
            names.len()
        );
        cx.notify();
    }
}

pub struct PrepareProfileLaunch(pub Grant);
impl EventEmitter<PrepareProfileLaunch> for Vault {}

impl Render for Vault {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().id("vault").size_full().overflow_y_scroll().flex().flex_col().gap_3()
            .p_6().bg(rgb(0x11161c)).text_sm()
            .child(div().text_lg().text_color(rgb(MINT)).child(super::locale::tr("Project vault references")))
            .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Secret values stay in the operating system vault. This screen shows names and presence only.")))
            .child(div().text_color(rgb(MUTED)).child(self.message.clone()))
            .child(div().flex().gap_2().items_center()
                .child(div().h(px(28.)).min_w_0().flex_1().bg(rgb(0x17232b)).child(self.name.clone()))
                .child(button("Register name").on_click(cx.listener(|panel,_,_,cx|panel.register(cx))))
                .child(button("Refresh").on_click(cx.listener(|panel,_,_,cx|panel.refresh(cx)))));
        if !self.profiles.is_empty() {
            page = page
                .child(
                    div()
                        .mt_3()
                        .text_color(rgb(MINT))
                        .child(super::locale::tr("Service profile bindings")),
                )
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr(
                    "Choose a profile, bind stored references, then confirm each launch.",
                )));
            for (index, profile) in self.profiles.iter().copied().enumerate() {
                page = page.child(
                    div()
                        .id(("profile", index))
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(
                            button(profile).on_click(cx.listener(move |panel, _, _, cx| {
                                panel.selected_profile = Some(profile);
                                panel.pending_launch = None;
                                cx.notify();
                            })),
                        )
                        .when(self.selected_profile == Some(profile), |row| {
                            row.child(super::locale::tr("Selected"))
                        }),
                );
            }
        }
        for (index, item) in self.references.iter().enumerate() {
            let name = item.name.clone();
            let is_pending = self.pending_remove.as_deref() == Some(&item.name);
            let assigned = self.selected_profile.is_some_and(|profile| {
                self.bindings
                    .get(profile)
                    .is_some_and(|names| names.contains(&item.name))
            });
            page = page.child(
                div()
                    .id(("reference", index))
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .child(div().w(px(200.)).child(name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .text_color(rgb(if item.stored == Some(true) {
                                MINT
                            } else {
                                MUTED
                            }))
                            .child(match item.stored {
                                Some(true) => super::locale::tr("Stored"),
                                Some(false) => super::locale::tr("Missing"),
                                None => super::locale::tr("Unavailable"),
                            }),
                    )
                    .when(self.selected_profile.is_some(), |row| {
                        let name = item.name.clone();
                        row.child(button(if assigned { "Unbind" } else { "Bind" }).on_click(
                            cx.listener(move |panel, _, _, cx| {
                                panel.toggle_binding(name.clone(), cx)
                            }),
                        ))
                    })
                    .child(
                        button(if is_pending {
                            "Cancel removal"
                        } else {
                            "Remove"
                        })
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            panel.pending_remove =
                                if panel.pending_remove.as_deref() == Some(name.as_str()) {
                                    None
                                } else {
                                    Some(name.clone())
                                };
                            cx.notify();
                        })),
                    ),
            );
        }
        if let Some(name) = &self.pending_remove {
            page = page.child(
                div()
                    .id("remove-confirmation")
                    .p_3()
                    .border_1()
                    .border_color(rgb(0xffa87b))
                    .child(format!("Remove reference {name} and its stored value?"))
                    .child(
                        button("Confirm removal")
                            .on_click(cx.listener(|panel, _, _, cx| panel.confirm_remove(cx))),
                    ),
            );
        }
        if let Some(profile) = self.selected_profile {
            let assigned = self.bindings.get(profile).cloned().unwrap_or_default();
            page = page
                .child(
                    div()
                        .mt_3()
                        .child(format!("{profile} · {} references", assigned.len())),
                )
                .child(
                    button("Prepare profile launch")
                        .on_click(cx.listener(|panel, _, _, cx| panel.prepare_launch(cx))),
                );
            if self
                .pending_launch
                .as_ref()
                .is_some_and(|grant| grant.command() == profile)
            {
                page = page.child(
                    div()
                        .id("launch-confirmation")
                        .border_1()
                        .border_color(rgb(0xffa87b))
                        .p_3()
                        .child(format!(
                            "Launch {profile} with references: {}",
                            assigned.iter().cloned().collect::<Vec<_>>().join(", ")
                        ))
                        .child(super::locale::tr("Values are resolved from the OS vault only after confirmation."))
                        .child(super::locale::tr("The trusted service receives these values. Secret values are not displayed here."))
                        .child(
                            button("Confirm this launch")
                                .on_click(cx.listener(|panel, _, _, cx| panel.confirm_launch(cx))),
                        ),
                );
            }
        }
        page.child(div().mt_4().text_color(rgb(MUTED))
            .child(super::locale::tr("Set values with kitweft-vault PROJECT store NAME using piped stdin. This screen never accepts a secret value.")))
    }
}
