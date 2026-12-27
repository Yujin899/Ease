//! GitHub Releases parser, semver comparison, changelog Markdown stripping, and update memory.
//! Adapted from Smooth's release/update design.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

pub const REPO: &str = "Yujin899/Ease";
pub const ASSET_NAME: &str = "ease.exe";
pub const MAX_BINARY_BYTES: u64 = 32 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// Parse `"0.2.0"` or `"v0.2.0"`. Ignores prerelease suffixes (e.g. `-beta`).
    pub fn parse(s: &str) -> Option<Version> {
        let mut parts = s
            .trim()
            .trim_start_matches('v')
            .split('.')
            .map(|p| (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse::<u32>().ok()).flatten());
        let v = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(v)
    }

    pub fn own() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_default()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    Head(String),
    Item(String),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub notes: Vec<Note>,
    pub url: String,
    pub size: u64,
    /// Lowercase hex SHA-256 when provided by GitHub's asset `digest` field.
    pub sha256: Option<String>,
    pub page: String,
}

/// Parse GitHub's `/repos/Yujin899/Ease/releases/latest` JSON payload.
pub fn parse_release(json: &str) -> Option<Release> {
    let v: Value = serde_json::from_str(json).ok()?;
    let str_field = |obj: &Value, k: &str| obj.get(k).and_then(Value::as_str).unwrap_or("").to_string();

    if v.get("draft").and_then(Value::as_bool).unwrap_or(false)
        || v.get("prerelease").and_then(Value::as_bool).unwrap_or(false)
    {
        return None;
    }

    let asset = v
        .get("assets")?
        .as_array()?
        .iter()
        .find(|a| str_field(a, "name").eq_ignore_ascii_case(ASSET_NAME))?;

    let version = Version::parse(&str_field(&v, "tag_name"))?;
    let url = str_field(asset, "browser_download_url");
    let page = str_field(&v, "html_url");
    let size = asset.get("size")?.as_u64()?;

    let valid_origin = url.starts_with(&format!("https://github.com/{REPO}/releases/download/"))
        && page.starts_with(&format!("https://github.com/{REPO}/releases/"));
    if !valid_origin || !(1..=MAX_BINARY_BYTES).contains(&size) {
        return None;
    }

    let digest = str_field(asset, "digest").to_ascii_lowercase();
    let sha256 = digest
        .strip_prefix("sha256:")
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string);

    Some(Release {
        version,
        notes: parse_notes(&str_field(&v, "body")),
        url,
        size,
        sha256,
        page,
    })
}

/// Parse GitHub Release Markdown body into clean headings, bullet items, and paragraphs.
pub fn parse_notes(md: &str) -> Vec<Note> {
    let mut out: Vec<Note> = Vec::new();
    let mut continuing = false;
    for raw in md.lines().map(str::trim) {
        if raw.is_empty() || raw.starts_with("<!--") || raw.starts_with("**Full Changelog**") {
            continuing = false;
        } else if raw.starts_with('#') {
            let t = strip_md(raw.trim_start_matches('#'));
            if !t.is_empty() {
                out.push(Note::Head(t));
            }
            continuing = false;
        } else if let Some(rest) = raw.strip_prefix("- ").or_else(|| raw.strip_prefix("* ")) {
            let t = strip_md(rest);
            if !t.is_empty() {
                out.push(Note::Item(t));
                continuing = true;
            }
        } else if continuing {
            if let Some(Note::Item(prev) | Note::Text(prev)) = out.last_mut() {
                let extra = strip_md(raw);
                if !extra.is_empty() {
                    prev.push(' ');
                    prev.push_str(&extra);
                }
            }
        } else {
            let t = strip_md(raw);
            if !t.is_empty() {
                out.push(Note::Text(t));
                continuing = true;
            }
        }
    }
    out.truncate(60);
    out
}

fn strip_md(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('[') {
        let Some((b, c)) = rest[a..]
            .find("](")
            .and_then(|b| Some((a + b, a + b + rest[a + b..].find(')')?)))
        else {
            break;
        };
        out.push_str(&rest[..a]);
        out.push_str(&rest[a + 1..b]);
        rest = &rest[c + 1..];
    }
    out.push_str(rest);
    out.replace("**", "")
        .replace('`', "")
        .trim()
        .chars()
        .take(320)
        .collect()
}

/// Persisted in `%LOCALAPPDATA%\Ease\update.json` so each release only notifies once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateMemory {
    pub ran: String,
    pub told: String,
    pub failed: String,
}

impl UpdateMemory {
    /// Returns `true` the first time we encounter a version newer than previously notified.
    pub fn should_notify(&mut self, v: Version) -> bool {
        let is_new = Version::parse(&self.told).is_none_or(|prev| prev < v);
        if is_new {
            self.told = v.to_string();
        }
        is_new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_semver_versions() {
        assert_eq!(Version::parse("v0.2.0"), Some(Version(0, 2, 0)));
        assert_eq!(Version::parse("0.1.3"), Some(Version(0, 1, 3)));
        assert!(Version(0, 2, 0) > Version(0, 1, 3));
        assert_eq!(Version::parse("v0.2.0-beta.1"), None);
    }

    #[test]
    fn parses_github_release_and_changelog_notes() {
        let json = serde_json::json!({
            "tag_name": "v0.2.1",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/Yujin899/Ease/releases/tag/v0.2.1",
            "body": "## What's Changed\r\n\r\n- **Liquid glass** settings with [live sliders](https://example.com)\r\n  and `config.toml` reload\r\n* Fixed snapped corners\r\n\r\n**Full Changelog**: https://github.com/Yujin899/Ease/compare/v0.2.0...v0.2.1\r\n",
            "assets": [{
                "name": "ease.exe",
                "size": 904704,
                "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "browser_download_url": "https://github.com/Yujin899/Ease/releases/download/v0.2.1/ease.exe"
            }]
        })
        .to_string();

        let rel = parse_release(&json).expect("valid release");
        assert_eq!(rel.version, Version(0, 2, 1));
        assert_eq!(rel.size, 904704);
        assert!(rel.sha256.is_some());
        assert_eq!(
            rel.notes,
            vec![
                Note::Head("What's Changed".into()),
                Note::Item("Liquid glass settings with live sliders and config.toml reload".into()),
                Note::Item("Fixed snapped corners".into()),
            ]
        );
    }

    #[test]
    fn rejects_wrong_origin_or_draft() {
        let bad = serde_json::json!({
            "tag_name": "v0.3.0",
            "draft": false,
            "prerelease": false,
            "html_url": "https://evil.example/releases/v0.3.0",
            "body": "",
            "assets": [{
                "name": "ease.exe",
                "size": 1000,
                "browser_download_url": "https://evil.example/ease.exe"
            }]
        })
        .to_string();
        assert!(parse_release(&bad).is_none());
    }

    #[test]
    fn memory_notifies_once_per_version() {
        let mut mem = UpdateMemory::default();
        assert!(mem.should_notify(Version(0, 2, 1)));
        assert!(!mem.should_notify(Version(0, 2, 1)));
        assert!(mem.should_notify(Version(0, 2, 2)));
    }
}
