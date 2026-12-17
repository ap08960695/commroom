//! G1 Usage page: `/api/analytics/usage?days=N` totals, per model, per day. Reference page for the pattern.
use super::{w, Cx, Page, Req};
use crate::icons::Icon;
use eframe::egui::{self, RichText};

pub struct Usage { days: u32 }

impl Default for Usage { fn default() -> Self { Usage { days: 30 } } }

fn tokens(x: f64) -> String {
    if x >= 1e6 { format!("{:.1}M", x / 1e6) } else if x >= 1e3 { format!("{:.1}k", x / 1e3) } else { format!("{x:.0}") }
}

impl Page for Usage {
    fn title(&self) -> &'static str { "Usage" }
    fn icon(&self) -> Icon { Icon::Chart }
    fn demo(&self) -> Vec<(String, serde_json::Value)> {
        let v = serde_json::json!({"totals": {"total_input": 120400, "total_output": 48100, "total_cache_read": 2300000, "total_api_calls": 412, "total_sessions": 37, "total_estimated_cost": 18.42},
            "by_model": [{"model": "claude-sonnet-5-5", "input_tokens": 90000, "output_tokens": 40000, "estimated_cost": 14.1}, {"model": "claude-haiku-5-5", "input_tokens": 30400, "output_tokens": 8100, "estimated_cost": 4.32}]});
        [7, 30, 90].iter().map(|d| (format!("/api/analytics/usage?days={d}"), v.clone())).collect()
    }
    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let key = format!("usage:{}", self.days);
        if w::header(ui, "Usage", cx.p, cx.t) { cx.gw.forget("usage:*"); }
        ui.horizontal(|ui| for d in [7, 30, 90] {
            if ui.selectable_label(self.days == d, format!("{d} days")).clicked() { self.days = d; }
        });
        let days = self.days;
        let r = cx.gw.load(&key, || Req::get(format!("/api/analytics/usage?days={days}")));
        let Some(v) = w::loaded(ui, &r, cx.p, cx.t) else { return };
        let t = &v["totals"];
        egui::Grid::new("usage_totals").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            for (label, k) in [("Input", "total_input"), ("Output", "total_output"), ("Cache read", "total_cache_read"), ("API calls", "total_api_calls"), ("Sessions", "total_sessions")] {
                ui.label(RichText::new(label).color(cx.p.dim)); ui.label(tokens(w::n(t, &[k]).unwrap_or(0.0))); ui.end_row();
            }
            ui.label(RichText::new("Estimated cost").color(cx.p.dim)); ui.label(format!("${:.2}", w::n(t, &["total_estimated_cost"]).unwrap_or(0.0))); ui.end_row();
        });
        ui.add_space(crate::theme::S3);
        ui.label(RichText::new("By model").strong());
        egui::Grid::new("usage_models").striped(true).num_columns(4).show(ui, |ui| {
            for m in w::arr(v, "by_model") {
                ui.label(w::s(m, &["model"]));
                ui.label(format!("in {}", tokens(w::n(m, &["input_tokens"]).unwrap_or(0.0))));
                ui.label(format!("out {}", tokens(w::n(m, &["output_tokens"]).unwrap_or(0.0))));
                ui.label(format!("${:.2}", w::n(m, &["estimated_cost"]).unwrap_or(0.0)));
                ui.end_row();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_token_counts() {
        assert_eq!(super::tokens(950.0), "950");
        assert_eq!(super::tokens(158540.0), "158.5k");
        assert_eq!(super::tokens(2_500_000.0), "2.5M");
    }
}
