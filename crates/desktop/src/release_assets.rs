use super::{MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::remote::assets::{self, Asset};
use std::path::PathBuf;

fn destination(value: &str) -> Option<PathBuf> {
    let path = PathBuf::from(value.trim());
    (path.is_absolute() && path.is_dir() && !path.is_symlink())
        .then(|| path.canonicalize().ok())
        .flatten()
}

pub struct ReleaseAssets {
    root: PathBuf,
    folder: Entity<TextInput>,
    assets: Vec<Asset>,
    reviewed: Option<(Asset, PathBuf)>,
    busy: bool,
    status: String,
}
impl ReleaseAssets {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            folder: cx.new(|cx| TextInput::new(cx, "Download folder")),
            assets: Vec::new(),
            reviewed: None,
            busy: false,
            status: "Refresh releases and choose one verified asset".into(),
        }
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.reviewed = None;
        self.assets.clear();
        self.busy = true;
        self.status = "Reading release assets…".into();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { assets::list(&root) });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match outcome {
                    Ok(items) => {
                        panel.status = format!(
                            "{} assets with published SHA-256 available · choose one",
                            items.len()
                        );
                        panel.assets = items;
                    }
                    Err(error) => panel.status = format!("Release list failed · {error}"),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn review(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.busy || self.folder.read(cx).is_composing() {
            return;
        }
        self.reviewed = None;
        let Some(asset) = self.assets.get(index).cloned() else {
            return;
        };
        let folder = destination(self.folder.read(cx).value());
        if let Some(folder) = folder {
            self.status = format!(
                "Review {} · account {} · {} · {} · {} bytes · published SHA-256 {} · destination {}. Confirm to download.",
                asset.repository,
                asset.login,
                asset.tag,
                asset.name,
                asset.size,
                asset.sha256,
                folder.display()
            );
            self.reviewed = Some((asset, folder));
        } else {
            self.status = "Choose an existing absolute destination folder without a symlink".into();
        }
        cx.notify();
    }
    fn download(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.folder.read(cx).is_composing() {
            return;
        }
        let Some((asset, folder)) = self.reviewed.take() else {
            return;
        };
        if destination(self.folder.read(cx).value()).as_ref() != Some(&folder)
            || !self.assets.contains(&asset)
        {
            self.status = "Destination or asset changed · review again".into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.status = "Downloading and verifying selected asset…".into();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { assets::download(&root, &asset, &folder) });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.status = match outcome {
                    Ok(path) => format!("Verified download saved at {}", path.display()),
                    Err(error) => format!("Download stopped · {error}"),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
impl Render for ReleaseAssets {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page =
            div()
                .id("release-assets")
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_lg()
                        .text_color(rgb(MINT))
                        .child(super::locale::tr("GitHub release assets")),
                )
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Only assets with a published SHA-256 are listed. Files are checked after download.")))
                .child(
                    button("Refresh release assets")
                        .on_click(cx.listener(|s, _, _, cx| s.refresh(cx))),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(super::locale::tr("Existing absolute download folder")),
                )
                .child(div().h(px(34.)).child(self.folder.clone()))
                .child(div().text_color(rgb(MUTED)).child(self.status.clone()));
        for (index, asset) in self.assets.iter().enumerate() {
            page = page.child(
                div()
                    .id(("release-asset", index))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(format!(
                        "{} · {} · {} · {} bytes",
                        asset.repository, asset.tag, asset.name, asset.size
                    ))
                    .child(
                        button("Review")
                            .id(("review-asset", index))
                            .on_click(cx.listener(move |s, _, _, cx| s.review(index, cx))),
                    ),
            );
        }
        if self.reviewed.is_some() {
            page = page.child(
                button("Confirm verified download")
                    .on_click(cx.listener(|s, _, _, cx| s.download(cx))),
            );
        }
        page
    }
}

#[cfg(test)]
mod tests {
    #[::core::prelude::v1::test]
    fn destination_requires_existing_absolute_folder() {
        use super::destination;
        let root = std::env::temp_dir().join(format!("kitweft-assets-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(
            destination(root.to_str().unwrap()),
            Some(root.canonicalize().unwrap())
        );
        assert!(destination("relative").is_none());
        assert!(destination(root.join("missing").to_str().unwrap()).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
