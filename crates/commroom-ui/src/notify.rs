//! Desktop notifications. Policy (J3): the text is built from a fixed verb and the bot's role label only.
//! It never takes message text, a prompt, a room title (titles are often made from the first prompt) or an id.
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Reply, NeedsApproval }

/// `room_id` is for routing inside the app only; it is never shown or sent to the OS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification { pub title: String, pub body: String, pub room_id: String }

/// The only place notification text is made. No message-text parameter exists on purpose.
pub fn compose(kind: Kind, role: &str, room_id: &str) -> Notification {
    let role = clean(role);
    let role = if role.is_empty() { "Assistant".to_string() } else { role };
    let (title, body) = match kind {
        Kind::Reply => (format!("{role} replied"), "Open Commroom to read the reply.".to_string()),
        Kind::NeedsApproval => (format!("{role} needs your approval"), "Open Commroom to answer.".to_string()),
    };
    Notification { title, body, room_id: room_id.into() }
}

/// Role labels come from the gateway: drop control characters, cap the length.
fn clean(s: &str) -> String { s.chars().filter(|c| !c.is_control()).take(40).collect::<String>().trim().to_string() }

/// AppleScript string literal body: escape backslash and quote.
pub fn applescript_escape(s: &str) -> String { s.replace('\\', "\\\\").replace('"', "\\\"") }

fn quiet(c: &mut Command) -> &mut Command { c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()) }

fn reap(mut c: Command) {
    if let Ok(mut ch) = quiet(&mut c).spawn() { std::thread::spawn(move || { let _ = ch.wait(); }); } // a missing binary is fine
}

/// Fire and forget (notify-send on Linux, osascript on macOS). Never blocks, never panics.
pub fn send(n: &Notification) {
    if cfg!(target_os = "macos") {
        let mut c = Command::new("osascript");
        c.arg("-e").arg(format!(r#"display notification "{}" with title "{}""#, applescript_escape(&n.body), applescript_escape(&n.title)));
        reap(c);
    } else {
        let mut c = Command::new("notify-send");
        c.args(["--app-name=Commroom", "--"]).arg(&n.title).arg(&n.body);
        reap(c);
    }
}

fn run(prog: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(prog).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// OS "reduce motion" hint, read once at start. None = unknown.
pub fn os_reduced_motion() -> Option<bool> {
    if cfg!(target_os = "macos") {
        run("defaults", &["read", "com.apple.universalaccess", "reduceMotion"]).map(|v| v == "1")
    } else {
        run("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"]).map(|v| v == "false")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_never_holds_prompt_or_title() {
        // The fake backend echoes prompts back ("Demo reply to: ..."); a title may come from the first prompt.
        let prompt = "rotate the production database password hunter2";
        let title = "Rotate the production database password";
        let reply = format!("Demo reply to: {prompt}");
        for kind in [Kind::Reply, Kind::NeedsApproval] {
            let n = compose(kind, "Build Engineer", "r1");
            let shown = format!("{}\n{}", n.title, n.body);
            for secret in [prompt, title, reply.as_str(), "hunter2", "r1"] { assert!(!shown.contains(secret), "{shown:?} leaks {secret:?}"); }
            assert!(n.title.starts_with("Build Engineer"));
        }
    }
    #[test]
    fn role_is_cleaned_and_defaults() {
        assert_eq!(compose(Kind::Reply, "", "x").title, "Assistant replied");
        assert_eq!(compose(Kind::Reply, "A\nB\u{7}", "x").title, "AB replied");
        assert_eq!(compose(Kind::Reply, &"x".repeat(500), "x").title.chars().count(), 40 + " replied".len());
    }
    #[test]
    fn applescript_quotes_escaped() {
        assert_eq!(applescript_escape(r#"a"b\c"#), r#"a\"b\\c"#);
    }
}
