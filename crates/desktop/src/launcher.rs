use super::*;
use std::ffi::OsString;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    Workspace,
    Commands,
    Projects,
    Search,
    Mission,
    Services,
}

pub(super) fn parse(
    mut args: impl Iterator<Item = OsString>,
) -> Result<(Entry, Option<PathBuf>), &'static str> {
    let Some(first) = args.next() else {
        return Ok((Entry::Workspace, None));
    };
    let (mode, path) = match first.to_str() {
        Some("--launcher") => (Entry::Commands, args.next()),
        Some("--projects") => (Entry::Projects, args.next()),
        Some("--search") => (Entry::Search, args.next()),
        Some("--ai") => (Entry::Mission, args.next()),
        Some("--services") => (Entry::Services, args.next()),
        Some("--") => (
            Entry::Workspace,
            Some(args.next().ok_or("Expected path after --")?),
        ),
        Some(flag) if flag.starts_with('-') => {
            return Err("Unknown option. Use -- before a path beginning with a dash.");
        }
        _ => (Entry::Workspace, Some(first)),
    };
    if args.next().is_some()
        || (mode != Entry::Workspace
            && path
                .as_ref()
                .is_some_and(|p| p.to_string_lossy().starts_with('-')))
    {
        return Err("Choose one launcher mode and one optional path");
    }
    if path.as_ref().is_some_and(|p| p.is_empty()) {
        return Err("Empty project path");
    }
    Ok((mode, path.map(PathBuf::from)))
}

impl Entry {
    pub(super) fn open(self, s: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>) {
        match self {
            Self::Workspace => (),
            Self::Commands => s.toggle_palette(w, cx),
            Self::Projects => s.show_tool(Pane::Projects, cx),
            Self::Mission => s.show_tool(Pane::Control, cx),
            Self::Services => s.toggle_services(w, cx),
            Self::Search => {
                s.searching = true;
                w.focus(&s.query.focus_handle(cx), cx);
                cx.notify();
            }
        }
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn launch_arguments_only_select_a_destination() {
    let parse = |args: &[&str]| parse(args.iter().map(OsString::from));
    assert_eq!(parse(&[]).unwrap(), (Entry::Workspace, None));
    for (flag, entry) in [
        ("--launcher", Entry::Commands),
        ("--projects", Entry::Projects),
        ("--search", Entry::Search),
        ("--ai", Entry::Mission),
        ("--services", Entry::Services),
    ] {
        assert_eq!(
            parse(&[flag, "한글 폴더"]).unwrap(),
            (entry, Some("한글 폴더".into()))
        );
        assert!(parse(&[flag, "--run"]).is_err());
        assert!(parse(&[flag, ".", "extra"]).is_err());
    }
    assert_eq!(
        parse(&["--", "--ai"]).unwrap(),
        (Entry::Workspace, Some("--ai".into()))
    );
    assert!(parse(&["--run"]).is_err());
}
