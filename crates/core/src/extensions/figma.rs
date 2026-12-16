//! A reviewed handoff to the system HTTPS handler. No API access or credential storage.
use super::{Path, PathBuf, activity, io};
use crate::{
    policy::{self, Action, Actor},
    usage::Ledger,
};

#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    root: PathBuf,
    url: String,
    input: String,
}

fn invalid() -> io::Error {
    io::Error::other("Expected a Figma file or design HTTPS link")
}
fn authorize(root: &Path) -> io::Result<()> {
    policy::check_for(root, Actor::User, Action::Transfer)?;
    policy::check_for(root, Actor::Extension, Action::Transfer)?;
    policy::check_for(root, Actor::Extension, Action::External)
}

impl Link {
    pub fn review(root: &Path, input: &str) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir()
            || input.len() > 2048
            || input.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(invalid());
        }
        authorize(&root)?;
        let raw = input
            .strip_prefix("https://www.figma.com/")
            .or_else(|| input.strip_prefix("https://figma.com/"))
            .ok_or_else(invalid)?;
        let raw = raw.split('#').next().ok_or_else(invalid)?;
        let (path, query) = raw.split_once('?').unwrap_or((raw, ""));
        let mut parts = path.split('/');
        let kind = parts
            .next()
            .filter(|k| matches!(*k, "design" | "file"))
            .ok_or_else(invalid)?;
        let key = parts
            .next()
            .filter(|key| {
                (6..=80).contains(&key.len()) && key.bytes().all(|c| c.is_ascii_alphanumeric())
            })
            .ok_or_else(invalid)?;
        if parts.nth(1).is_some() {
            return Err(invalid());
        }
        let mut url = format!("https://www.figma.com/{kind}/{key}");
        let mut node = None;
        for pair in query.split('&') {
            if let Some(value) = pair.strip_prefix("node-id=") {
                let value = value
                    .replace("%3A", "-")
                    .replace("%3a", "-")
                    .replace(':', "-");
                let (page, item) = value.split_once('-').ok_or_else(invalid)?;
                if node.is_some()
                    || ![page, item].iter().all(|s| {
                        !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit())
                    })
                {
                    return Err(invalid());
                }
                node = Some(value);
            }
        }
        if let Some(id) = node {
            url.push_str("?node-id=");
            url.push_str(&id);
        }
        Ok(Self {
            root,
            url,
            input: input.into(),
        })
    }
    pub fn matches(&self, input: &str) -> bool {
        self.input == input
    }
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn request(&self, root: &Path, current: &str, open: impl FnOnce(&str)) -> io::Result<bool> {
        if Self::review(root, current)? != *self {
            return Err(io::Error::other("Figma link changed. Review again."));
        }
        let db = Ledger::local()?;
        let id = activity::insert(&db, &self.root, activity::Origin::Direct, 11, 0, 4)?;
        authorize(&self.root)?;
        open(&self.url);
        Ok(db
            .query(
                "UPDATE tool_activity SET outcome=5 WHERE id=?1 AND outcome IS NULL",
                &[id],
            )
            .is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_expected_hosts_and_file_ids_survive() {
        let temp = std::env::temp_dir().join(format!("kw-figma-{}", std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        let root = temp.as_path();
        let value = "https://www.figma.com/design/ABC1234/Example?node-id=3%3A45&t=private#frag";
        let link = Link::review(root, value).unwrap();
        assert_eq!(
            link.url(),
            "https://www.figma.com/design/ABC1234?node-id=3-45"
        );
        assert!(
            link.request(root, "https://figma.com/file/OTHER123", |_| panic!())
                .is_err()
        );
        for bad in [
            "http://figma.com/file/ABC1234",
            "https://figma.com@evil.invalid/file/ABC1234",
            "https://figma.com.evil.invalid/design/ABC1234",
            "https://www.figma.com/file/../value",
            "https://figma.com/design/ABC1234?node-id=1-2&node-id=3-4",
            "https://figma.com/design/ABC1234?node-id=x-y",
        ] {
            assert!(Link::review(root, bad).is_err(), "{bad}");
        }
        std::fs::remove_dir(temp).unwrap();
    }
}
