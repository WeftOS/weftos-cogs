//! The cog's guide (WeftOS ADR-104): `guide/guide.toml` plus one Markdown page per topic,
//! compiled in so a companion app always shows the guide that matches this cog version.

pub const TOML: &str = include_str!("../guide/guide.toml");

pub const PAGES: [(&str, &str); 5] = [
    ("start", include_str!("../guide/start.md")),
    ("setup", include_str!("../guide/setup.md")),
    ("safety", include_str!("../guide/safety.md")),
    ("troubleshoot", include_str!("../guide/troubleshoot.md")),
    ("api", include_str!("../guide/api.md")),
];

/// The guide as `{"toml": "...", "pages": {id: markdown}}`, the shape the other cogs serve at
/// `GET /guide`. This cog has no HTTP export, so `--guide` prints it.
pub fn bundle_json() -> serde_json::Value {
    let pages: serde_json::Map<String, serde_json::Value> = PAGES
        .iter()
        .map(|(id, md)| {
            (
                (*id).to_string(),
                serde_json::Value::String((*md).to_string()),
            )
        })
        .collect();
    serde_json::json!({ "toml": TOML, "pages": pages })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_pages_match_the_guide_toml_page_list() {
        let line = TOML
            .lines()
            .find(|l| l.starts_with("pages = ["))
            .expect("pages line");
        let listed: Vec<&str> = line
            .trim_start_matches("pages = [")
            .trim_end_matches(']')
            .split(',')
            .map(|s| s.trim().trim_matches('"'))
            .collect();
        let embedded: Vec<&str> = PAGES.iter().map(|(id, _)| *id).collect();
        assert_eq!(listed, embedded);
    }

    #[test]
    fn every_page_starts_with_a_title_and_summary() {
        for (id, md) in PAGES {
            assert!(
                md.lines().next().is_some_and(|l| l.starts_with("# ")),
                "{id}: first line must be '# Title'"
            );
            assert!(
                md.lines().any(|l| l.starts_with("> ")),
                "{id}: needs a '> summary' line"
            );
        }
    }

    #[test]
    fn guide_version_matches_the_cog() {
        let want = format!("cog_version = \"{}\"", env!("CARGO_PKG_VERSION"));
        assert!(TOML.lines().any(|l| l == want), "{want}");
    }

    #[test]
    fn links_point_at_listed_pages() {
        let mut in_links = false;
        for l in TOML.lines() {
            if l.starts_with('[') {
                in_links = l == "[links]";
            } else if in_links && l.contains('=') {
                let page = l.split('=').nth(1).unwrap().trim().trim_matches('"');
                assert!(PAGES.iter().any(|(id, _)| *id == page), "{l}");
            }
        }
    }
}
