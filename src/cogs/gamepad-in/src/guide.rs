//! The cog's guide (WeftOS ADR-104): `guide/guide.toml` plus one Markdown page per topic,
//! compiled in so a companion app can show the guide that matches this exact version.

pub const TOML: &str = include_str!("../guide/guide.toml");

pub const PAGES: [(&str, &str); 4] = [
    ("start", include_str!("../guide/start.md")),
    ("setup", include_str!("../guide/setup.md")),
    ("troubleshoot", include_str!("../guide/troubleshoot.md")),
    ("api", include_str!("../guide/api.md")),
];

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
    fn every_page_has_a_title_and_summary() {
        for (id, md) in PAGES {
            assert!(
                md.lines().next().is_some_and(|l| l.starts_with("# ")),
                "{id}: title"
            );
            assert!(md.lines().any(|l| l.starts_with("> ")), "{id}: summary");
        }
    }

    #[test]
    fn guide_version_matches_the_cog() {
        let want = format!("cog_version = \"{}\"", env!("CARGO_PKG_VERSION"));
        assert!(TOML.lines().any(|l| l == want), "{want}");
    }
}
