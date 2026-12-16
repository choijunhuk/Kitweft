//! Portable workflow documents. Scope describes intended sharing and grants no permissions.
use super::{MAX_TEMPLATE, Plan, template_path};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub scope: String,
    pub name: String,
    pub version: u32,
    pub document: String,
}
impl Template {
    pub fn new(scope: &str, name: &str, version: u32, document: &str) -> Result<Self, String> {
        if !matches!(scope, "personal" | "team" | "community")
            || name.is_empty()
            || name.contains("--")
            || version == 0
        {
            return Err("Use a scope, simple template name and positive version".into());
        }
        if document.len() > MAX_TEMPLATE {
            return Err("Template exceeds 64 KiB".into());
        }
        Plan::parse(document)?;
        let template = Self {
            scope: scope.into(),
            name: name.into(),
            version,
            document: document.into(),
        };
        template_path(Path::new("."), &template.key()).map_err(|e| e.to_string())?;
        Ok(template)
    }
    pub fn key(&self) -> String {
        format!("{}--{}--v{}", self.scope, self.name, self.version)
    }
    pub fn encode(&self) -> Result<String, String> {
        let data: Value = serde_json::from_str(&self.document).map_err(|e| e.to_string())?;
        if sensitive(&data) || crate::memory::sensitive(&self.document) {
            return Err("Possible credentials in template. Remove them before sharing.".into());
        }
        Ok(json!({"format":"kitweft-workflow-1","scope":self.scope,"name":self.name,"version":self.version,"document":self.document}).to_string())
    }
    pub fn decode(text: &str) -> Result<Self, String> {
        if text.len() > MAX_TEMPLATE * 2 + 512 {
            return Err("Import exceeds size limit".into());
        }
        let v: Value = serde_json::from_str(text).map_err(|_| "Invalid template JSON")?;
        if v["format"] != "kitweft-workflow-1" || v.as_object().is_none_or(|o| o.len() != 5) {
            return Err("Unsupported template format".into());
        }
        let parsed = Self::new(
            v["scope"].as_str().unwrap_or_default(),
            v["name"].as_str().unwrap_or_default(),
            v["version"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("Invalid version")?,
            v["document"].as_str().ok_or("Expected workflow text")?,
        )?;
        parsed.encode()?;
        Ok(parsed)
    }
}
fn sensitive(v: &Value) -> bool {
    match v {
        Value::Array(items) => items.iter().any(sensitive),
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            matches!(
                key.to_ascii_lowercase().as_str(),
                "token" | "password" | "secret" | "api_key" | "authorization"
            ) || sensitive(value)
        }),
        Value::String(text) => {
            crate::memory::sensitive(text) || text.split_whitespace().any(crate::memory::sensitive)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_are_inert_and_preserve_original_bytes() {
        let dir = std::env::temp_dir().join(format!("kw-versions-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let text = r#"{"tasks":[{"id":"one","command":"echo 한글","manual":true}],"future":12345678901234567890}"#;
        for scope in ["personal", "team", "community"] {
            let one = Template::new(scope, "demo", 1, text).unwrap();
            let two = Template::new(scope, "demo", 2, &text.replace("한글", "second")).unwrap();
            assert_eq!(Template::decode(&one.encode().unwrap()).unwrap(), one);
            for t in [&one, &two] {
                super::super::save_template(&dir, &t.key(), &t.document).unwrap();
            }
            assert!(super::super::save_template(&dir, &one.key(), &two.document).is_err());
            assert_eq!(super::super::load_template(&dir, &one.key()).unwrap(), text);
        }
        assert_eq!(super::super::list_templates(&dir).unwrap().len(), 6);
        for name in ["../evil", "bad--name", ""] {
            assert!(Template::new("team", name, 1, text).is_err());
        }
        let secret = Template::new(
            "team",
            "demo",
            1,
            &text.replace("echo 한글", "env API_KEY=private echo"),
        )
        .unwrap();
        assert!(secret.encode().is_err());
        assert!(Template::decode(&"a".repeat(200000)).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
