use gpui::{Image, ImageFormat, Img, img, prelude::*, px};
use std::sync::{Arc, LazyLock};

fn image(name: &str) -> Option<Arc<Image>> {
    macro_rules! png {
        ($file:literal) => {{
            static IMAGE: LazyLock<Arc<Image>> = LazyLock::new(|| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    include_bytes!(concat!("../assets/providers/", $file, ".png")).to_vec(),
                ))
            });
            IMAGE.clone()
        }};
    }
    Some(match name {
        "Codex" | "codex" => png!("codex-color"),
        "Claude Code" | "claude" => png!("claude-color"),
        "Gemini CLI" | "Gemini" | "gemini" => png!("gemini-color"),
        "Ollama" | "ollama" => png!("ollama"),
        "OpenCode" | "opencode" => png!("opencode"),
        "Antigravity" | "agy" | "antigravity" => png!("antigravity-color"),
        _ => return None,
    })
}

pub(super) fn icon(name: &str) -> Option<Img> {
    image(name).map(|image| img(image).size(px(17.)).flex_none())
}

#[cfg(test)]
mod tests {

    #[test]
    fn provider_labels_and_commands_share_cached_marks() {
        use super::*;
        for (label, command) in [
            ("Codex", "codex"),
            ("Claude Code", "claude"),
            ("Gemini CLI", "gemini"),
            ("Ollama", "ollama"),
            ("OpenCode", "opencode"),
            ("Antigravity", "agy"),
        ] {
            assert!(Arc::ptr_eq(
                &image(label).unwrap(),
                &image(command).unwrap()
            ));
        }
        assert!(image("agy-wrapper").is_none());
        assert!(image("Workspace").is_none());
    }
}
