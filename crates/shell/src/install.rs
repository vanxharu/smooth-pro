//! Everything written outside the data folder: starting with Windows, the installed copy, and
//! the connection to Claude Code. All of it belongs to the current user and can be undone.
use crate::win::{call, Call};
use smooth_core::i18n::tr;
use smooth_core::store::write_atomic;
use smooth_core::usage::{self, Gap, Plan};
use smooth_core::APP;
use smooth_platform::{apps, taskbar, util};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use windows::core::{w, Error, HSTRING};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::*;

type Done = windows::core::Result<()>;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Task Manager's switch for it.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const REMOVE: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Smooth Pro";

fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}
fn wrong(m: impl std::fmt::Display) -> Error {
    Error::new(E_FAIL, m.to_string())
}

/// The MSI owns this shortcut's cleanup. It leaves the standalone edition's Run entry alone.
const STARTUP_NAME: &str = "Smooth Pro.lnk";
pub const STARTUP: &str = "--startup";

fn startup_link() -> windows::core::Result<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Startup, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY};
    let dir = unsafe { SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DONT_VERIFY, None)? };
    Ok(PathBuf::from(util::take(dir)).join(STARTUP_NAME))
}
const STARTUP_APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";

fn startup_disabled() -> bool {
    util::reg_bytes(HKEY_CURRENT_USER, STARTUP_APPROVED, STARTUP_NAME).is_some_and(|b| b.first().is_some_and(|b| b & 1 != 0))
}

fn startup_args(link: &Path, program: &Path) -> Option<String> {
    let (target, args) = apps::link_command(link).ok()?;
    target.as_os_str().eq_ignore_ascii_case(program.as_os_str()).then_some(args)
}

fn write_startup(link: &Path, program: &Path) -> Done {
    if let Some(directory) = link.parent() {
        std::fs::create_dir_all(directory).map_err(wrong)?;
    }
    apps::write_link(link, &program.to_string_lossy(), STARTUP, tr("A shell for Windows 11"))?;
    if startup_args(link, program).as_deref() != Some(STARTUP) {
        return Err(wrong(tr("Could not verify the startup shortcut")));
    }
    Ok(())
}

/// Only an installed copy can adopt an older shortcut or repair a saved opt-in.
/// A disabled entry in Windows Startup Apps always takes precedence.
pub fn restore_autostart(opted_in: bool) -> bool {
    let program = exe();
    let installed = program.as_os_str().eq_ignore_ascii_case(home().join("smooth.exe").as_os_str());
    if !cfg!(feature = "msi") || !installed || std::env::var_os("SMOOTH_HOME").is_some() || startup_disabled() {
        return false;
    }
    let Ok(link) = startup_link() else { return false };
    repair_startup(&link, &program, opted_in)
}

fn repair_startup(link: &Path, program: &Path, opted_in: bool) -> bool {
    match startup_args(link, program).as_deref() {
        Some(STARTUP) => true,
        // Versions through 1.0.7 started the installed copy with no arguments.
        Some("") => write_startup(link, program).is_ok(),
        _ if opted_in => write_startup(link, program).is_ok(),
        _ => false,
    }
}

pub fn autostart() -> bool {
    if cfg!(feature = "msi") {
        return !startup_disabled() && startup_link().is_ok_and(|p| matches!(startup_args(&p, &exe()).as_deref(), Some("" | STARTUP)));
    }
    let off = util::reg_bytes(HKEY_CURRENT_USER, APPROVED, APP).is_some_and(|b| b.first().is_some_and(|b| b & 1 != 0));
    !off && util::reg_text(HKEY_CURRENT_USER, RUN, APP).is_some()
}
pub fn set_autostart(on: bool) -> Done {
    if cfg!(feature = "msi") {
        let link = startup_link()?;
        if on {
            write_startup(&link, &exe())?;
        } else if let Err(e) = std::fs::remove_file(&link) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(wrong(e));
            }
        }
        util::reg_delete(HKEY_CURRENT_USER, STARTUP_APPROVED, STARTUP_NAME);
        return Ok(());
    }
    util::reg_delete(HKEY_CURRENT_USER, APPROVED, APP);
    if on {
        util::reg_set_text(HKEY_CURRENT_USER, RUN, APP, &format!("\"{}\"", exe().display()))
    } else {
        util::reg_delete(HKEY_CURRENT_USER, RUN, APP);
        Ok(())
    }
}

fn folder(var: &str, rest: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(var).unwrap_or_default()).join(rest)
}
fn home() -> PathBuf {
    folder("LOCALAPPDATA", r"Programs\Smooth Pro")
}
fn shortcut() -> PathBuf {
    folder("APPDATA", r"Microsoft\Windows\Start Menu\Programs\Smooth Pro.lnk")
}

/// Ask the running copy to leave, and wait until its file is free.
pub fn stop(file: &Path) -> Done {
    if let Some(pid) = call(Call::Quit) {
        crate::guard::ended(pid, Duration::from_secs(10));
    }
    // The detached watchdog finishes restoring Explorer after the main window exits.
    for _ in 0..60 {
        if !file.exists() || std::fs::OpenOptions::new().write(true).open(file).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(wrong(tr("Smooth is still running")))
}

/// Copy this program to the user's programs, with a shortcut and an entry in Installed apps.
pub fn install() -> Done {
    // Shortcuts are written by a COM object.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let (from, to) = (exe(), home().join("smooth.exe"));
    if from != to {
        stop(&to)?;
        std::fs::create_dir_all(home()).map_err(wrong)?;
        std::fs::copy(&from, &to).map_err(wrong)?;
    }
    let path = to.to_string_lossy();
    apps::write_link(&shortcut(), &path, "", tr("A shell for Windows 11"))?;
    let size = to.metadata().map(|m| m.len() / 1024).unwrap_or(0) as u32;
    for (k, v) in [
        ("DisplayName", APP),
        ("DisplayVersion", env!("CARGO_PKG_VERSION")),
        ("Publisher", env!("CARGO_PKG_AUTHORS")),
        ("DisplayIcon", &path),
        ("InstallLocation", &home().to_string_lossy()),
        ("UninstallString", &format!("\"{path}\" --uninstall")),
    ] {
        util::reg_set_text(HKEY_CURRENT_USER, REMOVE, k, v)?;
    }
    for (k, v) in [("EstimatedSize", size), ("NoModify", 1), ("NoRepair", 1)] {
        util::reg_set_u32(HKEY_CURRENT_USER, REMOVE, k, v)?;
    }
    if from != to {
        // From now on Windows starts the installed copy, not the downloaded one.
        if util::reg_text(HKEY_CURRENT_USER, RUN, APP).is_some() {
            util::reg_set_text(HKEY_CURRENT_USER, RUN, APP, &format!("\"{path}\""))?;
        }
        Command::new(&to).spawn().map_err(wrong)?;
    }
    Ok(())
}

/// After an update: *Installed apps* in Windows should show the version that is there now.
pub fn refresh() {
    let to = home().join("smooth.exe");
    if exe() != to || util::reg_text(HKEY_CURRENT_USER, REMOVE, "DisplayVersion").is_none() {
        return;
    }
    let size = to.metadata().map(|m| m.len() / 1024).unwrap_or(0) as u32;
    let _ = util::reg_set_text(HKEY_CURRENT_USER, REMOVE, "DisplayVersion", env!("CARGO_PKG_VERSION"));
    let _ = util::reg_set_u32(HKEY_CURRENT_USER, REMOVE, "EstimatedSize", size);
}

/// Undo all of it. Settings and lists are deleted only when the user says so.
pub fn uninstall() -> Done {
    let ask = |text: &str, kind| unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(APP), kind | MB_SETFOREGROUND) };
    if ask(tr("Remove Smooth Pro from this computer?"), MB_YESNO | MB_ICONQUESTION) != IDYES {
        return Ok(());
    }
    let to = home().join("smooth.exe");
    call(Call::Quit);
    std::thread::sleep(Duration::from_millis(1500));
    taskbar::restore();
    let _ = claude_undo();
    set_autostart(false)?;
    let _ = std::fs::remove_file(shortcut());
    if exe() == to {
        crate::update::clean();
    }
    util::reg_delete_tree(HKEY_CURRENT_USER, REMOVE);
    // A folder chosen by a variable may hold more than our files.
    let ours = std::env::var_os("SMOOTH_HOME").is_none() && util::data_dir().exists();
    if ours && ask(tr("Delete your settings, notes and lists too?"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES {
        let _ = std::fs::remove_dir_all(util::data_dir());
    }
    ask(tr("Smooth Pro has been removed."), MB_OK | MB_ICONINFORMATION);
    if exe() == to {
        // A running program cannot delete itself, so a command does it a moment later:
        // this one file, and its folder if nothing else is in it.
        let line = format!("/C ping -n 4 127.0.0.1 >nul & del /q \"{}\" & rmdir \"{}\"", to.display(), home().display());
        Command::new("cmd.exe").raw_arg(line).current_dir(std::env::temp_dir()).creation_flags(CREATE_NO_WINDOW.0).spawn().map_err(wrong)?;
    } else {
        let _ = std::fs::remove_file(&to);
        let _ = std::fs::remove_dir(home());
    }
    Ok(())
}

pub fn failed(e: &Error) {
    if std::env::var_os("SMOOTH_TEST").is_some() {
        return eprintln!("{e}");
    }
    unsafe {
        MessageBoxW(None, &HSTRING::from(e.message()), w!("Smooth Pro"), MB_OK | MB_ICONERROR);
    }
}

// A linked Claude Code can supply limits through its status line or a recent local /usage report.

const FLAG: &str = "--claude-statusline";

fn claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR").filter(|p| !p.is_empty()).map(PathBuf::from)
}
fn claude_settings() -> PathBuf {
    claude_dir().unwrap_or_else(|| folder("USERPROFILE", ".claude")).join("settings.json")
}
fn claude_profile() -> PathBuf {
    if let Some(dir) = claude_dir() {
        return dir.join(".claude.json");
    }
    let local = folder("USERPROFILE", ".claude/.claude.json");
    if local.is_file() {
        local
    } else {
        folder("USERPROFILE", ".claude.json")
    }
}
fn claude_file() -> PathBuf {
    util::data_dir().join("claude.json")
}
/// The status line the user had before, which keeps working.
fn earlier_line() -> PathBuf {
    util::data_dir().join("claude-line.txt")
}
fn read_settings() -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let p = claude_settings();
    match std::fs::read_to_string(&p) {
        Ok(t) if t.trim().is_empty() => Ok(Default::default()),
        Ok(t) => match serde_json::from_str(t.trim_start_matches('\u{feff}')) {
            Ok(serde_json::Value::Object(m)) => Ok(m),
            // Better not to touch a file we do not understand.
            _ => Err(format!("{}: {}", tr("This file cannot be read"), p.display())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e.to_string()),
    }
}
fn write_settings(m: serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(m)).map_err(|e| e.to_string())?;
    write_atomic(&claude_settings(), (text + "\n").as_bytes()).map_err(|e| e.to_string())
}
fn line_of(m: &serde_json::Map<String, serde_json::Value>) -> Option<&str> {
    m.get("statusLine")?.get("command")?.as_str()
}

#[derive(Debug, Default, PartialEq)]
pub enum Claude {
    #[default]
    Disconnected,
    Repair,
    Waiting(Gap),
    StatusLine(Plan),
    Cached(Plan),
}

impl Claude {
    pub fn linked(&self) -> bool {
        matches!(self, Self::Waiting(_) | Self::StatusLine(_) | Self::Cached(_))
    }

    pub fn plan(&self) -> Option<&Plan> {
        match self {
            Self::StatusLine(p) | Self::Cached(p) => Some(p),
            _ => None,
        }
    }

    fn from_reports(line: Option<Plan>, cached: Result<Plan, Gap>, now: i64) -> Self {
        // A reading that is dropped below was there, but its time has passed.
        let gap = if line.is_some() { Gap::Old } else { cached.as_ref().err().copied().unwrap_or(Gap::Old) };
        let current = |mut p: Plan| {
            p.windows.retain(|w| w.resets_at > now || w.resets_at == 0 && now.saturating_sub(p.seen) < 3600);
            (!p.windows.is_empty() && p.seen <= now).then_some(p)
        };
        let line = line.and_then(current);
        let cache = cached.ok().and_then(current);
        let prefer_cache = cache.as_ref().map(|p| p.seen) > line.as_ref().map(|p| p.seen);
        let (newest, other) = if prefer_cache { (cache, line) } else { (line, cache) };
        let Some(mut plan) = newest else { return Self::Waiting(gap) };
        // Either source can report just one period. Keep the other period until its reset.
        for w in other.into_iter().flat_map(|p| p.windows) {
            if !plan.windows.iter().any(|n| n.length == w.length) {
                plan.windows.push(w);
            }
        }
        plan.windows.sort_by_key(|w| w.length);
        if prefer_cache {
            Self::Cached(plan)
        } else {
            Self::StatusLine(plan)
        }
    }
}

fn targets_this_copy(command: &str, program: &Path) -> bool {
    let Some(prefix) = command.trim().strip_suffix(FLAG).filter(|s| s.ends_with(char::is_whitespace)) else { return false };
    let target = prefix.trim().trim_matches(['"', '\'']).replace('\\', "/");
    target.eq_ignore_ascii_case(&program.to_string_lossy().replace('\\', "/")) || target.eq_ignore_ascii_case(&util::short_path(program).replace('\\', "/"))
}

fn status_report() -> Option<Plan> {
    let f = std::fs::File::open(claude_file()).ok()?;
    let seen = f.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    usage::claude(&std::io::read_to_string(f).ok()?, seen as i64)
}

/// Only consult Claude Code's own cache after the user has linked this installation.
pub fn claude_limits() -> Claude {
    let Ok(settings) = read_settings() else { return Claude::Repair };
    let Some(command) = line_of(&settings).filter(|cmd| cmd.contains(FLAG)) else { return Claude::Disconnected };
    if settings["statusLine"]["type"] != "command" || !targets_this_copy(command, &exe()) {
        return Claude::Repair;
    }
    let line = status_report();
    let now = util::now();
    let cached = std::fs::read_to_string(claude_profile()).map_err(|_| Gap::Missing).and_then(|s| usage::claude_cache(&s, now));
    Claude::from_reports(line, cached, now)
}
/// Called only when the user asks for it.
pub fn claude_setup() -> Result<(), String> {
    let mut m = read_settings()?;
    let p = claude_settings();
    if !p.parent().is_some_and(|d| d.is_dir()) {
        return Err(tr("Claude Code was not found on this computer").into());
    }
    match line_of(&m) {
        Some(c) if c.contains(FLAG) => {}
        Some(c) => write_atomic(&earlier_line(), c.as_bytes()).map_err(|e| e.to_string())?,
        None => {
            let _ = std::fs::remove_file(earlier_line());
        }
    }
    let copy = p.with_extension("json.before-smooth");
    if p.exists() && !copy.exists() {
        std::fs::copy(&p, &copy).map_err(|e| e.to_string())?;
    }
    // Runs in whatever shell Claude Code uses: forward slashes work in all of them.
    let path = util::short_path(&exe()).replace('\\', "/");
    let path = if path.contains(' ') { format!("\"{path}\"") } else { path };
    let mut line = m.get("statusLine").and_then(|l| l.as_object()).cloned().unwrap_or_default();
    line.insert("type".into(), "command".into());
    line.insert("command".into(), format!("{path} {FLAG}").into());
    m.insert("statusLine".into(), line.into());
    write_settings(m)
}
fn claude_undo() -> Result<(), String> {
    let mut m = read_settings()?;
    if !line_of(&m).is_some_and(|c| c.contains(FLAG)) {
        return Ok(());
    }
    match std::fs::read_to_string(earlier_line()) {
        Ok(c) => m["statusLine"]["command"] = c.into(),
        Err(_) => {
            m.shift_remove("statusLine");
        }
    }
    write_settings(m)
}

/// Windows would look in its own folder first and find the `bash` of its Linux subsystem there.
fn git_bash() -> Option<PathBuf> {
    let windows = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()).to_lowercase();
    let path = std::env::var_os("PATH")?;
    let told = std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH").map(PathBuf::from);
    let found = std::env::split_paths(&path).filter(|d| {
        let d = d.to_string_lossy().to_lowercase();
        !d.starts_with(&windows) && !d.contains("windowsapps")
    });
    told.into_iter().chain(found.map(|d| d.join("bash.exe"))).find(|p| p.is_file())
}

/// The status line itself: remember the limits, then print what the user's own line prints.
pub fn claude_line() {
    let mut json = String::new();
    let _ = std::io::stdin().read_to_string(&mut json);
    let now = util::now();
    let plan = usage::claude(&json, now).filter(|p| p.windows.iter().any(|w| w.resets_at == 0 || w.resets_at > now));
    if let Some(p) = &plan {
        // Claude Code may redraw the same status line several times during one response.
        let duplicate = status_report().is_some_and(|last| (0..60).contains(&(now - last.seen)) && last.windows == p.windows);
        if !duplicate && write_atomic(&claude_file(), usage::claude_report(p).as_bytes()).is_ok() {
            crate::win::claude_changed();
        }
    } else if !json.trim().is_empty() {
        // /usage can refresh the local cache before the status line gets rate_limits.
        crate::win::claude_changed();
    }
    if let Ok(line) = std::fs::read_to_string(earlier_line()) {
        let bash = (std::env::var_os("MSYSTEM").is_some() || std::env::var_os("SHELL").is_some()).then(git_bash).flatten();
        let args = if bash.is_some() { &["-c"][..] } else { &["-NoProfile", "-Command"][..] };
        let mut c = Command::new(bash.unwrap_or("powershell.exe".into()));
        c.args(args).arg(line).stdin(Stdio::piped()).creation_flags(CREATE_NO_WINDOW.0);
        if let Ok(mut p) = c.spawn() {
            if let Some(mut i) = p.stdin.take() {
                let _ = i.write_all(json.as_bytes());
            }
            let _ = p.wait();
            return;
        }
    }
    let v: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
    let ai = smooth_core::config::Config::load(&crate::app::file("config.toml")).ai;
    let left = if ai.count == smooth_core::config::Count::Left { " left" } else { "" };
    let mut out = v.pointer("/model/display_name").and_then(|m| m.as_str()).unwrap_or("Claude").to_string();
    for w in plan.iter().flat_map(|p| &p.windows) {
        out += &format!(" · {} {:.0}%{left}", if w.length < 86400 { "5h" } else { "7d" }, ai.shown(w.used / 100.0) * 100.0);
    }
    println!("{out}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_hook_must_point_to_this_executable() {
        let program = exe();
        let long = format!("\"{}\" {FLAG}", program.display());
        let short = format!("{} {FLAG}", util::short_path(&program).replace('\\', "/"));
        assert!(targets_this_copy(&long, &program));
        assert!(targets_this_copy(&short, &program));
        assert!(!targets_this_copy(&short, &program.with_file_name("other.exe")));
        assert!(!targets_this_copy(&format!("{long} --other"), &program));
        assert!(!targets_this_copy(FLAG, &program));
    }

    #[test]
    fn claude_chooses_the_newest_report_and_keeps_only_unexpired_periods() {
        let line = usage::claude(r#"{"rate_limits":{"five_hour":{"used_percentage":20,"resets_at":500},"seven_day":{"used_percentage":6,"resets_at":800}}}"#, 90);
        let cache = usage::claude(r#"{"rate_limits":{"seven_day":{"used_percentage":9,"resets_at":800}}}"#, 100).ok_or(Gap::Missing);
        assert_eq!(Claude::from_reports(None, Err(Gap::Missing), 120), Claude::Waiting(Gap::Missing));
        assert_eq!(Claude::from_reports(None, Err(Gap::OtherAccount), 120), Claude::Waiting(Gap::OtherAccount));
        assert_eq!(Claude::from_reports(line.clone(), Err(Gap::Missing), 800), Claude::Waiting(Gap::Old));
        assert_eq!(Claude::from_reports(line.clone(), cache.clone(), 800), Claude::Waiting(Gap::Old));
        assert_eq!(Claude::from_reports(line.clone(), cache.clone(), 500), Claude::Cached(cache.clone().unwrap()));
        let Claude::Cached(merged) = Claude::from_reports(line.clone(), cache.clone(), 120) else { panic!() };
        assert_eq!(merged.windows.iter().map(|w| w.used).collect::<Vec<_>>(), [20.0, 9.0]);
        let mut fresh = line.unwrap();
        fresh.seen = 100;
        assert_eq!(Claude::from_reports(Some(fresh.clone()), cache, 120), Claude::StatusLine(fresh));
        let no_reset = usage::claude(r#"{"rate_limits":{"five_hour":{"used_percentage":0,"resets_at":null}}}"#, 100);
        assert!(Claude::from_reports(no_reset.clone(), Err(Gap::Missing), 120).plan().is_some());
        assert_eq!(Claude::from_reports(no_reset, Err(Gap::Missing), 3700), Claude::Waiting(Gap::Old));
    }

    #[test]
    fn startup_shortcut_migration_and_repair_respect_opt_in() {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let dir = std::env::temp_dir().join(format!("smooth-startup-{}", std::process::id()));
        let link = dir.join(STARTUP_NAME);
        let program = std::env::current_exe().unwrap();
        assert!(!repair_startup(&link, &program, false));
        assert!(!link.exists());
        assert!(repair_startup(&link, &program, true));
        assert_eq!(startup_args(&link, &program).as_deref(), Some(STARTUP));
        let wrong_target = dir.join("old-smooth.exe");
        assert!(!repair_startup(&link, &wrong_target, false));
        assert_eq!(startup_args(&link, &program).as_deref(), Some(STARTUP));
        apps::write_link(&link, &program.to_string_lossy(), "--try", "Smooth Pro").unwrap();
        assert!(!repair_startup(&link, &program, false));
        assert!(repair_startup(&link, &program, true));
        assert_eq!(startup_args(&link, &program).as_deref(), Some(STARTUP));
        apps::write_link(&link, &program.to_string_lossy(), "", "Smooth Pro").unwrap();
        assert!(repair_startup(&link, &program, false));
        assert_eq!(startup_args(&link, &program).as_deref(), Some(STARTUP));
        std::fs::remove_file(&link).unwrap();
        std::fs::remove_dir(dir).unwrap();
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
}
