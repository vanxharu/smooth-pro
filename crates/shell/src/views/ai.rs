//! Provider avatars, the quota panel and the small meters shared with its settings.
use super::bar::{load_color, load_track, percent, utc};
use crate::antigravity::Error;
use crate::install::Claude;
use crate::state::{Act, Check, IconRef, Page, State, What};
use crate::ui::{g, letter, Kind, Ui};
use smooth_core::color::{rgb, Color};
use smooth_core::config::{AvatarShape, Count, LimitLayout, OpenAiStyle, Seat};
use smooth_core::date::{span, DAY};
use smooth_core::i18n::{plural, tr};
use smooth_core::usage::{seats, Brand, Gap, Plan, Window};
use smooth_core::{rect, Rect};

const GAP: f32 = 9.0;
const LINE: f32 = 20.0;

// The same mark, background and proportions as Lobe Icons' OpenAI, Claude and Antigravity avatars.
pub fn avatar(ui: &Ui, r: Rect, brand: Brand, openai: OpenAiStyle) {
    if !ui.p.sees(r) {
        return;
    }
    let (key, background, scale) = match brand {
        Brand::OpenAi => {
            let colour = match openai {
                OpenAiStyle::Normal => 0x000000,
                OpenAiStyle::Gpt3 => 0x19c37d,
                OpenAiStyle::Gpt4 => 0xab68ff,
                OpenAiStyle::Gpt5 => 0xf86aa4,
                OpenAiStyle::O1 => 0xf9c322,
                OpenAiStyle::Oss => 0x0099ff,
                OpenAiStyle::Platform => 0x0000fe,
            };
            ("logo:openai", rgb(colour), 0.75)
        }
        Brand::Claude => ("logo:claude", rgb(0xd97757), 0.75),
        Brand::Antigravity => ("logo:antigravity", Color::WHITE, 0.70),
    };
    let radius = r.h * if ui.st.cfg.ai.avatar == AvatarShape::Circle { 0.5 } else { 0.24 };
    ui.p.fill(r, radius, background);
    ui.p.stroke(r, radius, 0.8, ui.c.text.alpha(0.15));
    if let Some(bitmap) = ui.st.icon(key) {
        ui.p.image_fit(&bitmap, r.center(r.w * scale, r.h * scale), 1.0);
    }
}

pub fn logo(ui: &Ui, r: Rect, plan: &Plan) {
    if let Some(brand) = plan.brand() {
        avatar(ui, r, brand, ui.st.cfg.ai.openai);
    } else if let Some(app) = ui.st.apps.iter().find(|a| a.name.eq_ignore_ascii_case(&plan.maker)).or_else(|| ui.st.apps.iter().find(|a| a.name.starts_with(&plan.maker))) {
        ui.picture(&IconRef::App(app.id.clone()), r);
    } else {
        letter(ui.p, &ui.c, &plan.maker, r);
    }
}

pub fn window_name(w: &Window) -> String {
    match w.length / DAY {
        _ if !w.label.is_empty() => &w.label,
        _ if w.length == 0 => tr("Limit"),
        0 | 1 => tr("Session"),
        2..=10 => tr("Week"),
        _ => tr("Month"),
    }
    .to_string()
}

pub fn source_error(error: Error) -> &'static str {
    match error {
        Error::Missing => tr("Install the Antigravity CLI (agy) to read quotas"),
        Error::Outdated => tr("Update the Antigravity CLI to 1.4.8 or later"),
        Error::Unavailable => tr("Check your connection and sign in to agy"),
        Error::NoQuota => tr("This account has no percentage quotas in agy"),
    }
}

fn plans(st: &State) -> impl Iterator<Item = &Plan> {
    st.accounts.iter().zip(seats(&st.cfg.ai, &st.accounts)).filter(|x| x.1 != Seat::Hidden).map(|x| x.0)
}

fn trouble(p: &Plan, now: i64) -> Option<String> {
    let soon = p.windows.iter().filter(|w| w.used < 99.5).filter_map(|w| Some((w.runs_out(now)?, w)));
    soon.min_by_key(|s| s.0).map(|(s, w)| format!("{}: {} {}", window_name(w), tr("at this pace runs out in"), span(s)))
}

struct Layout {
    pad: f32,
    head: f32,
    columns: usize,
    row: f32,
}

impl Layout {
    fn new(style: LimitLayout) -> Self {
        match style {
            LimitLayout::Bars => Self { pad: 13.0, head: 36.0, columns: 1, row: 40.0 },
            LimitLayout::Compact => Self { pad: 10.0, head: 28.0, columns: 1, row: 24.0 },
            LimitLayout::Rings => Self { pad: 12.0, head: 34.0, columns: 2, row: 62.0 },
            LimitLayout::Tiles => Self { pad: 10.0, head: 35.0, columns: 2, row: 82.0 },
        }
    }

    fn height(&self, p: &Plan, now: i64) -> f32 {
        let lines = trouble(p, now).is_some() as u8 + (p.spare > 0) as u8;
        self.pad * 2.0 + self.head + p.windows.len().div_ceil(self.columns) as f32 * self.row + lines as f32 * LINE
    }
}

fn content_height(st: &State) -> f32 {
    let layout = Layout::new(st.cfg.ai.layout);
    let now = utc(st);
    let h: f32 = plans(st).map(|p| layout.height(p, now) + GAP).sum();
    (h - GAP).max(0.0)
}

pub fn claude_hint(st: &State) -> Option<&'static str> {
    match st.claude {
        Claude::Waiting(_) if st.claude_check == Check::Busy => Some(tr("Refreshing…")),
        Claude::Waiting(gap) if st.claude_check == Check::Same => Some(match gap {
            Gap::Missing => tr("No numbers yet. Open claude in a terminal, type /usage"),
            Gap::Old => tr("The last numbers are too old. Run /usage again"),
            Gap::OtherAccount => tr("Numbers from another account. Run /usage again"),
        }),
        Claude::Waiting(_) => Some(tr("Run /usage in Claude Code, then refresh")),
        Claude::Repair => Some(tr("Reconnect Claude Code in AI limits settings")),
        _ => None,
    }
}

pub fn height(st: &State) -> f32 {
    let h = content_height(st);
    let warning = if st.antigravity.error.is_some() { 26.0 } else { 0.0 };
    let hint = if claude_hint(st).is_some() { 26.0 } else { 0.0 };
    34.0 + warning + if h == 0.0 { 194.0 } else { h + hint }
}

pub fn panel(ui: &mut Ui, mut a: Rect) {
    let st = ui.st;
    let source = &st.antigravity;
    let mut head = a.cut_top(34.0);
    let gear = head.cut_right(30.0).offset(0.0, -4.0);
    ui.icon_button(gear, g::SETTINGS, tr("Settings"), Act::Open(What::Settings(Page::Ai))).tip = Some(tr("AI limits").into());
    if st.cfg.ai.antigravity || st.claude.linked() {
        let refresh = head.cut_right(34.0).offset(0.0, -4.0);
        if source.busy || st.claude_check == Check::Busy {
            ui.p.icon(g::CLOCK, refresh, 14.0, ui.c.dim);
        } else {
            let (label, act) = if st.claude.linked() { (tr("Refresh AI limits"), Act::RefreshAi) } else { (tr("Refresh Antigravity"), Act::RefreshAntigravity) };
            ui.icon_button(refresh, g::REFRESH, label, act).tip = Some(label.into());
        }
    }
    head.h = 24.0;
    let w = ui.p.measure(tr("AI limits"), 15.0, 600) + 9.0;
    ui.text(tr("AI limits"), head.cut_left(w), 15.0, 600, ui.c.text);
    let what = if source.busy || st.claude_check == Check::Busy {
        tr("Refreshing…")
    } else if st.cfg.ai.count == Count::Left {
        tr("what is left")
    } else {
        tr("what is used")
    };
    ui.text(what, head, 12.5, 400, ui.c.dim);
    if let Some(error) = source.error {
        let mut line = a.cut_top(26.0);
        avatar(ui, line.cut_left(22.0).center(16.0, 16.0), Brand::Antigravity, st.cfg.ai.openai);
        ui.text(source_error(error), line, 12.0, 400, ui.c.warn);
    }
    let total = content_height(st);
    if total == 0.0 {
        let foot = a.cut_bottom(36.0);
        if let Some(hint) = claude_hint(st) {
            ui.empty(a, g::CLOCK, "Claude Code", hint);
        } else if source.busy {
            ui.empty(a, g::CLOCK, "Antigravity", tr("Refreshing…"));
        } else {
            ui.empty(a, g::BOLT, tr("No numbers yet"), tr("Choose where they should come from"));
        }
        ui.button(foot, None, tr("Choose sources"), Kind::Normal, Act::Open(What::Settings(Page::Ai)));
    } else {
        if let Some(hint) = claude_hint(st) {
            let mut line = a.cut_top(26.0);
            avatar(ui, line.cut_left(22.0).center(16.0, 16.0), Brand::Claude, st.cfg.ai.openai);
            ui.text(hint, line, 12.0, 400, ui.c.dim);
        }
        ui.out.body = Some((a, total));
    }
}

pub fn body(ui: &mut Ui) {
    let st = ui.st;
    let now = utc(st);
    let layout = Layout::new(st.cfg.ai.layout);
    let mut a = ui.p.area();
    for p in plans(st) {
        let card = a.cut_top(layout.height(p, now));
        a.cut_top(GAP);
        if !ui.p.sees(card) {
            continue;
        }
        ui.card(card);
        let mut q = card.inset(layout.pad, layout.pad);
        let mut head = q.cut_top(layout.head);
        head.h -= 6.0;
        logo(ui, head.cut_left(head.h), p);
        head.cut_left(9.0);
        if p.seen > 0 && (now - p.seen > 1800 || p.id == "antigravity" && st.antigravity.error.is_some()) {
            let old = tr("Updated {} ago").replace("{}", &span(now - p.seen));
            let width = (ui.p.measure(&old, 11.5, 400) + 7.0).min(head.w * 0.55);
            ui.right(&old, head.cut_right(width), 11.5, 400, ui.c.dim);
        }
        let w = ui.p.measure(&p.name, 14.0, 600) + 7.0;
        ui.text(&p.name, head.cut_left(w), 14.0, 600, ui.c.text);
        if p.name != p.maker && head.w > 24.0 {
            ui.text(&p.maker, head, 12.0, 400, ui.c.dim);
        }
        for row in p.windows.chunks(layout.columns) {
            let cells = q.cut_top(layout.row).columns(row.len(), 8.0);
            for (window, cell) in row.iter().zip(cells) {
                draw_window(ui, cell, window, now);
            }
        }
        if let Some(t) = trouble(p, now) {
            ui.text(&t, q.cut_top(LINE), 12.0, 400, ui.c.warn);
        }
        if p.spare > 0 {
            let s = plural(p.spare as u64, "reset left to use", "resets left to use", ["reset do wykorzystania", "resety do wykorzystania", "resetów do wykorzystania"]);
            ui.text(&s, q.cut_top(LINE), 12.0, 400, ui.c.dim);
        }
    }
}

fn reset_time(w: &Window, now: i64, full: bool) -> String {
    let left = w.resets_at - now;
    match left {
        _ if w.resets_at == 0 => String::new(),
        1.. if full => format!("{} {}", tr("resets in"), span(left)),
        1.. => format!("↻ {}", span(left)),
        _ => tr("just reset").into(),
    }
}

fn draw_window(ui: &Ui, mut r: Rect, window: &Window, now: i64) {
    let (cfg, c) = (&ui.st.cfg.ai, ui.c);
    let w = window.current(now);
    let v = (w.used / 100.0).clamp(0.0, 1.0);
    let shown = cfg.shown(v);
    let value = percent(shown);
    let label = window_name(&w);
    let when = reset_time(&w, now, cfg.layout == LimitLayout::Bars);
    let colour = load_color(&c, v);
    let ink = if v > 0.8 { colour } else { c.text };
    let track = load_track(&c, v);
    match cfg.layout {
        LimitLayout::Bars => {
            let mut line = r.cut_top(21.0);
            ui.right(&value, line.cut_right(46.0), 13.0, 600, ink);
            let reset = (ui.p.measure(&when, 12.0, 400) + 8.0).min(line.w * 0.53);
            ui.right(&when, line.cut_right(reset), 12.0, 400, c.dim);
            ui.text(&label, line, 13.0, 500, c.text);
            let bar = rect(r.x, r.y + 4.0, r.w, 6.0);
            meter(ui, bar, shown, colour, track);
            if let Some(gone) = w.gone(now) {
                let x = bar.x + bar.w * cfg.shown(gone);
                ui.p.fill(rect(x.clamp(bar.x + 1.0, bar.right() - 3.0), bar.y - 2.0, 2.0, 10.0), 1.0, c.text.alpha(0.55));
            }
        }
        LimitLayout::Rings => {
            let dial = r.cut_left(52.0);
            ui.p.ring(dial.cx(), dial.cy(), 23.0, 4.0, shown, colour, track);
            ui.center(&value, dial, 12.0, 600, ink);
            r.cut_left(8.0);
            let mut text = r.center(r.w, if when.is_empty() { 20.0 } else { 39.0 });
            ui.text(&label, text.cut_top(20.0), 12.0, 600, c.text);
            ui.text(&when, text, 11.5, 400, c.dim);
        }
        LimitLayout::Tiles => {
            let tile = r.inset(0.0, 3.0);
            ui.p.fill(tile, 11.0, c.well);
            let mut area = tile.inset(11.0, 8.0);
            ui.text(&label, area.cut_top(18.0), 12.0, 500, c.dim);
            let mut line = area.cut_top(31.0);
            ui.text(&value, line.cut_left(56.0), 19.0, 600, ink);
            ui.right(&when, line, 11.5, 400, c.dim);
            blocks(ui, area.cut_bottom(5.0), shown, colour, track);
        }
        LimitLayout::Compact => {
            ui.right(&value, r.cut_right(46.0), 12.5, 600, ink);
            let progress = r.cut_right(78.0);
            meter(ui, progress.center(progress.w, 4.0), shown, colour, track);
            r.cut_right(12.0);
            ui.right(&when, r.cut_right(92.0), 11.5, 400, c.dim);
            ui.text(&label, r, 12.5, 400, c.text);
        }
    }
}

pub fn meter(ui: &Ui, r: Rect, value: f32, colour: Color, track: Color) {
    ui.p.fill(r, r.h / 2.0, track);
    if value > 0.0 {
        let fill = rect(r.x, r.y, (r.w * value).max(1.0), r.h);
        ui.p.fill(fill, fill.h.min(fill.w) / 2.0, colour);
    }
}

pub fn blocks(ui: &Ui, r: Rect, value: f32, colour: Color, track: Color) {
    let count = if r.w < 90.0 { 8 } else { 16 };
    for (i, block) in r.columns(count, 2.0).into_iter().enumerate() {
        meter(ui, block, (value * count as f32 - i as f32).clamp(0.0, 1.0), colour, track);
    }
}
