use super::*;
use kitweft_core::policy::{ACTIONS, ACTORS, Action, Actor, Rules};

pub struct Permissions {
    root: PathBuf,
    rules: Option<Rules>,
    inherited: Option<Rules>,
    actor: Actor,
    confirm: Option<Action>,
    status: String,
}
impl Permissions {
    pub fn new(root: PathBuf, _: &mut Context<Self>) -> Self {
        Self {
            root,
            rules: None,
            inherited: None,
            actor: Actor::Everyone,
            confirm: None,
            status: "Load current settings to review restrictions".into(),
        }
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        self.inherited = None;
        match Rules::load(&self.root).and_then(|rules| Ok((rules.main_checkout()?, rules))) {
            Ok((parent, rules)) => {
                self.inherited = parent;
                self.status =
                    "Applies to new launches and requests, including later workflow steps. Linked worktrees also inherit main checkout blocks."
                        .into();
                self.rules = Some(rules);
            }
            Err(e) => {
                self.status = e.to_string();
                self.rules = None;
            }
        }
        cx.notify();
    }
    fn review(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(rules) = &self.rules else { return };
        if self.confirm == Some(action) {
            self.confirm = None;
            match rules.toggle_for(self.actor, action) {
                Ok(_) => {
                    self.load(cx);
                    if self.rules.is_some() {
                        self.status = locale::tr("Restriction updated").into();
                    }
                }
                Err(e) => {
                    self.rules = None;
                    self.status = e.to_string();
                }
            }
        } else {
            self.confirm = Some(action);
        }
        cx.notify();
    }
}
impl Render for Permissions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page=div().id("permissions").size_full().overflow_y_scroll().p_5().text_sm()
            .child(div().text_lg().text_color(rgb(MINT)).child(locale::tr("Workspace permissions")))
            .child(self.root.display().to_string())
            .child(div().my_2().text_color(rgb(MUTED)).child(super::locale::tr("These controls block Kitweft entry points. They cannot sandbox a running process or revoke access already granted to an external tool.")))
            .child(button("Reload permissions").on_click(cx.listener(|s,_,_,cx|s.load(cx))))
            .child(self.status.clone());
        if let Some(rules) = &self.rules {
            let mut subjects = div()
                .id("permission-subjects")
                .overflow_x_scroll()
                .flex()
                .gap_2()
                .my_2();
            for actor in ACTORS {
                subjects = subjects.child(
                    button(actor.label())
                        .when(self.actor == actor, |b| b.text_color(rgb(MINT)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.confirm = None;
                            s.actor = actor;
                            cx.notify();
                        })),
                );
            }
            page = page.child(subjects);
            for (i, action) in ACTIONS.iter().copied().enumerate() {
                if !self.actor.applies(action) {
                    continue;
                }
                let blocked = rules.blocked_for(self.actor, action);
                let inherited = self
                    .inherited
                    .as_ref()
                    .is_some_and(|main| main.denies(self.actor, action));
                let confirm = self.confirm == Some(action);
                let label = match (blocked, confirm) {
                    (true, true) => "Confirm unblock",
                    (true, false) => "Unblock",
                    (false, true) => "Confirm block",
                    _ => "Block",
                };
                page = page.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(EDGE))
                        .child(div().flex_1().child(super::locale::tr(action.label())))
                        .child(locale::tr(if blocked {
                            "Blocked"
                        } else if rules.blocked(action) {
                            "Blocked for everyone"
                        } else if inherited {
                            "No local block"
                        } else {
                            "Standard checks"
                        }))
                        .when(inherited, |row| {
                            row.child(
                                div()
                                    .text_color(rgb(0xffbc87))
                                    .child(locale::tr("Blocked by main checkout")),
                            )
                        })
                        .child(
                            button(label)
                                .id(("permission", i))
                                .on_click(cx.listener(move |s, _, _, cx| s.review(action, cx))),
                        )
                        .when(confirm, |d| {
                            d.child(button("Cancel").on_click(cx.listener(|s, _, _, cx| {
                                s.confirm = None;
                                cx.notify();
                            })))
                        }),
                );
            }
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Permissions {
    pub(super) fn fixture_editor_toggle(&mut self, action: Action, cx: &mut Context<Self>) {
        self.load(cx);
        self.actor = Actor::User;
        let before = self.rules.as_ref().unwrap().denies(self.actor, action);
        self.review(action, cx);
        assert_eq!(
            Rules::load(&self.root).unwrap().denies(self.actor, action),
            before
        );
        self.review(action, cx);
        assert_ne!(
            Rules::load(&self.root).unwrap().denies(self.actor, action),
            before
        );
    }
    pub(super) fn fixture_delegation(&mut self, tree: &std::path::Path, cx: &mut Context<Self>) {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap())
            .canonicalize()
            .unwrap();
        let temp = std::env::temp_dir().canonicalize().unwrap();
        assert_eq!(home, temp.parent().unwrap().join("home"));
        assert!(self.root.starts_with(&temp) && tree.starts_with(&temp));
        self.load(cx);
        self.actor = Actor::Role;
        let action = Action::DelegatedEdit;
        for before in [false, true] {
            self.review(action, cx);
            assert!(self.confirm == Some(action));
            assert_eq!(
                Rules::load(tree)
                    .unwrap()
                    .main_checkout()
                    .unwrap()
                    .unwrap()
                    .denies(Actor::Role, action),
                before
            );
            self.review(action, cx);
            assert!(self.confirm.is_none());
            let main = Rules::load(tree).unwrap().main_checkout().unwrap().unwrap();
            assert_eq!(main.denies(Actor::Role, action), !before);
            assert!(!main.denies(Actor::User, Action::AgentWrite));
        }
    }
}
