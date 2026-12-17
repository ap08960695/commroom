//! Small Markdown parser for chat messages: headings, bold/italic/strike, inline and fenced code, lists,
//! quotes, rules, links, simple tables. Pure (no egui). Anything it does not know stays plain text.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline { pub text: String, pub bold: bool, pub italic: bool, pub strike: bool, pub code: bool, pub link: Option<String> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item { pub depth: usize, /// "•" or "3."
    pub marker: String, pub text: Vec<Inline> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(u8, Vec<Inline>),
    Para(Vec<Inline>),
    Code { lang: String, text: String },
    List(Vec<Item>),
    Quote(Vec<Inline>),
    Rule,
    Table { head: Vec<Vec<Inline>>, rows: Vec<Vec<Vec<Inline>>> },
}

/// Only http and https links are clickable. No control characters or spaces, a host must follow.
pub fn safe_url(u: &str) -> bool {
    let u = u.trim();
    let l = u.to_ascii_lowercase();
    let rest = l.strip_prefix("https://").or_else(|| l.strip_prefix("http://"));
    u.len() <= 2048 && !u.chars().any(|c| c.is_control() || c.is_whitespace())
        && rest.is_some_and(|r| r.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '[') )
}

// ---------------- inline ----------------

pub fn parse_inline(src: &str) -> Vec<Inline> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = vec![];
    inline(&chars, Inline::default(), &mut out);
    merge(out)
}

fn merge(v: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = vec![];
    for i in v.into_iter().filter(|i| !i.text.is_empty()) {
        match out.last_mut() {
            Some(l) if (l.bold, l.italic, l.strike, l.code, &l.link) == (i.bold, i.italic, i.strike, i.code, &i.link) => l.text.push_str(&i.text),
            _ => out.push(i),
        }
    }
    out
}

fn find(c: &[char], from: usize, pat: &[char]) -> Option<usize> {
    (from..c.len().saturating_sub(pat.len() - 1)).find(|&i| c[i..].starts_with(pat))
}
/// Index of the `)` that closes a `(` opened just before `from` (nested pairs allowed).
fn close_paren(c: &[char], from: usize) -> Option<usize> {
    let mut d = 0;
    for (k, &x) in c.iter().enumerate().skip(from) {
        match x { '(' => d += 1, ')' if d == 0 => return Some(k), ')' => d -= 1, _ => {} }
    }
    None
}
fn word(c: char) -> bool { c.is_alphanumeric() }

fn inline(c: &[char], st: Inline, out: &mut Vec<Inline>) {
    let mut buf = String::new();
    let mut i = 0;
    macro_rules! flush { () => { if !buf.is_empty() { out.push(Inline { text: std::mem::take(&mut buf), ..st.clone() }); } } }
    while i < c.len() {
        let ch = c[i];
        let prev = if i > 0 { Some(c[i - 1]) } else { None };
        // escapes
        if ch == '\\' && c.get(i + 1).is_some_and(|n| n.is_ascii_punctuation()) { buf.push(c[i + 1]); i += 2; continue; }
        // inline code: a run of backticks closes with a run of the same length
        if ch == '`' {
            let n = c[i..].iter().take_while(|&&x| x == '`').count();
            let pat = vec!['`'; n];
            if let Some(j) = find(c, i + n, &pat) {
                flush!();
                let t: String = c[i + n..j].iter().collect();
                out.push(Inline { text: t.trim_matches(' ').to_string(), code: true, ..st.clone() });
                i = j + n;
                continue;
            }
            buf.extend(std::iter::repeat_n('`', n)); i += n; continue;
        }
        // links [text](url)
        if ch == '[' {
            if let Some(close) = c[i..].iter().position(|&x| x == ']').map(|p| i + p) {
                if c.get(close + 1) == Some(&'(') {
                    if let Some(end) = close_paren(c, close + 2) {
                        let url: String = c[close + 2..end].iter().collect();
                        let img = buf.ends_with('!'); // A32 image: no decoder in the app, so a link chip that opens it
                        if img { buf.pop(); }
                        flush!();
                        let inner = &c[i + 1..close];
                        if img {
                            let alt: String = inner.iter().collect();
                            let text = format!("Image: {}", if alt.trim().is_empty() { "picture" } else { alt.trim() });
                            out.push(Inline { text, code: true, link: Some(url.trim().to_string()).filter(|u| safe_url(u)), ..st.clone() });
                            i = end + 1;
                            continue;
                        }
                        if safe_url(&url) { inline(inner, Inline { link: Some(url.trim().to_string()), ..st.clone() }, out); }
                        else { inline(inner, st.clone(), out); } // unsafe scheme: show the words, no link
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        // bare http(s) links
        if (ch == 'h') && !prev.is_some_and(word) && (c[i..].starts_with(&['h', 't', 't', 'p', ':', '/', '/']) || c[i..].starts_with(&['h', 't', 't', 'p', 's', ':', '/', '/'])) {
            let end = c[i..].iter().position(|x| x.is_whitespace() || matches!(x, '<' | '>' | '"')).map_or(c.len(), |p| i + p);
            let mut e = end;
            while e > i && matches!(c[e - 1], '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '*' | '_') { e -= 1; }
            let url: String = c[i..e].iter().collect();
            if safe_url(&url) {
                flush!();
                out.push(Inline { text: url.clone(), link: Some(url), ..st.clone() });
                i = e;
                continue;
            }
        }
        // strong / strike / emphasis; an opener must not touch a word on its left, the closer not on its right
        let two = |m: char| ch == m && c.get(i + 1) == Some(&m);
        let (len, kind) = if two('*') || two('_') { (2, 'b') } else if two('~') { (2, 's') } else if ch == '*' || ch == '_' { (1, 'i') } else { (0, ' ') };
        if len > 0 && !prev.is_some_and(word) && c.get(i + len).is_some_and(|n| !n.is_whitespace()) {
            let pat = vec![ch; len];
            let mut from = i + len;
            let mut hit = None;
            while let Some(j) = find(c, from, &pat) {
                let ok_left = c[j - 1] != ' ' && j > i + len;
                let ok_right = !c.get(j + len).is_some_and(|&n| word(n) || n == ch);
                if ok_left && ok_right { hit = Some(j); break; }
                from = j + 1;
            }
            if let Some(j) = hit {
                flush!();
                let mut s2 = st.clone();
                match kind { 'b' => s2.bold = true, 's' => s2.strike = true, _ => s2.italic = true }
                inline(&c[i + len..j], s2, out);
                i = j + len;
                continue;
            }
        }
        buf.push(ch);
        i += 1;
    }
    flush!();
}

// ---------------- blocks ----------------

fn fence(l: &str) -> Option<(char, usize, String)> {
    let t = l.trim_start();
    let ch = t.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let n = t.chars().take_while(|&c| c == ch).count();
    (n >= 3 && l.len() - t.len() < 4).then(|| (ch, n, t[n..].split_whitespace().next().unwrap_or("").to_string()))
}
fn heading(l: &str) -> Option<(u8, &str)> {
    let t = l.trim_start();
    let n = t.chars().take_while(|&c| c == '#').count();
    (1..=6).contains(&n).then(|| t[n..].strip_prefix(' ').or(t[n..].is_empty().then_some(""))).flatten().map(|r| (n as u8, r.trim().trim_end_matches('#').trim_end()))
}
fn is_rule(l: &str) -> bool {
    let t: String = l.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && ["-", "*", "_"].iter().any(|m| t.chars().all(|c| m.starts_with(c)))
}
fn list_marker(l: &str) -> Option<(usize, String, &str)> {
    let indent = l.len() - l.trim_start().len();
    let t = l.trim_start();
    let depth = indent / 2;
    if let Some(r) = ["- ", "* ", "+ "].iter().find_map(|m| t.strip_prefix(m)) { return Some((depth, "•".into(), r)); }
    let n = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if (1..=9).contains(&n) && matches!(t[n..].chars().next(), Some('.' | ')')) && t[n + 1..].starts_with(' ') { return Some((depth, format!("{}.", &t[..n]), t[n + 2..].trim_start())); }
    None
}
fn cells(l: &str) -> Vec<&str> {
    let t = l.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(str::trim).collect()
}
fn is_sep(l: &str) -> bool {
    l.contains('-') && l.contains('|') && cells(l).iter().all(|c| { let c = c.trim_matches(':'); !c.is_empty() && c.chars().all(|x| x == '-') })
}
fn starts_block(l: &str) -> bool { fence(l).is_some() || heading(l).is_some() || is_rule(l) || list_marker(l).is_some() || l.trim_start().starts_with('>') }

pub fn parse(src: &str) -> Vec<Block> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        if l.trim().is_empty() { i += 1; continue; }
        if let Some((ch, n, lang)) = fence(l) {
            let mut text = vec![];
            i += 1;
            while i < lines.len() && !fence(lines[i]).is_some_and(|(c, m, rest)| c == ch && m >= n && rest.is_empty()) { text.push(lines[i]); i += 1; }
            i += 1; // closing fence (or past the end when the block never closed)
            out.push(Block::Code { lang, text: text.join("\n") });
        } else if let Some((lv, t)) = heading(l) {
            out.push(Block::Heading(lv, parse_inline(t)));
            i += 1;
        } else if is_rule(l) {
            out.push(Block::Rule);
            i += 1;
        } else if l.contains('|') && lines.get(i + 1).is_some_and(|n| is_sep(n)) && !is_sep(l) {
            let head: Vec<_> = cells(l).into_iter().map(parse_inline).collect();
            let mut rows = vec![];
            i += 2;
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                let mut r: Vec<_> = cells(lines[i]).into_iter().map(parse_inline).collect();
                r.resize(head.len(), vec![]);
                rows.push(r);
                i += 1;
            }
            out.push(Block::Table { head, rows });
        } else if l.trim_start().starts_with('>') {
            let mut q = vec![];
            while i < lines.len() && lines[i].trim_start().starts_with('>') { q.push(lines[i].trim_start()[1..].trim_start()); i += 1; }
            out.push(Block::Quote(parse_inline(&q.join("\n"))));
        } else if list_marker(l).is_some() {
            let mut items: Vec<Item> = vec![];
            let mut texts: Vec<String> = vec![];
            while i < lines.len() && !lines[i].trim().is_empty() {
                if let Some((depth, marker, rest)) = list_marker(lines[i]) { items.push(Item { depth, marker, text: vec![] }); texts.push(rest.to_string()); }
                else if lines[i].starts_with(' ') && !texts.is_empty() { texts.last_mut().unwrap().push_str(&format!("\n{}", lines[i].trim())); } // continuation
                else { break; }
                i += 1;
            }
            for (it, t) in items.iter_mut().zip(texts) { it.text = parse_inline(&t); }
            out.push(Block::List(items));
        } else {
            let mut p = vec![];
            while i < lines.len() && !lines[i].trim().is_empty() && (p.is_empty() || !starts_block(lines[i])) { p.push(lines[i]); i += 1; }
            out.push(Block::Para(parse_inline(&p.join("\n"))));
        }
    }
    out
}

/// A22: edges of a simple Mermaid flowchart or sequence diagram, as (from, label, to). `None` = other kinds or nothing found.
pub fn mermaid_edges(src: &str) -> Option<Vec<(String, String, String)>> {
    let mut lines = src.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("%%"));
    let kind = lines.next()?;
    let seq = kind.starts_with("sequenceDiagram");
    if !seq && !(kind.starts_with("graph") || kind.starts_with("flowchart")) { return None; }
    let mut names: std::collections::HashMap<String, String> = Default::default();
    let node = |raw: &str, names: &mut std::collections::HashMap<String, String>| -> String {
        let raw = raw.trim().trim_end_matches(';').trim();
        match raw.find(['[', '(', '{', '>']) {
            Some(b) if b > 0 => {
                let (id, rest) = raw.split_at(b);
                let label = rest.trim_matches(|c| "[](){}<>\"/".contains(c)).trim().to_string();
                names.insert(id.trim().to_string(), label.clone());
                label
            }
            _ => names.get(raw).cloned().unwrap_or_else(|| raw.to_string()),
        }
    };
    let mut out = vec![];
    for l in lines {
        if seq {
            if let Some(rest) = l.strip_prefix("participant ").or_else(|| l.strip_prefix("actor ")) {
                if let Some((id, alias)) = rest.split_once(" as ") { names.insert(id.trim().into(), alias.trim().into()); }
                continue;
            }
            let Some((head, msg)) = l.split_once(':') else { continue };
            let Some((a, arrow)) = ["-->>", "->>", "--x", "-x", "--)", "-)", "-->", "->"].iter().find_map(|t| head.find(t).map(|i| (i, *t))) else { continue };
            let (from, to) = (head[..a].trim(), head[a + arrow.len()..].trim().trim_start_matches(['+', '-']));
            let n = |x: &str| names.get(x).cloned().unwrap_or_else(|| x.to_string());
            out.push((n(from), msg.trim().to_string(), n(to)));
        } else {
            // chains like A --> B --> C; labels as -->|text| or -- text -->
            let mut rest = l.to_string();
            let mut prev: Option<String> = None;
            loop {
                let Some((a, arrow)) = ["-.->", "==>", "-->", "---"].iter().filter_map(|t| rest.find(t).map(|i| (i, *t))).min_by_key(|x| x.0) else { break };
                let left = rest[..a].to_string();
                let mut right = rest[a + arrow.len()..].trim_start().to_string();
                let mut label = String::new();
                let from = match (&prev, left.split_once(" -- ")) {
                    (_, Some((f, lab))) => { label = lab.trim().into(); node(f, &mut names) }
                    (Some(p), None) if left.trim().is_empty() => p.clone(),
                    _ => node(&left, &mut names),
                };
                if let Some(r) = right.strip_prefix('|') { if let Some((lab, r2)) = r.split_once('|') { label = lab.trim().into(); right = r2.trim_start().to_string(); } }
                let cut = ["-.->", "==>", "-->", "---", " -- "].iter().filter_map(|t| right.find(t)).min().unwrap_or(right.len());
                let to = node(&right[..cut], &mut names);
                out.push((from, label, to.clone()));
                prev = Some(to);
                rest = right[cut..].to_string();
            }
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Plain text of inlines (for tests and copy-as-text).
pub fn plain(v: &[Inline]) -> String { v.iter().map(|i| i.text.as_str()).collect() }

#[cfg(test)]
mod tests {
    use super::*;
    fn one(s: &str) -> Vec<Inline> { parse_inline(s) }
    #[test]
    fn mermaid_flow_and_sequence_edges_and_image_chip() {
        let f = mermaid_edges("graph TD\n  A[Start] --> B{Ready?}\n  B -->|yes| C(Ship)\n  B -- no --> A\n  C --> D --> E").unwrap();
        assert_eq!(f[0], ("Start".into(), "".into(), "Ready?".into()));
        assert_eq!(f[1], ("Ready?".into(), "yes".into(), "Ship".into()));
        assert_eq!(f[2], ("Ready?".into(), "no".into(), "Start".into()));
        assert_eq!(f.len(), 5);
        let q = mermaid_edges("sequenceDiagram\n participant U as You\n U->>Bot: hello\n Bot-->>U: hi").unwrap();
        assert_eq!(q, vec![("You".into(), "hello".into(), "Bot".into()), ("Bot".into(), "hi".into(), "You".into())]);
        assert!(mermaid_edges("pie\n \"a\": 1").is_none());
        let v = one("see ![chart](https://x.example/c.png) now");
        assert!(v.iter().any(|i| i.text == "Image: chart" && i.link.as_deref() == Some("https://x.example/c.png")));
        assert_eq!(plain(&v), "see Image: chart now");
    }
    fn st(i: &Inline) -> (&str, bool, bool, bool) { (i.text.as_str(), i.bold, i.italic, i.code) }

    #[test]
    fn emphasis_and_code() {
        let v = one("a **bold** and *it* and `x*y` and ~~gone~~");
        assert_eq!(v.iter().map(st).collect::<Vec<_>>(), [("a ", false, false, false), ("bold", true, false, false), (" and ", false, false, false), ("it", false, true, false), (" and ", false, false, false), ("x*y", false, false, true), (" and ", false, false, false), ("gone", false, false, false)]);
        assert!(v[7].strike);
        let n = one("***both***");
        assert!(plain(&n).contains("both"));
    }
    #[test]
    fn math_and_snake_case_stay_literal() {
        assert_eq!(one("2*3*4 = 24"), [Inline { text: "2*3*4 = 24".into(), ..Default::default() }]);
        assert_eq!(plain(&one("use snake_case_names here")), "use snake_case_names here");
        assert_eq!(plain(&one("a * b * c")), "a * b * c");
        assert_eq!(plain(&one("lonely * star and **open")), "lonely * star and **open");
        assert_eq!(plain(&one("\\*not italic\\*")), "*not italic*");
    }
    #[test]
    fn links_only_http_https() {
        let v = one("see [docs](https://example.test/a?b=1) now");
        assert_eq!(v[1].link.as_deref(), Some("https://example.test/a?b=1"));
        assert_eq!(v[1].text, "docs");
        for bad in ["javascript:alert(1)", "JavaScript:alert(1)", "file:///etc/passwd", "data:text/html,x", "ftp://x.test", "https://", "//x.test", "https://a b", "http://x.test/\u{7}"] {
            let v = one(&format!("[click]({bad})"));
            assert!(v.iter().all(|i| i.link.is_none()), "{bad}");
            assert_eq!(plain(&v), "click", "{bad}");
        }
        assert!(safe_url("HTTP://Example.test") && !safe_url(" javascript:x") && !safe_url("https:///x"));
    }
    #[test]
    fn bare_urls_become_links_without_trailing_punctuation() {
        let v = one("go to https://example.test/x. Then (https://a.test/b) ok");
        let links: Vec<_> = v.iter().filter_map(|i| i.link.as_deref()).collect();
        assert_eq!(links, ["https://example.test/x", "https://a.test/b"]);
        assert_eq!(plain(&v), "go to https://example.test/x. Then (https://a.test/b) ok");
    }
    #[test]
    fn blocks_basic() {
        let b = parse("# Title\n\nPara one\nstill one\n\n- a\n- b\n  more\n1. x\n\n> quoted\n\n---\n");
        assert!(matches!(&b[0], Block::Heading(1, t) if plain(t) == "Title"));
        assert!(matches!(&b[1], Block::Para(t) if plain(t) == "Para one\nstill one"));
        let Block::List(items) = &b[2] else { panic!("{b:?}") };
        assert_eq!(items.iter().map(|i| (i.marker.as_str(), plain(&i.text))).collect::<Vec<_>>(), [("•", "a".to_string()), ("•", "b\nmore".to_string()), ("1.", "x".to_string())]);
        assert!(matches!(&b[3], Block::Quote(t) if plain(t) == "quoted"));
        assert_eq!(b[4], Block::Rule);
        assert_eq!(b.len(), 5);
    }
    #[test]
    fn fences_closed_and_unterminated() {
        let b = parse("before\n```rust\nlet a = 1;\n\n# not a heading\n```\nafter");
        assert_eq!(b[1], Block::Code { lang: "rust".into(), text: "let a = 1;\n\n# not a heading".into() });
        assert!(matches!(&b[2], Block::Para(_)));
        // never closed (a stream cut off, or a model that forgot): the rest is code, nothing is lost
        let b = parse("```\nline1\nline2");
        assert_eq!(b, [Block::Code { lang: String::new(), text: "line1\nline2".into() }]);
        // a longer outer fence holds a shorter inner one
        let b = parse("````\n```\ninner\n```\n````");
        assert_eq!(b, [Block::Code { lang: String::new(), text: "```\ninner\n```".into() }]);
        assert_eq!(parse("~~~\nx\n~~~"), [Block::Code { lang: String::new(), text: "x".into() }]);
    }
    #[test]
    fn tables_need_a_separator_row() {
        let b = parse("| A | B |\n|---|:-:|\n| 1 | 2 |\n| 3 |\n\nafter");
        let Block::Table { head, rows } = &b[0] else { panic!("{b:?}") };
        assert_eq!((head.len(), rows.len()), (2, 2));
        assert_eq!((plain(&rows[0][1]), rows[1][1].is_empty()), ("2".to_string(), true)); // short row padded
        assert!(matches!(b[1], Block::Para(_)));
        // no separator: plain text, not a table
        let b = parse("| A | B |\n| 1 | 2 |");
        assert!(matches!(&b[0], Block::Para(t) if plain(t) == "| A | B |\n| 1 | 2 |"));
        assert_eq!(parse("a | b\nc | d").len(), 1);
    }
    #[test]
    fn thai_and_odd_input_pass_through() {
        let t = "สวัสดีครับ **ตัวหนา** ที่นี่น้ำปั้น";
        let v = one(t);
        assert_eq!(plain(&v), "สวัสดีครับ ตัวหนา ที่นี่น้ำปั้น");
        assert!(v.iter().any(|i| i.bold && i.text == "ตัวหนา"));
        assert!(parse("").is_empty() && parse("\n\n  \n").is_empty());
        let _ = parse(&"*".repeat(500)); // no hang / panic on pathological runs
        let _ = parse(&"[".repeat(300));
        let _ = parse(&"`".repeat(301));
        let _ = parse("#");
        let _ = parse("- ");
        let _ = parse("1.");
        let _ = parse("| |\n|-|");
        assert_eq!(parse("a\n- b"), [Block::Para(vec![Inline { text: "a".into(), ..Default::default() }]), Block::List(vec![Item { depth: 0, marker: "•".into(), text: vec![Inline { text: "b".into(), ..Default::default() }] }])]);
    }
    #[test]
    fn heading_levels_and_rule_vs_list() {
        assert!(matches!(&parse("### Three ###")[0], Block::Heading(3, t) if plain(t) == "Three"));
        assert!(matches!(&parse("####### seven")[0], Block::Para(_)));
        assert!(matches!(&parse("#hashtag")[0], Block::Para(_)));
        assert_eq!(parse("* * *"), [Block::Rule]);
        assert!(matches!(&parse("- one")[0], Block::List(_)));
    }
}
