//! Chat commands typed in the composer (A17, A26, A27, A28, B10): parsing only. The view-model runs them.
/// A line that starts with '/' ("//" sends a literal '/').
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// `/background <text>` (`/bg`): a side task; its answer comes back to this chat later.
    Background(String),
    /// `/btw <text>`: a quick side question that does not touch the main turn.
    Btw(String),
    /// `/compress [focus]`: shrink the context now.
    Compress(Option<String>),
    /// `/branch`: copy this chat into a new one.
    Branch,
    /// `/hide`: hide this chat from the list.
    Hide,
    /// `/agents`: the delegated children (subagents) of this chat.
    Agents,
    /// Anything else goes to the gateway (`slash.exec`), e.g. `/model`, `/help`.
    Exec(String),
}

/// `None`: not a command (send as a prompt).
pub fn parse(line: &str) -> Option<Cmd> {
    let l = line.trim();
    let rest = l.strip_prefix('/').filter(|r| !r.starts_with('/') && !r.is_empty())?;
    let (name, arg) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(n, a)| (n, a.trim()));
    let arg = (!arg.is_empty()).then(|| arg.to_string());
    Some(match (name.to_lowercase().as_str(), arg) {
        ("background" | "bg", Some(a)) => Cmd::Background(a),
        ("btw", Some(a)) => Cmd::Btw(a),
        ("compress", a) => Cmd::Compress(a),
        ("branch", None) => Cmd::Branch,
        ("hide", None) => Cmd::Hide,
        ("agents" | "subagents", None) => Cmd::Agents,
        _ => Cmd::Exec(rest.to_string()),
    })
}

/// "//text" -> "/text" (escaped slash); other text unchanged.
pub fn unescape(line: &str) -> &str { if line.trim_start().starts_with("//") { &line.trim_start()[1..] } else { line } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_parse_and_plain_text_does_not() {
        assert_eq!(parse("/bg  build the docs "), Some(Cmd::Background("build the docs".into())));
        assert_eq!(parse("/btw what time is it"), Some(Cmd::Btw("what time is it".into())));
        assert_eq!(parse("/compress"), Some(Cmd::Compress(None)));
        assert_eq!(parse("/compress tests"), Some(Cmd::Compress(Some("tests".into()))));
        assert_eq!(parse("/branch"), Some(Cmd::Branch));
        assert_eq!(parse("/Agents"), Some(Cmd::Agents));
        assert_eq!(parse("/model gpt"), Some(Cmd::Exec("model gpt".into())));
        assert_eq!(parse("/background"), Some(Cmd::Exec("background".into())), "no text: the gateway explains");
        assert_eq!(parse("hello /bg"), None);
        assert_eq!(parse("//not a command"), None);
        assert_eq!(parse("/"), None);
        assert_eq!(unescape("//etc/hosts"), "/etc/hosts");
        assert_eq!(unescape("plain"), "plain");
    }
}
