//! Quotas from local files, custom data sources and the optional Antigravity CLI.
use crate::config::{Ai, Number, Seat};
use crate::date::{Date, DAY};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// What is limited, when it is not simply everything: a model, a feature.
    pub label: String,
    /// Per cent.
    pub used: f32,
    /// Unix seconds; 0 when nobody said.
    pub resets_at: i64,
    pub length: i64,
}

/// One account somewhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Stays the same from one reading to the next, whoever did the reading.
    pub id: String,
    pub name: String,
    /// Whose service it is; may be the same as the name.
    pub maker: String,
    pub windows: Vec<Window>,
    /// When the numbers were written, Unix seconds.
    pub seen: i64,
    /// How often a limit can still be reset by hand.
    pub spare: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brand {
    OpenAi,
    Claude,
    Antigravity,
}

/// Something worth telling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    NearlyOut,
    Fresh,
}
const NEARLY: f32 = 90.0;

/// What happened between two readings of the same limit, in per cent.
pub fn turn(was: f32, is: f32) -> Option<Turn> {
    match (was >= NEARLY, is >= NEARLY) {
        (false, true) => Some(Turn::NearlyOut),
        (true, false) if is < was / 2.0 => Some(Turn::Fresh),
        _ => None,
    }
}

impl Window {
    fn used_at(&self, now: i64) -> f32 {
        if self.resets_at > 0 && now >= self.resets_at {
            0.0
        } else {
            self.used
        }
    }
    /// The window as of `now`: after its reset nothing is used.
    pub fn current(&self, now: i64) -> Window {
        Window { used: self.used_at(now), ..self.clone() }
    }
    /// Antigravity labels consist of the CLI group followed by its time window.
    fn model_group(&self) -> Option<&str> {
        self.label.rsplit_once(" · ").map(|(name, _)| name)
    }
    /// How much of its time has gone by, 0–1.
    pub fn gone(&self, now: i64) -> Option<f32> {
        let left = self.resets_at - now;
        (self.length > 0 && left > 0 && left <= self.length).then_some(1.0 - left as f32 / self.length as f32)
    }
    /// In how many seconds it will be used up, if things go on like this and that is before the reset.
    pub fn runs_out(&self, now: i64) -> Option<i64> {
        let left = self.resets_at - now;
        let gone = self.length - left;
        // The first moments of a window say little about the rest.
        if left <= 0 || gone <= self.length / 20 || self.used <= 1.0 {
            return None;
        }
        let empty = ((100.0 - self.used) * gone as f32 / self.used) as i64;
        (empty < left).then_some(empty.max(0))
    }
}

impl Plan {
    /// An account can have a nickname and a provider-specific instance id in T3 Code.
    pub fn brand(&self) -> Option<Brand> {
        // A custom file or URL is part of its account id, not a provider hint.
        let instance = (!self.id.contains('#')).then_some(&self.id);
        for name in [&self.maker, &self.name].into_iter().chain(instance) {
            for word in name.split(|c: char| !c.is_ascii_alphanumeric()) {
                if ["codex", "openai", "chatgpt", "gpt", "gpt3", "gpt4", "gpt5"].iter().any(|s| word.eq_ignore_ascii_case(s)) {
                    return Some(Brand::OpenAi);
                }
                if ["claude", "claudeAgent", "anthropic"].iter().any(|s| word.eq_ignore_ascii_case(s)) {
                    return Some(Brand::Claude);
                }
                if word.eq_ignore_ascii_case("antigravity") || word.eq_ignore_ascii_case("agy") {
                    return Some(Brand::Antigravity);
                }
            }
        }
        None
    }

    pub fn model_groups(&self) -> Vec<&str> {
        let mut groups = Vec::new();
        if self.id == "antigravity" {
            for name in self.windows.iter().filter_map(Window::model_group) {
                if !groups.contains(&name) {
                    groups.push(name);
                }
            }
        }
        groups
    }

    /// If a saved group disappears (e.g. after switching plans), fall back to automatic.
    pub fn on_bar(&self, cfg: &Ai, now: i64) -> Option<Window> {
        if self.id == "antigravity" && !cfg.antigravity_group.is_empty() {
            let matching = self.windows.iter().filter(|w| w.model_group() == Some(cfg.antigravity_group.as_str()));
            if let Some(w) = Self::best(matching, cfg.number, now) {
                return Some(w);
            }
        }
        self.main(cfg.number, now)
    }

    /// A limit on everything says more than one on a single model.
    pub fn main(&self, which: Number, now: i64) -> Option<Window> {
        let whole = self.windows.iter().any(|w| w.label.is_empty());
        Self::best(self.windows.iter().filter(|w| !whole || w.label.is_empty()), which, now)
    }

    fn best<'a>(windows: impl Iterator<Item = &'a Window>, which: Number, now: i64) -> Option<Window> {
        // Several model groups can share the same period. Show the one closest to running out.
        let distance = |w: &Window| match which {
            Number::Fullest => 0,
            Number::Session => w.length,
            Number::Week => (w.length - 7 * DAY).abs(),
        };
        windows.min_by(|a, b| distance(a).cmp(&distance(b)).then_with(|| b.used_at(now).total_cmp(&a.used_at(now)))).map(|w| w.current(now))
    }
}

/// Where each account is shown. Unless told otherwise, the first account of each of the first three
/// services is on the bar.
pub fn seats(cfg: &Ai, plans: &[Plan]) -> Vec<Seat> {
    let mut makers: Vec<&str> = vec![];
    plans
        .iter()
        .map(|p| {
            let first = !makers.contains(&p.maker.as_str());
            if first {
                makers.push(&p.maker);
            }
            cfg.accounts.get(&p.id).copied().unwrap_or(if first && makers.len() <= 3 { Seat::Bar } else { Seat::Panel })
        })
        .collect()
}

/// Built-in providers come first, then other accounts in the order first seen.
fn priority(plan: &Plan) -> u8 {
    match plan.id.as_str() {
        "claude" => 0,
        "codex" => 1,
        "antigravity" => 2,
        _ => 3,
    }
}

/// A live reading can also have a local export. Keep only the newer of the two.
pub fn add_reading(plans: &mut Vec<Plan>, plan: Plan) {
    if let Some(previous) = plans.iter_mut().find(|p| p.id == plan.id) {
        if plan.seen > previous.seen {
            *previous = plan;
        }
    } else {
        let rank = priority(&plan);
        let index = plans.partition_point(|p| priority(p) <= rank);
        plans.insert(index, plan);
    }
}

pub fn merge(all: Vec<Plan>) -> Vec<Plan> {
    let mut out = Vec::with_capacity(all.len());
    for p in all {
        add_reading(&mut out, p);
    }
    out
}

fn num(v: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| v.get(k)).and_then(|x| x.as_f64().or_else(|| x.as_str()?.parse().ok()))
}
/// Whole seconds, within reason: what is read may be anything.
fn secs(n: f64) -> i64 {
    n.clamp(0.0, 1e11) as i64
}
fn length(minutes: Option<f64>) -> i64 {
    secs(minutes.unwrap_or(0.0) * 60.0)
}
fn unix_time(n: f64) -> i64 {
    // Some count in thousandths.
    secs(if n > 1e11 { n / 1000.0 } else { n })
}
/// A moment as Unix seconds, or written out: `2026-12-26T17:50:51.000Z`.
fn moment(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_f64() {
        return Some(unix_time(n));
    }
    let s = v.as_str()?;
    let day = Date::parse(s.get(..10)?)?;
    let part = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    let mut t = day.days() * DAY;
    if s.len() > 10 {
        t += part(11..13)? * 3600 + part(14..16)? * 60 + part(17..19).unwrap_or(0);
    }
    // `+02:00` at the end.
    let zone = s.len().checked_sub(6).and_then(|i| s.get(i..)).filter(|z| s.len() > 19 && z.starts_with(['+', '-']) && z.as_bytes()[3] == b':');
    if let Some(z) = zone {
        let away = z.get(1..3)?.parse::<i64>().ok()? * 3600 + z.get(4..6)?.parse::<i64>().ok()? * 60;
        t -= if z.starts_with('-') { -away } else { away };
    }
    Some(t)
}

const CLAUDE_PERIODS: [(&str, i64); 2] = [("five_hour", 5 * 3600), ("seven_day", 7 * DAY)];

/// The status line uses Unix seconds, /usage uses ISO 8601. A period with no usage
/// yet can have a percentage but no scheduled reset.
fn claude_reset(value: Option<&Value>) -> Option<i64> {
    let Some(reset) = value.filter(|v| !v.is_null()) else { return Some(0) };
    if let Some(n) = reset.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| reset.as_f64()) {
        return (n.is_finite() && n >= 0.0).then(|| unix_time(n));
    }
    moment(reset)
}

fn claude_plan(limits: &Value, field: &str, seen: i64) -> Option<Plan> {
    let mut windows = Vec::new();
    for (key, length) in CLAUDE_PERIODS {
        let Some(w) = limits.get(key) else { continue };
        let Some(used) = num(w, &[field]).filter(|n| (0.0..=100.0).contains(n)) else { continue };
        let Some(resets_at) = claude_reset(w.get("resets_at")) else { continue };
        windows.push(Window { label: String::new(), used: used as f32, resets_at, length });
    }
    (!windows.is_empty()).then(|| Plan { id: "claude".into(), name: "Claude".into(), maker: "Claude".into(), windows, seen, spare: 0 })
}

/// What Claude Code passes to a status line command on stdin.
pub fn claude(json: &str, seen: i64) -> Option<Plan> {
    let v: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    claude_plan(v.get("rate_limits")?, "used_percentage", seen)
}

/// Retain only the two quotas, in the same format as older status line reports.
pub fn claude_report(plan: &Plan) -> String {
    let mut limits = serde_json::Map::new();
    for (key, length) in CLAUDE_PERIODS {
        if let Some(w) = plan.windows.iter().find(|w| w.length == length) {
            limits.insert(key.to_owned(), serde_json::json!({"used_percentage": w.used, "resets_at": w.resets_at}));
        }
    }
    serde_json::json!({"rate_limits": limits}).to_string()
}

/// Why there is no /usage reading to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gap {
    #[default]
    Missing,
    Old,
    OtherAccount,
}

/// Claude Code can cache /usage before its first API response. Only decode the account
/// comparison and the usage record. Other settings and per-project data are skipped.
pub fn claude_cache(json: &str, now: i64) -> Result<Plan, Gap> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Profile {
        oauth_account: Account,
        cached_usage_utilization: Reading,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Account {
        account_uuid: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reading {
        account_uuid: String,
        fetched_at_ms: i64,
        utilization: Value,
    }

    let profile: Profile = serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|_| Gap::Missing)?;
    let cache = profile.cached_usage_utilization;
    let seen = cache.fetched_at_ms / 1000;
    if cache.account_uuid.trim().is_empty() || seen <= 0 {
        return Err(Gap::Missing);
    }
    if cache.account_uuid != profile.oauth_account.account_uuid {
        return Err(Gap::OtherAccount);
    }
    if !(0..3600).contains(&now.saturating_sub(seen)) {
        return Err(Gap::Old);
    }
    claude_plan(&cache.utilization, "utilization", seen).ok_or(Gap::Missing)
}

/// The last limits recorded in a Codex session file (one JSON object per line).
pub fn codex(jsonl: &str, seen: i64) -> Option<Plan> {
    jsonl.lines().rev().filter(|l| l.contains("rate_limits")).find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        let limits = v.pointer("/payload/rate_limits").or_else(|| v.get("rate_limits"))?;
        let mut windows = vec![];
        for k in ["primary", "secondary"] {
            let Some(w) = limits.get(k).filter(|w| w.is_object()) else { continue };
            let long = num(w, &["window_minutes"]).map(|m| length(Some(m))).unwrap_or(if k == "primary" { 5 * 3600 } else { 7 * DAY });
            let resets_at = num(w, &["resets_at", "resetsAt", "reset_at"]).map(secs).or_else(|| num(w, &["resets_in_seconds"]).map(|t| seen + secs(t)))?;
            windows.push(Window { label: String::new(), used: num(w, &["used_percent", "usedPercent"])? as f32, resets_at, length: long });
        }
        (!windows.is_empty()).then(|| Plan { id: "codex".into(), name: "Codex".into(), maker: "Codex".into(), windows, seen, spare: 0 })
    })
}

/// One of the files in which T3 Code keeps what it knows about a provider.
pub fn t3(json: &str) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    if v.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let limits = v.get("usageLimits")?;
    let windows: Vec<_> = limits
        .get("windows")?
        .as_array()?
        .iter()
        .filter_map(|w| {
            let label = w.get("label").and_then(Value::as_str).unwrap_or_default();
            Some(Window {
                label: if ["", "Session", "Weekly", "Monthly", "Overall"].contains(&label) { String::new() } else { label.into() },
                used: num(w, &["usedPercent"])? as f32,
                resets_at: w.get("resetsAt").and_then(moment).unwrap_or(0),
                length: length(num(w, &["windowDurationMins"])),
            })
        })
        .collect();
    let (driver, instance) = (text("driver"), text("instanceId"));
    let maker = match driver {
        "claudeAgent" => "Claude".into(),
        "opencode" => "OpenCode".into(),
        d => crate::i18n::capital(d),
    };
    let id = match instance {
        "claudeAgent" => "claude",
        "" => driver,
        i => i,
    };
    if windows.is_empty() || id.is_empty() {
        return None;
    }
    Some(Plan {
        id: id.into(),
        name: if text("displayName").is_empty() { maker.clone() } else { text("displayName").into() },
        maker,
        windows,
        seen: limits.get("checkedAt").and_then(moment).unwrap_or(0),
        spare: limits.pointer("/resetCredits/availableCount").and_then(Value::as_u64).unwrap_or(0) as u32,
    })
}

/// Both `agy usage --json` and the older CLI's read-only `/usage` command return model
/// groups, each with its own short and weekly budgets. Only use structured quota data.
pub fn antigravity(report: &Value, seen: i64) -> Option<Plan> {
    let command = report.get("command")?;
    if command.get("name")?.as_str()? != "usage" {
        return None;
    }
    let groups = command.pointer("/data/groups")?.as_array()?;
    let mut windows = Vec::new();
    for group in groups {
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else { continue };
        let name = match group.get("name").and_then(Value::as_str).map(str::trim) {
            Some("Gemini Models") => "Gemini",
            Some("Claude and GPT models") => "Claude & GPT",
            Some(s) if !s.is_empty() => s,
            _ => continue,
        };
        let first = windows.len();
        for b in buckets {
            let (period, length) = match b.get("window").and_then(Value::as_str) {
                Some("5h") => ("5h", 5 * 3600),
                Some("weekly") => ("7d", 7 * DAY),
                Some("daily") => ("24h", DAY),
                Some(s) if !s.is_empty() => (s, 0),
                _ => continue,
            };
            // A remaining count alone is not a percentage.
            let fraction = num(b, &["remaining_fraction"]).or_else(|| {
                let total = num(b, &["total_count"]).filter(|n| n.is_finite() && *n > 0.0)?;
                Some(num(b, &["remaining_count"])? / total)
            });
            let Some(left) = fraction.filter(|f| (0.0..=1.0).contains(f)) else { continue };
            let resets_at = b.get("reset_time").and_then(moment).unwrap_or(0);
            windows.push(Window { label: format!("{name} · {period}"), used: ((1.0 - left) * 100.0) as f32, resets_at, length });
        }
        windows[first..].sort_by_key(|w| w.length);
    }
    (!windows.is_empty()).then(|| Plan { id: "antigravity".into(), name: "Antigravity".into(), maker: "Antigravity".into(), windows, seen, spare: 0 })
}

/// Numbers somebody writes down for us: one account, a list of them, or `{"accounts": […]}`.
/// `{"name": "…", "windows": [{"label": "…", "used": 42, "of": 100, "resets_at": …, "minutes": 10080}]}`
pub fn own(json: &str, from: &str, seen: i64) -> Vec<Plan> {
    let json = json.trim_start_matches('\u{feff}');
    if let Some(p) = t3(json) {
        return vec![p];
    }
    let Ok(v) = serde_json::from_str::<Value>(json) else { return vec![] };
    if let Some(p) = antigravity(&v, seen) {
        return vec![p];
    }
    let list = match v.get("accounts").unwrap_or(&v) {
        Value::Array(a) => a.clone(),
        one => vec![one.clone()],
    };
    let plan = |v: &Value| {
        let name = v.get("name")?.as_str()?.to_string();
        let one = |w: &Value| {
            let of = num(w, &["of"]).filter(|o| *o > 0.0).unwrap_or(100.0);
            Some(Window {
                label: w.get("label").and_then(Value::as_str).unwrap_or_default().into(),
                used: (num(w, &["used"])? / of * 100.0).clamp(0.0, 100.0) as f32,
                resets_at: w.get("resets_at").and_then(moment).unwrap_or(0),
                length: length(num(w, &["minutes"])),
            })
        };
        let windows: Vec<_> = v.get("windows")?.as_array()?.iter().filter_map(one).collect();
        let seen = v.get("seen").and_then(moment).unwrap_or(seen);
        (!windows.is_empty()).then(|| Plan { id: format!("{from}#{name}"), maker: name.clone(), name, windows, seen, spare: 0 })
    };
    list.iter().filter_map(plan).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn win(used: f32, resets_at: i64, length: i64) -> Window {
        Window { label: String::new(), used, resets_at, length }
    }
    #[test]
    fn reads_claude() {
        let p = claude(r#"{"model":{},"rate_limits":{"five_hour":{"used_percentage":34,"resets_at":1000},"seven_day":{"used_percentage":58.5,"resets_at":2000}}}"#, 5).unwrap();
        assert_eq!(p.windows, [win(34.0, 1000, 18000), win(58.5, 2000, 7 * DAY)]);
        assert_eq!(claude(r#"{"rate_limits":{}}"#, 0), None);
        assert_eq!(claude("nope", 0), None);
    }
    #[test]
    fn claude_reports_preserve_only_valid_quota_fields() {
        let input = r#"{"session_id":"private","rate_limits":{"five_hour":{"used_percentage":"0","resets_at":"1800000000","other":5},"seven_day":{"used_percentage":101,"resets_at":2000000000}}}"#;
        let p = claude(input, 123).unwrap();
        assert_eq!(p.windows, [win(0.0, 1_800_000_000, 18000)]);
        let report = claude_report(&p);
        assert_eq!(report, r#"{"rate_limits":{"five_hour":{"used_percentage":0.0,"resets_at":1800000000}}}"#);
        assert_eq!(claude(&report, 123), Some(p));
        for bad in ["-1", "101", "\"NaN\"", "null", "\"inf\""] {
            assert!(claude(&input.replace("\"0\"", bad), 123).is_none());
        }
    }

    #[test]
    fn claude_usage_is_scoped_to_the_current_account_and_fetch_time() {
        let data = r#"{
            "oauthAccount":{"accountUuid":"active"},
            "cachedUsageUtilization":{"accountUuid":"active","fetchedAtMs":1798761600123,"utilization":{
                "five_hour":{"utilization":17.5,"resets_at":"2027-01-01T08:00:00.000000+07:00"},
                "seven_day":{"utilization":0,"resets_at":"2027-01-06T00:00:00Z"},
                "seven_day_opus":null
            }},
            "projects":{"ignored":{"anyData":[1,2,3]}}
        }"#;
        let at = 1_798_761_600;
        let p = claude_cache(data, at + 3599).unwrap();
        assert_eq!(p.seen, at);
        assert_eq!(p.windows, [win(17.5, at + 3600, 18000), win(0.0, at + 5 * DAY, 7 * DAY)]);
        assert_eq!(claude_cache(data, at + 3600), Err(Gap::Old));
        assert_eq!(claude_cache(data, at - 60), Err(Gap::Old));
        assert_eq!(claude_cache(&data.replacen("active", "other", 1), at), Err(Gap::OtherAccount));
        assert_eq!(claude_cache(&data.replace("active", ""), at), Err(Gap::Missing));
        assert_eq!(claude_cache(&data.replace("oauthAccount", "removed"), at), Err(Gap::Missing));
        let inactive = data.replace(r#""2027-01-06T00:00:00Z""#, "null");
        assert_eq!(claude_cache(&inactive, at).unwrap().windows[1], win(0.0, 0, 7 * DAY));
        let partial = data.replace("17.5", "null").replace(r#""2027-01-06T00:00:00Z""#, "1799193600000");
        assert_eq!(claude_cache(&partial, at).unwrap().windows, [win(0.0, at + 5 * DAY, 7 * DAY)]);
    }
    #[test]
    fn reads_the_last_codex_line() {
        let f = "{\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":10.0,\"window_minutes\":300,\"resets_at\":50}}}}\n{\"x\":1}\n{\"payload\":{\"rate_limits\":{\"primary\":{\"used_percent\":46.0,\"window_minutes\":300,\"resets_at\":99},\"secondary\":{\"used_percent\":61.0,\"window_minutes\":10080,\"resets_in_seconds\":10}}}}\nbroken rate_limits";
        assert_eq!(codex(f, 100).unwrap().windows, [win(46.0, 99, 18000), win(61.0, 110, 7 * DAY)]);
    }
    #[test]
    fn reads_antigravity_groups_and_selects_the_most_constrained_model_for_each_period() {
        let report = r#"{"command":{"name":"usage","data":{"groups":[
          {"name":"Gemini Models","buckets":[
            {"window":"weekly","remaining_fraction":0.25,"reset_time":"1970-01-05T00:00:00Z"},
            {"window":"5h","remaining_fraction":0.75,"reset_time":"1970-01-01T04:00:00Z"}]},
          {"name":"Claude and GPT models","buckets":[
            {"window":"weekly","remaining_fraction":1},
            {"window":"5h","remaining_fraction":0,"reset_time":"1970-01-01T01:00:00Z"}]}
        ]}}}"#;
        let p = own(report, "export.json", 15).pop().unwrap();
        assert_eq!((p.brand(), p.id.as_str(), p.windows.len(), p.seen), (Some(Brand::Antigravity), "antigravity", 4, 15));
        assert_eq!(p.windows[0], Window { label: "Gemini · 5h".into(), ..win(25.0, 14400, 18000) });
        assert_eq!(p.main(Number::Week, 15).unwrap(), Window { label: "Gemini · 7d".into(), ..win(75.0, 4 * DAY, 7 * DAY) });
        assert_eq!(p.main(Number::Session, 15).unwrap().used, 100.0);
        assert_eq!(p.main(Number::Session, 3700).unwrap().used, 25.0);
        assert_eq!(p.main(Number::Fullest, 3700).unwrap().used, 75.0);
        assert_eq!(p.model_groups(), ["Gemini", "Claude & GPT"]);
        let mut ai = Ai { number: Number::Session, antigravity_group: "Gemini".into(), ..Ai::default() };
        assert_eq!(p.on_bar(&ai, 15).unwrap().used, 25.0);
        ai.number = Number::Week;
        ai.antigravity_group = "Claude & GPT".into();
        assert_eq!(p.on_bar(&ai, 15).unwrap().used, 0.0);
        ai.antigravity_group = "Unavailable".into();
        assert_eq!(p.on_bar(&ai, 15).unwrap().used, 75.0);
    }
    #[test]
    fn a_missing_or_invalid_quota_is_not_a_zero_balance() {
        let mut report = serde_json::json!({"command":{"name":"usage","data":{"groups":[null,{"name":"Work","buckets":[
            {"window":"weekly","remaining_fraction":"NaN"}, {"window":"5h","remaining_fraction":1.5},
            {"window":"5h","remaining_count":4}, {"window":"weekly","remaining_count":2,"total_count":0}
        ]}]}}});
        assert!(antigravity(&report, 1).is_none());
        report["command"]["data"]["groups"][1]["buckets"][2]["total_count"] = 8.into();
        let plan = antigravity(&report, 1).unwrap();
        assert_eq!(plan.windows, [Window { label: "Work · 5h".into(), ..win(50.0, 0, 18000) }]);
        report["command"]["name"] = "other".into();
        assert!(antigravity(&report, 1).is_none());
    }
    #[test]
    fn brands_follow_the_provider_before_the_display_name() {
        let brand = |maker: &str, name: &str| Plan { maker: maker.into(), name: name.into(), ..Plan::default() }.brand();
        assert_eq!(brand("Codex", "Work"), Some(Brand::OpenAi));
        assert_eq!(brand("custom", "ChatGPT Plus"), Some(Brand::OpenAi));
        assert_eq!(brand("GPT-5", "Team"), Some(Brand::OpenAi));
        assert_eq!(brand("GPT4 #2", "Team"), Some(Brand::OpenAi));
        assert_eq!(Plan { id: "claude.json#Budget".into(), ..Plan::default() }.brand(), None);
        assert_eq!(brand("claudeAgent", "Personal"), Some(Brand::Claude));
        assert_eq!(brand("Google Antigravity", "Claude"), Some(Brand::Antigravity));
        assert_eq!(brand("Budget", "MyCodexTools"), None);
    }
    const T3: &str = r#"{"displayName":"Work","driver":"cursor","instanceId":"cursor_work","enabled":true,"auth":{"x":1},"usageLimits":{"checkedAt":"1970-01-02T00:00:10.500Z","windows":[
        {"id":"a","kind":"monthly","label":"Other Models","usedPercent":100,"resetsAt":"1970-01-03T01:00:00.000Z","windowDurationMins":44640},
        {"id":"t","kind":"monthly","label":"Overall","usedPercent":66.6,"resetsAt":"1970-01-03T01:00:00.000Z","windowDurationMins":44640}],"resetCredits":{"availableCount":2}}}"#;
    #[test]
    fn reads_t3_code() {
        let p = t3(T3).unwrap();
        assert_eq!((p.id.as_str(), p.name.as_str(), p.maker.as_str(), p.seen, p.spare), ("cursor_work", "Work", "Cursor", DAY + 10, 2));
        assert_eq!(p.windows[1], win(66.6, 2 * DAY + 3600, 44640 * 60));
        assert_eq!(p.main(Number::Fullest, 0).unwrap().used, 66.6, "one model being used up is not the whole plan");
        assert_eq!(t3(r#"{"driver":"claudeAgent","instanceId":"claudeAgent","usageLimits":{"windows":[{"label":"Weekly","usedPercent":3}]}}"#).unwrap().id, "claude");
        for bad in ["", "[]", "{}", r#"{"driver":"x","usageLimits":{"windows":[],"unavailable":{}}}"#, &T3.replace("true", "false")] {
            assert_eq!(t3(bad), None, "{bad}");
        }
    }
    #[test]
    fn reads_what_people_write() {
        let p = own(r#"[{"name":"Budget","windows":[{"label":"Tokens","used":5,"of":20,"resets_at":"1970-01-02","minutes":60}]},{"name":"empty","windows":[]},7]"#, "f", 9);
        assert_eq!((p.len(), p[0].id.as_str(), p[0].windows[0].used, p[0].windows[0].resets_at, p[0].seen), (1, "f#Budget", 25.0, DAY, 9));
        assert_eq!(own(r#"{"accounts":[{"name":"A","windows":[{"used":300}]}]}"#, "f", 0)[0].windows[0].used, 100.0);
        assert_eq!(own(T3, "f", 0)[0].id, "cursor_work");
        assert!(own("{", "f", 0).is_empty() && own("{}", "f", 0).is_empty());
    }
    #[test]
    fn knows_moments() {
        let m = |s: &str| moment(&Value::String(s.into()));
        assert_eq!(m("1970-01-01T02:00:00+02:00"), Some(0));
        assert_eq!(m("1970-01-01T00:00:05.250Z"), Some(5));
        assert_eq!(moment(&serde_json::json!(1_700_000_000_000i64)), Some(1_700_000_000));
        assert_eq!((m("soon"), m("1970-01-01T"), m("ąęśćżźółnń")), (None, None, None));
    }
    #[test]
    fn the_newest_reading_counts() {
        let p = |id: &str, seen| Plan { id: id.into(), seen, ..Default::default() };
        let m = merge(vec![p("a", 1), p("b", 5), p("a", 3), p("b", 2)]);
        assert_eq!(m.iter().map(|p| (p.id.as_str(), p.seen)).collect::<Vec<_>>(), [("a", 3), ("b", 5)]);
    }
    #[test]
    fn live_readings_keep_the_same_order_and_do_not_duplicate_exports() {
        let plan = |id: &str, seen| Plan { id: id.into(), seen, ..Default::default() };
        let mut all = merge(vec![plan("work", 2), plan("codex", 1), plan("other", 5), plan("claude", 3)]);
        add_reading(&mut all, plan("antigravity", 4));
        add_reading(&mut all, plan("antigravity", 2));
        assert_eq!(all.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["claude", "codex", "antigravity", "work", "other"]);
        assert_eq!(all[2].seen, 4);
        add_reading(&mut all, plan("antigravity", 5));
        assert_eq!(all[2].seen, 5);
    }
    #[test]
    fn one_account_of_each_service_is_on_the_bar() {
        let p = |id: &str, maker: &str| Plan { id: id.into(), maker: maker.into(), ..Default::default() };
        let all = [p("a", "A"), p("a2", "A"), p("b", "B"), p("c", "C"), p("d", "D")];
        let mut cfg = Ai::default();
        assert_eq!(seats(&cfg, &all), [Seat::Bar, Seat::Panel, Seat::Bar, Seat::Bar, Seat::Panel]);
        cfg.accounts = [("a".to_string(), Seat::Hidden), ("a2".to_string(), Seat::Bar)].into();
        assert_eq!(seats(&cfg, &all)[..2], [Seat::Hidden, Seat::Bar]);
    }
    #[test]
    fn predicts() {
        let w = win(80.0, 18000, 18000);
        assert!(w.runs_out(9000).is_some_and(|s| (s - 2250).abs() < 3));
        assert_eq!((w.current(18000).used, win(80.0, 0, 0).current(5).used), (0.0, 80.0));
        assert_eq!((w.gone(9000), w.gone(-1), w.gone(18000)), (Some(0.5), None, None));
        assert_eq!((win(30.0, 7 * DAY, 7 * DAY).runs_out(5 * DAY), win(9.0, 18000, 18000).runs_out(10), win(50.0, 0, 0).runs_out(5)), (None, None, None));
    }
    #[test]
    fn says_it_once() {
        assert_eq!([turn(89.0, 91.0), turn(91.0, 95.0), turn(95.0, 89.0), turn(95.0, 0.0), turn(0.0, 10.0)], [Some(Turn::NearlyOut), None, None, Some(Turn::Fresh), None]);
    }
}
