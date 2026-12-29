//! Appearance and sources for the AI limits tile.
use super::*;
use crate::install::Claude;
use crate::views::ai::{avatar, blocks, claude_hint, meter, source_error};
use crate::views::bar::{limit, load_color, percent, utc};
use smooth_core::date::span;
use smooth_core::i18n::plural;
use smooth_core::usage::seats;

pub(super) fn rows(l: &mut List) {
    let st = l.ui.st;
    let cfg = &st.cfg;
    l.section(tr("Panel layout"));
    let panels = [(tr("Bars"), LimitLayout::Bars), (tr("Rings"), LimitLayout::Rings), (tr("Tiles"), LimitLayout::Tiles), (tr("Compact"), LimitLayout::Compact)];
    let cells = l.a.cut_top(92.0).inset(0.0, 3.0).columns(panels.len(), 8.0);
    if !l.dry {
        for ((label, layout), cell) in panels.into_iter().zip(cells) {
            let act = Act::Set(Rc::new(move |c| c.ai.layout = layout));
            let r = choice(l.ui, cell, tr("Panel layout"), label, layout == cfg.ai.layout, act);
            panel_sample(l.ui, r, layout);
        }
    }
    l.pick(tr("Logo shape"), "", picks!(cfg.ai.avatar, ai.avatar; tr("Circle") => AvatarShape::Circle, tr("Square") => AvatarShape::Square));
    colours(l);
    l.section(tr("On the bar"));
    let styles = [(tr("Rings"), Detail::Rings), (tr("Logos"), Detail::Logos), (tr("Logo + %"), Detail::Numbers), (tr("Name + %"), Detail::Names)];
    let cells = l.a.cut_top(78.0).inset(0.0, 3.0).columns(styles.len(), 8.0);
    if !l.dry {
        for ((label, detail), cell) in styles.into_iter().zip(cells) {
            let act = Act::Set(Rc::new(move |c| c.ai.detail = detail));
            let r = choice(l.ui, cell, tr("On the bar"), label, detail == cfg.ai.detail, act);
            bar_sample(l.ui, r, detail);
        }
    }
    l.section(tr("Where the numbers come from"));
    sources(l);
    match st.found.t3 {
        Some(n) => {
            let sub = format!("{} {}", tr("Found:"), plural(n as u64, "account with limits", "accounts with limits", ["konto z limitami", "konta z limitami", "kont z limitami"]));
            l.toggle("T3 Code", &sub, cfg.ai.t3, |c| c.ai.t3 ^= true)
        }
        None => {
            l.row("T3 Code", tr("Not on this PC. It knows the limits of all accounts you use in it"), 0.0);
        }
    }
    if !st.accounts.is_empty() {
        l.section(tr("Accounts"));
        for (p, seat) in st.accounts.iter().zip(seats(&cfg.ai, &st.accounts)) {
            let used = p.on_bar(&cfg.ai, utc(st)).map_or(String::new(), |w| limit(&cfg.ai, w.used));
            let sub = if p.maker == p.name { used } else { format!("{}, {used}", p.maker) };
            let to = |s: Seat| -> Change {
                let id = p.id.clone();
                Rc::new(move |c: &mut Config| {
                    c.ai.accounts.insert(id.clone(), s);
                })
            };
            l.pick_with_logo(&p.name, &sub, &[(tr("On the bar"), Seat::Bar), (tr("In the panel"), Seat::Panel), (tr("Hidden"), Seat::Hidden)].map(|(n, s)| (n, seat == s, to(s))), p.brand());
        }
    }
    l.section(tr("Limit display"));
    l.pick(tr("Numbers and rings show"), "", picks!(cfg.ai.count, ai.count; tr("What is left") => Count::Left, tr("What is used") => Count::Used));
    l.pick(tr("Which limit"), "", picks!(cfg.ai.number, ai.number; tr("The most used") => Number::Fullest, tr("Session") => Number::Session, tr("Week") => Number::Week));
    l.toggle(tr("Show this island"), "", cfg.bar.shows(Island::Ai), |c| c.bar.toggle_widget(Island::Ai));
    if matches!(cfg.ai.detail, Detail::Numbers | Detail::Names) {
        l.toggle(tr("Time until reset"), "", cfg.bar.widgets.reset_time, |c| c.bar.widgets.reset_time ^= true);
    }
    l.toggle(tr("Hide without data"), "", cfg.bar.widgets.hide_ai, |c| c.bar.widgets.hide_ai ^= true);
    l.section(tr("Notifications"));
    l.toggle(tr("Tell me about my limits"), tr("When one is nearly used up, and when it is back"), cfg.ai.warn, |c| c.ai.warn ^= true);
    l.section(tr("Other sources"));
    for (i, s) in cfg.ai.sources.iter().enumerate() {
        let name = if s.starts_with("https://") { short_url(s) } else { smooth_platform::util::file_stem(s) };
        let sub = match st.found.own.get(i) {
            Some(0) => tr("No limits in there").to_string(),
            Some(n) => plural(*n as u64, "account with limits", "accounts with limits", ["konto z limitami", "konta z limitami", "kont z limitami"]),
            None => String::new(),
        };
        let gone = s.clone();
        l.button(&name, &sub, tr("Remove"), Act::Set(Rc::new(move |c| c.ai.sources.retain(|x| *x != gone))));
    }
    l.field(tr("Something else"), tr("A JSON file or an https:// address"), Field::Limits, "C:\\…\\limits.json");
    l.button(tr("Example of such a file"), tr("Any program or script can write one"), tr("Copy"), Act::Copy(EXAMPLE.into()));
}

fn sources(l: &mut List) {
    let st = l.ui.st;
    let cfg = &st.cfg.ai;
    claude(l);
    let agy = &st.antigravity;
    let status = if !cfg.antigravity {
        tr("Check Gemini and Claude & GPT quotas online via agy")
    } else if agy.busy {
        tr("Refreshing…")
    } else if let Some(error) = agy.error {
        source_error(error)
    } else if agy.plan.is_none() {
        tr("Waiting for a quota check")
    } else {
        tr("Connected via agy")
    };
    if let Some(mut row) = l.card("Antigravity", status, if cfg.antigravity { 90.0 } else { 44.0 }, Some(Brand::Antigravity)) {
        let switch = if cfg.antigravity { row.cut_right(74.0) } else { row };
        l.ui.toggle(switch, ROW_PAD, ROW_RADIUS, cfg.antigravity, "Antigravity", Act::Set(Rc::new(|c| c.ai.antigravity ^= true)));
        if let Some(s) = l.ui.out.spots.last_mut() {
            s.detail = status.into();
        }
        if cfg.antigravity {
            let refresh = row.cut_right(36.0).center(36.0, 36.0);
            if agy.busy {
                l.ui.p.icon(g::CLOCK, refresh, 14.0, l.ui.c.dim);
            } else {
                l.ui.icon_button(refresh, g::REFRESH, tr("Refresh Antigravity"), Act::RefreshAntigravity).tip = Some(tr("Refresh Antigravity").into());
            }
        }
    }
    if agy.error.is_some() {
        l.button("Antigravity CLI", tr("Check quotas with /usage in agy"), tr("Open guide"), Act::Url("https://antigravity.google/docs/cli/commands/usage/".into()));
    }
    if let Some(plan) = st.accounts.iter().find(|p| p.id == "antigravity") {
        let groups = plan.model_groups();
        if groups.len() > 1 {
            let selected = cfg.antigravity_group.as_str();
            let mut choices = vec![(tr("Automatic"), !groups.contains(&selected), Rc::new(|c: &mut Config| c.ai.antigravity_group.clear()) as Change)];
            for group in groups {
                let name = group.to_owned();
                choices.push((group, group == selected, Rc::new(move |c| c.ai.antigravity_group.clone_from(&name))));
            }
            l.pick(tr("Antigravity on Taskbar"), tr("Automatic shows the tightest limit"), &choices);
        }
    }
    if let Some(row) = l.card("Codex", tr("Reads what it writes down on this PC"), 44.0, Some(Brand::OpenAi)) {
        l.ui.toggle(row, ROW_PAD, ROW_RADIUS, cfg.codex, "Codex", Act::Set(Rc::new(|c| c.ai.codex ^= true)));
    }
}

fn claude(l: &mut List) {
    let st = l.ui.st;
    let (sub, label, action) = match &st.claude {
        Claude::Disconnected => (tr("Read local limits from the status line and /usage").to_owned(), tr("Connect"), Act::ClaudeSetup),
        Claude::Repair => (tr("Check the Claude Code status line connection").to_owned(), tr("Reconnect"), Act::ClaudeSetup),
        Claude::Waiting(_) => (claude_hint(st).unwrap_or_default().to_owned(), tr("Refresh"), Act::RefreshClaude),
        Claude::StatusLine(p) | Claude::Cached(p) => {
            let source = if matches!(st.claude, Claude::Cached(_)) { "/usage" } else { tr("Status line") };
            let age = utc(st) - p.seen;
            let when = if age < 60 { tr("Just updated").to_string() } else { tr("Updated {} ago").replace("{}", &span(age)) };
            let source = if st.claude_check == Check::Same { tr("Nothing newer") } else { source };
            (format!("{source} · {when}"), tr("Refresh"), Act::RefreshClaude)
        }
    };
    let busy = st.claude_check == Check::Busy;
    let (label, action) = if busy { (tr("Refreshing…"), Act::None) } else { (label, action) };
    let width = l.ui.p.measure(label, 13.0, 600) + 32.0;
    let windows = st.claude.plan().map_or(&[][..], |p| p.windows.as_slice());
    let meter_width = if l.a.w >= width + 430.0 { 104.0 } else { 0.0 };
    let controls = width + meter_width * windows.len() as f32;
    let Some(mut row) = l.card("Claude Code", &sub, controls, Some(Brand::Claude)) else { return };
    let button = row.cut_right(width + ROW_PAD * 2.0).center(width, 32.0);
    let mut meters = row.cut_right(meter_width * windows.len() as f32);
    let mut detail = format!("Claude Code, {sub}");
    for window in windows {
        let period = if window.length < 86400 { "5h" } else { "7d" };
        let used = window.current(utc(st)).used / 100.0;
        let shown = st.cfg.ai.shown(used);
        let format = if st.cfg.ai.count == Count::Left { tr("{} left") } else { tr("{} used") };
        let value = format.replace("{}", &percent(shown));
        detail.push_str(&format!(", {period} {value}"));
        if meter_width > 0.0 {
            let mut area = meters.cut_left(meter_width).center(meter_width - 14.0, 26.0);
            let mut line = area.cut_top(18.0);
            l.ui.text(period, line.cut_left(20.0), 11.5, 500, l.ui.c.dim);
            l.ui.right(&value, line, 11.5, 600, l.ui.c.text);
            meter(l.ui, area.cut_bottom(4.0), shown, load_color(&l.ui.c, used), l.ui.c.track);
        }
    }
    l.ui.button(button, None, label, Kind::Normal, action).detail = detail;
}

fn colours(l: &mut List) {
    let current = l.ui.st.cfg.ai.openai;
    let name = |style| match style {
        OpenAiStyle::Normal => tr("Default"),
        OpenAiStyle::Gpt3 => "GPT-3",
        OpenAiStyle::Gpt4 => "GPT-4",
        OpenAiStyle::Gpt5 => "GPT-5",
        OpenAiStyle::O1 => "o1",
        OpenAiStyle::Oss => "OSS",
        OpenAiStyle::Platform => "Platform",
    };
    let width = (l.a.w * 0.57).min(330.0);
    let Some(mut row) = l.row(tr("OpenAI colour"), name(current), width) else { return };
    let styles = OpenAiStyle::ALL;
    for (&style, cell) in styles.iter().zip(row.cut_right(width).columns(styles.len(), 2.0)) {
        let size = cell.w.min(40.0);
        let hit = cell.center(size, size);
        let selected = style == current;
        let image = hit.inset(5.0, 5.0);
        avatar(l.ui, image, Brand::OpenAi, style);
        if selected {
            let radius = if l.ui.st.cfg.ai.avatar == AvatarShape::Circle { size * 0.5 } else { size * 0.26 };
            l.ui.p.stroke(hit.inset(1.0, 1.0), radius, 2.0, l.ui.c.accent);
        }
        let act = Act::Set(Rc::new(move |c| c.ai.openai = style));
        let spot = l.ui.spot(hit, name(style), 12.0, act);
        spot.role = Role::Radio(selected);
        spot.detail = tr("OpenAI colour").into();
        spot.tip = Some(name(style).into());
    }
}

fn choice(ui: &mut Ui, r: Rect, group: &str, label: &str, selected: bool, act: Act) -> Rect {
    let c = ui.c;
    ui.p.fill(r, ROW_RADIUS, if selected { c.accent.alpha(0.13) } else { c.card });
    if selected {
        ui.p.stroke(r.inset(0.8, 0.8), ROW_RADIUS, 1.6, c.accent);
    }
    let mut q = r.inset(8.0, 6.0);
    ui.center(label, q.cut_bottom(22.0), 12.5, if selected { 600 } else { 400 }, if selected { c.text } else { c.dim });
    let spot = ui.spot(r, label, ROW_RADIUS, act);
    spot.role = Role::Radio(selected);
    spot.detail = group.into();
    q
}

fn panel_sample(ui: &Ui, r: Rect, layout: LimitLayout) {
    let c = ui.c;
    let mut sample = r.center(r.w.min(94.0), 36.0);
    match layout {
        LimitLayout::Bars | LimitLayout::Compact => {
            let rows = if layout == LimitLayout::Bars { 2 } else { 3 };
            let height = sample.h / rows as f32;
            for v in [0.78, 0.45, 0.62].into_iter().take(rows) {
                let mut row = sample.cut_top(height);
                if layout == LimitLayout::Compact {
                    let label = row.cut_left(row.w * 0.35);
                    ui.p.fill(label.center(label.w - 6.0, 3.0), 1.5, c.dim);
                    meter(ui, row.center(row.w, 3.0), v, c.accent, c.track);
                } else {
                    meter(ui, row.center(row.w, 6.0), v, c.accent, c.track);
                }
            }
        }
        LimitLayout::Rings | LimitLayout::Tiles => {
            for (r, v) in sample.columns(2, 6.0).into_iter().zip([0.78, 0.45]) {
                if layout == LimitLayout::Rings {
                    ui.p.ring(r.cx(), r.cy(), 14.0, 3.0, v, c.accent, c.track);
                } else {
                    ui.p.fill(r, 7.0, c.well);
                    let mut inner = r.inset(5.0, 5.0);
                    ui.center(&crate::views::bar::percent(v), inner.cut_top(18.0), 11.0, 600, c.text);
                    blocks(ui, inner.cut_bottom(4.0), v, c.accent, c.track);
                }
            }
        }
    }
}

fn bar_sample(ui: &Ui, r: Rect, detail: Detail) {
    let (c, style) = (ui.c, ui.st.cfg.ai.openai);
    match detail {
        Detail::Rings => {
            for (radius, v) in [(12.0, 0.78), (8.0, 0.45), (4.0, 0.62)] {
                ui.p.ring(r.cx(), r.cy(), radius, 2.5, v, c.dim, c.track);
            }
        }
        Detail::Logos => {
            let sample = r.center(90.0, 28.0);
            for ((cell, brand), v) in sample.columns(3, 4.0).into_iter().zip([Brand::OpenAi, Brand::Claude, Brand::Antigravity]).zip([0.78, 0.45, 0.62]) {
                ui.p.ring(cell.cx(), cell.cy(), 12.0, 2.0, v, c.accent, c.track);
                avatar(ui, cell.center(18.0, 18.0), brand, style);
            }
        }
        Detail::Numbers | Detail::Names => {
            let label = if detail == Detail::Names { "Codex  78%" } else { "78%" };
            let mut sample = r.center(ui.p.measure(label, 12.5, 600) + 27.0, 28.0);
            avatar(ui, sample.cut_left(21.0).center(21.0, 21.0), Brand::OpenAi, style);
            ui.right(label, sample, 12.5, 600, c.text);
        }
    }
}
