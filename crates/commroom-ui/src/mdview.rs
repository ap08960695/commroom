//! Draws parsed Markdown (`markdown.rs`) with egui. Returns toast texts; the caller shows them.
use crate::fonts::bold_family;
use crate::markdown::{safe_url, Block, Inline};
use crate::theme::{self, mix, Palette, R_SM, S1, S2, S3};
use eframe::egui::{self, text::{LayoutJob, TextFormat}, vec2, Align, Color32, FontId, Label, Margin, Rect, Rounding, Sense, Stroke, WidgetText};
use std::ops::Range;

pub struct Style<'a> { pub p: &'a Palette, pub bold_font: bool, pub size: f32, pub color: Color32 }

fn head_scale(level: u8) -> f32 { [1.45, 1.3, 1.15, 1.05, 1.0, 1.0][(level as usize - 1).min(5)] }

/// One paragraph worth of inlines -> a layout job plus the char ranges that are links.
pub fn build(spans: &[Inline], s: &Style, size: f32, bold_all: bool, width: f32) -> (LayoutJob, Vec<(Range<usize>, String)>) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width.max(1.0);
    let mut links = vec![];
    let mut at = 0usize;
    for i in spans {
        let bold = i.bold || bold_all;
        let font = if i.code { FontId::monospace(size * 0.92) } else if bold && s.bold_font { FontId::new(size, bold_family()) } else { FontId::proportional(size) };
        let color = if i.link.is_some() { s.p.accent } else if bold && !s.bold_font && !i.code { mix(s.color, s.p.accent, 0.4) } else { s.color };
        let fmt = TextFormat {
            font_id: font, color, italics: i.italic, line_height: Some(size * 1.5), // roomy rows keep stacked Thai marks apart
            background: if i.code { mix(s.p.card, s.p.text, 0.1) } else { Color32::TRANSPARENT },
            strikethrough: if i.strike { Stroke::new(1.0, color) } else { Stroke::NONE },
            underline: if i.link.is_some() { Stroke::new(1.0, color) } else { Stroke::NONE },
            ..Default::default()
        };
        let n = i.text.chars().count();
        if let Some(u) = &i.link { links.push((at..at + n, u.clone())); }
        at += n;
        job.append(&i.text, 0.0, fmt);
    }
    (job, links)
}

fn para(ui: &mut egui::Ui, spans: &[Inline], s: &Style, size: f32, bold_all: bool, out: &mut Vec<String>) {
    let (job, links) = build(spans, s, size, bold_all, ui.available_width());
    let g = ui.fonts(|f| f.layout_job(job));
    let r = ui.add(Label::new(WidgetText::Galley(g.clone())).selectable(true));
    if links.is_empty() { return; }
    if let Some(pos) = r.hover_pos() {
        let idx = g.cursor_from_pos(pos - r.rect.min).ccursor.index;
        if let Some((_, url)) = links.iter().find(|(rg, _)| rg.contains(&idx)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if r.clicked() && safe_url(url) { // checked again here: this is the only place that opens a link
                if let Err(e) = crate::core_backend::open_browser(url) { out.push(e); }
            }
            r.on_hover_text(url.as_str()); // the real target is always visible before a click
        }
    }
}

fn copy_button(ui: &mut egui::Ui, text: &str, s: &Style, out: &mut Vec<String>) {
    let id = ui.id().with(("copy", text.len()));
    let t = ui.input(|i| i.time);
    let at: Option<f64> = ui.data(|d| d.get_temp(id));
    let done = at.is_some_and(|a| t - a < 1.5);
    if done { ui.ctx().request_repaint_after(std::time::Duration::from_millis(1600)); }
    let r = crate::icons::button_sized(ui, if done { crate::icons::Icon::Check } else { crate::icons::Icon::Copy }, "Copy code", false, s.p, 0.0, 24.0);
    if r.clicked() { ui.ctx().copy_text(text.to_string()); ui.data_mut(|d| d.insert_temp(id, t)); out.push("Copied".into()); }
}

/// A22: Mermaid flowchart / sequence as rows of "box —label→ box"; other diagram kinds stay a code block labelled "diagram".
fn diagram(ui: &mut egui::Ui, w: f32, edges: &[(String, String, String)], s: &Style) {
    let p = s.p;
    let font = FontId::proportional(s.size * 0.92);
    let small = FontId::proportional(theme::T_SMALL);
    for (a, label, b) in edges.iter().take(60) {
        let ga = ui.fonts(|f| f.layout(a.clone(), font.clone(), p.text, w * 0.38));
        let gb = ui.fonts(|f| f.layout(b.clone(), font.clone(), p.text, w * 0.38));
        let gl = ui.fonts(|f| f.layout(label.clone(), small.clone(), p.dim, w * 0.2));
        let h = ga.size().y.max(gb.size().y) + 2.0 * S1 + 2.0;
        let (rect, _) = ui.allocate_exact_size(vec2(w.min(ga.size().x + gb.size().x + gl.size().x.max(40.0) + 6.0 * S2), h), Sense::hover());
        let pt = ui.painter();
        let ra = Rect::from_min_size(rect.min, vec2(ga.size().x + 2.0 * S2, h));
        let rb = Rect::from_min_size(egui::pos2(rect.right() - gb.size().x - 2.0 * S2, rect.top()), vec2(gb.size().x + 2.0 * S2, h));
        for (r, g) in [(ra, ga), (rb, gb)] {
            pt.rect(r, R_SM, mix(p.card, p.accent, 0.12), Stroke::new(1.0, p.border));
            pt.galley(egui::pos2(r.left() + S2, r.center().y - g.size().y / 2.0), g, p.text);
        }
        let (x0, x1, y) = (ra.right() + 2.0, rb.left() - 2.0, rect.center().y);
        pt.line_segment([egui::pos2(x0, y), egui::pos2(x1, y)], Stroke::new(1.0, p.dim));
        pt.line_segment([egui::pos2(x1, y), egui::pos2(x1 - 6.0, y - 4.0)], Stroke::new(1.0, p.dim));
        pt.line_segment([egui::pos2(x1, y), egui::pos2(x1 - 6.0, y + 4.0)], Stroke::new(1.0, p.dim));
        pt.galley(egui::pos2((x0 + x1 - gl.size().x) / 2.0, y - gl.size().y - 1.0), gl, p.dim);
    }
}

fn code_block(ui: &mut egui::Ui, w: f32, lang: &str, text: &str, s: &Style, out: &mut Vec<String>) {
    let p = s.p;
    let mermaid = lang.eq_ignore_ascii_case("mermaid");
    let edges = if mermaid { crate::markdown::mermaid_edges(text) } else { None };
    egui::Frame::none().fill(mix(p.card, p.bg, 0.5)).stroke(Stroke::new(1.0, p.border)).rounding(Rounding::same(R_SM + 2.0)).inner_margin(Margin::same(S2)).show(ui, |ui| {
        ui.set_width((w - 2.0 * S2 - 2.0).max(40.0));
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(if mermaid { "diagram" } else if lang.is_empty() { "code" } else { lang }).size(theme::T_SMALL).color(p.dim));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| copy_button(ui, text, s, out));
        });
        match &edges {
            Some(e) => diagram(ui, (w - 2.0 * S2 - 2.0).max(40.0), e, s),
            None => { ui.add(Label::new(egui::RichText::new(text).monospace().size(s.size * 0.92).color(p.text)).selectable(true)); }
        }
    });
}

type Cells = Vec<Vec<Inline>>;

/// Simple grid: column widths from the text (wrapped when the table is wider than `w`), header row bold. Cells are plain painted text.
fn table(ui: &mut egui::Ui, w: f32, head: &Cells, rows: &[Cells], s: &Style) {
    let p = s.p;
    let (padx, pady) = (S2, S1 + 1.0);
    let lay = |ui: &egui::Ui, cell: &[Inline], bold: bool, width: f32| {
        let (job, _) = build(cell, s, s.size, bold, width);
        ui.fonts(|f| f.layout_job(job))
    };
    let cols = head.len().max(1);
    let all: Vec<(&Cells, bool)> = std::iter::once((head, true)).chain(rows.iter().map(|r| (r, false))).collect();
    let mut nat = vec![0.0f32; cols];
    for (r, b) in &all { for (i, c) in r.iter().enumerate().take(cols) { nat[i] = nat[i].max(lay(ui, c, *b, 10_000.0).size().x + 2.0 * padx); } }
    let total: f32 = nat.iter().sum();
    let k = if total > w { w / total } else { 1.0 };
    let cw: Vec<f32> = nat.iter().map(|n| (n * k).max(48.0)).collect();
    let galleys: Vec<Vec<std::sync::Arc<egui::Galley>>> = all.iter().map(|(r, b)| (0..cols).map(|i| lay(ui, r.get(i).map_or(&[][..], |c| c.as_slice()), *b, cw[i] - 2.0 * padx)).collect()).collect();
    let hs: Vec<f32> = galleys.iter().map(|r| r.iter().map(|g| g.size().y).fold(0.0, f32::max) + 2.0 * pady).collect();
    let size = vec2(cw.iter().sum(), hs.iter().sum());
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let pt = ui.painter();
    pt.rect_filled(Rect::from_min_size(rect.min, vec2(size.x, hs[0])), R_SM, mix(p.card, p.text, 0.08));
    let mut y = rect.top();
    for (ri, row) in galleys.into_iter().enumerate() {
        let mut x = rect.left();
        for (ci, g) in row.into_iter().enumerate() {
            pt.galley(egui::pos2(x + padx, y + pady), g, s.color);
            x += cw[ci];
        }
        y += hs[ri];
        if ri + 1 < hs.len() { pt.hline(rect.x_range(), y, Stroke::new(1.0, p.border)); }
    }
    pt.rect_stroke(rect, R_SM, Stroke::new(1.0, p.border));
}

pub fn render(ui: &mut egui::Ui, blocks: &[Block], s: &Style) -> Vec<String> {
    let mut out = vec![];
    let p = s.p;
    let w = ui.available_width(); // nested layouts get explicit widths from here: egui's own "remaining width" is unreliable in them
    ui.spacing_mut().item_spacing.y = S2;
    for b in blocks {
        match b {
            Block::Heading(l, t) => para(ui, t, s, s.size * head_scale(*l), true, &mut out),
            Block::Para(t) => para(ui, t, s, s.size, false, &mut out),
            Block::Code { lang, text } => code_block(ui, w, lang, text, s, &mut out),
            Block::List(items) => {
                ui.spacing_mut().item_spacing.y = S1;
                for it in items {
                    let indent = it.depth.min(6) as f32 * 16.0 + 2.0;
                    let iw = (w - indent - 18.0 - S1).max(40.0);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = S1;
                        ui.add_space(indent);
                        ui.add_sized([18.0, s.size * 1.5], Label::new(egui::RichText::new(&it.marker).color(p.dim).size(s.size)));
                        ui.vertical(|ui| { ui.set_width(iw); para(ui, &it.text, s, s.size, false, &mut out) });
                    });
                }
            }
            Block::Quote(t) => {
                let r = egui::Frame::none().inner_margin(Margin { left: S3, ..Default::default() }).show(ui, |ui| {
                    ui.set_width((w - S3).max(40.0));
                    let q = Style { color: p.dim, ..Style { p: s.p, bold_font: s.bold_font, size: s.size, color: s.color } };
                    para(ui, t, &q, s.size, false, &mut out);
                });
                ui.painter().line_segment([r.response.rect.left_top() + egui::vec2(1.0, 1.0), r.response.rect.left_bottom() + egui::vec2(1.0, -1.0)], Stroke::new(3.0, p.border));
            }
            Block::Rule => { let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), Sense::hover()); ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, p.border)); }
            Block::Table { head, rows } => table(ui, w, head, rows, s),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{parse, parse_inline};
    #[test]
    fn link_ranges_point_at_link_text_in_chars() {
        let spans = parse_inline("ที่นี่ [docs](https://a.test/x) and **b**");
        let p = &theme::DARK;
        let s = Style { p, bold_font: false, size: 14.0, color: p.text };
        let (job, links) = build(&spans, &s, 14.0, false, 300.0);
        assert_eq!(links.len(), 1);
        let chars: Vec<char> = job.text.chars().collect();
        assert_eq!(chars[links[0].0.clone()].iter().collect::<String>(), "docs"); // char index, not bytes
        assert_eq!(links[0].1, "https://a.test/x");
    }
    #[test]
    fn every_block_kind_lays_out() {
        let md = "# H\n\npara **b** *i* `c` [l](https://a.test)\n\n- a\n  - b\n1. n\n\n> q\n\n---\n\n```rs\nlet x = 1;\n```\n\n| A | B |\n|--|--|\n| 1 | 2 |\n\n```mermaid\ngraph LR\nA[Ask] -->|go| B[Bot]\n```\n\n```mermaid\npie\n```\n";
        let blocks = parse(md);
        let ctx = egui::Context::default();
        {
            let out = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let p = &theme::LIGHT;
                    let s = Style { p, bold_font: false, size: 14.0, color: p.text };
                    assert!(render(ui, &blocks, &s).is_empty());
                });
            });
            assert!(!out.shapes.is_empty());
        }
    }
}
