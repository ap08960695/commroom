//! Profile id -> readable role label. Raw ids are never shown.

/// Known profile ids (normalised: lowercase, words joined by '-') and their labels.
pub const ROLES: &[(&str, &str)] = &[
    ("default", "General Assistant"),
    ("general", "General Assistant"),
    ("assistant", "General Assistant"),
    ("dev", "Software Engineer"),
    ("coder", "Software Engineer"),
    ("developer", "Software Engineer"),
    ("builder", "Build Engineer"),
    ("build", "Build Engineer"),
    ("release", "Release Manager"),
    ("reviewer", "Code Reviewer"),
    ("code-review", "Code Reviewer"),
    ("research", "Researcher"),
    ("ops", "Operations Engineer"),
    ("qa", "QA Engineer"),
    ("writer", "Technical Writer"),
    ("security", "Security Analyst"),
];

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Looks like a machine id (uuid / long hex / digits only): never show it.
fn opaque(ws: &[String]) -> bool {
    ws.iter().all(|w| w.chars().all(|c| c.is_ascii_digit()))
        || ws.iter().any(|w| w.len() >= 12 && w.chars().all(|c| c.is_ascii_hexdigit()))
        || ws.concat().len() >= 24 && ws.iter().all(|w| w.chars().all(|c| c.is_ascii_hexdigit()))
}

fn title(ws: &[String]) -> String {
    ws.iter().map(|w| { let mut c = w.chars(); c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect()) }).collect::<Vec<_>>().join(" ")
}

/// Accepts a raw profile id ("release-captain") or an already title-cased label ("Release Captain").
pub fn role_label(profile: &str) -> String {
    let ws = words(profile);
    if ws.is_empty() || opaque(&ws) { return "Assistant".into(); }
    if let Some((_, l)) = ROLES.iter().find(|(_, l)| l.eq_ignore_ascii_case(profile.trim())) { return (*l).into(); }
    let key = ws.join("-");
    ROLES.iter().find(|(k, _)| *k == key).map_or_else(|| title(&ws), |(_, l)| (*l).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_fallback_and_idempotent() {
        assert_eq!(role_label("release"), "Release Manager");
        assert_eq!(role_label("Code Review"), "Code Reviewer"); // core's title-cased label maps too
        assert_eq!(role_label("release-captain"), "Release Captain");
        assert_eq!(role_label("data_pipeline_bot"), "Data Pipeline Bot");
        for (_, l) in ROLES { assert_eq!(role_label(l), *l, "{l}"); }
    }
    #[test]
    fn opaque_ids_never_shown() {
        assert_eq!(role_label(""), "Assistant");
        assert_eq!(role_label("  "), "Assistant");
        assert_eq!(role_label("12345"), "Assistant");
        assert_eq!(role_label("3f2a9c1e-77ab-4c1d-9e0f-aa11bb22cc33"), "Assistant");
    }
}
