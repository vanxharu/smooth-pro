//! The program: one thread that waits, hears what happened, changes the state and repaints
//! what the change touched. Between events it sleeps.
use crate::icons::FACE;
use crate::jobs::{self, Link, Loader, Msg};
use crate::overlay::{in_the_middle, Overlay, Panel, Scene, Shown, Side, Slot};
use crate::state::*;
use crate::surface::{Place, Poke, LEAP};
use crate::update::Answer;
use crate::views::topic;
use crate::win::{self, Call, Ev};
use smooth_compose::{Bitmap, Gfx};
use smooth_core::agents::{Agent, Phase};
use smooth_core::color::{Color, Palette};
use smooth_core::config::{Agents, Config, Edge, Hide, Island, Lang, MotionSpeed, MotionStyle, Seat, Theme};
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::release::{Memory, News, Version};
use smooth_core::stash::StashKind;
use smooth_core::store::{self, KeptTimer};
use smooth_core::tray_menu::{self, Foreground, MenuFocus};
use smooth_core::usage::{self, Turn};
use smooth_core::{rect, Rect};
use smooth_motion::{Motion, Speed, Style};
use smooth_platform as os;
use smooth_platform::{audio, keys, media, net, notify, power, taskbar, tray, util, wins};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Things that happen at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    Minute,
    TrayClock,
    TrayAlert,
    InputLanguage,
    Second,
    Stats,
    /// Something the pill shows has run out.
    Pill,
    Windows,
    /// Is anything covering a screen?
    Look,
    Cover,
    Explorer,
    Tip,
    /// The pointer left a preview.
    Unhover,
    /// Nothing has come of what was started.
    Passing,
    /// Put what was chosen where the user was writing.
    Paste,
    /// The picture of a screenshot reaches the pill.
    Land,
    /// What is being dragged hangs straight again.
    Level,
    Reveal,
    /// Is the window on the pointer still wanted there?
    Haul,
    /// Track the press across gaps in the bar or scroll to more rows in Settings.
    TileDrag,
    /// Icons of what is being started hop again.
    Hop,
    Switcher,
    Apps,
    Files,
    Towns,
    Rescan,
    Weather,
    Calendars,
    Github,
    Limits,
    Claude,
    Agents,
    /// Is there a new version?
    Update,
    /// What an update has left behind can go.
    Clean,
    Save,
    Restyle,
    Blur,
    Preview,
    Found,
    Maximized,
    Display,
    Trim,
    /// The second click of a double click on a tray icon did not come.
    TrayClick,
    /// Give a tray app time to take focus or finish exiting.
    TrayMenu,
}

struct TrayMenu {
    window: isize,
    pid: u32,
    input: isize,
    focus: MenuFocus,
}

/// After this many failures the taskbar comes back while we keep trying.
const GIVE_BACK: u32 = 3;
/// How long a login code is offered.
const CODE: Duration = Duration::from_secs(45);
/// Avoid entering or leaving Game mode during a transient fullscreen transition.
const GAME_SETTLE: Duration = Duration::from_millis(300);
/// How often to look for a new version, in milliseconds.
const LOOK: u64 = 6 * 60 * 60_000;

/// What must be written to disk.
#[derive(Default)]
pub struct Unsaved {
    pub config: bool,
    pub todos: bool,
    pub own: bool,
    pub stash: bool,
    pub screen: bool,
}

/// Something is being started. Until its window comes, the keyboard stays where it was, and that may be
/// with us. Windows lets the new window have it only sometimes: not after the next key, and that is
/// already the release of Enter; and not if a program hands the work to a copy that is running, as browsers do.
struct Passing {
    /// Who had the keyboard at the start, and who gets it back if nothing comes.
    holder: isize,
    before: isize,
    /// The windows that were open then.
    known: Vec<isize>,
}

pub struct Services {
    pub audio: Sender<audio::Cmd>,
    pub media: Sender<media::Cmd>,
    pub net: Sender<net::Cmd>,
    pub notes: Sender<notify::Cmd>,
    pub light: Sender<power::Cmd>,
    pub stats: Sender<(Option<bool>, String)>,
    pub clips: Sender<()>,
    pub loader: Loader,
}

/// How it was started.
#[derive(Clone, Copy, Default)]
pub struct Run {
    /// Beside the Windows taskbar: no keys taken, nothing hidden.
    pub trial: bool,
    /// Never take the keyboard; for automatic checks.
    pub hands_off: bool,
    /// Only on these screens: the first is bit 0. None of them means whatever the settings say.
    pub screens: u32,
}

pub struct App {
    pub gfx: Rc<Gfx>,
    pub st: State,
    pub motion: Motion,
    pub run: Run,
    pub link: Link,
    rx: Receiver<Msg>,
    host: isize,
    /// The real shell taskbar, distinct from our notification-area host.
    explorer: Option<isize>,
    pub to: Services,
    pub screens: Vec<Overlay>,
    pub shown: Shown,
    pub dirty: u32,
    timers: Vec<(Tick, Instant)>,
    pub unsaved: Unsaved,
    lister: wins::Lister,
    walls: crate::style::Wallpapers,
    wall_request: u64,
    limits_request: u64,
    claude_request: u64,
    file_accounts: Vec<usage::Plan>,
    /// How full each limit was at the last look: account, limit, length.
    used_up: HashMap<(String, String, i64), f32>,
    /// When T3 Code last wrote something.
    agents_at: Option<(u64, std::time::SystemTime)>,
    // The pointer and the keyboard.
    pub hover: Option<(isize, Slot, Option<Place>)>,
    /// Where it is, on which input window.
    pub pointer: Option<(isize, f32, f32)>,
    /// Where the last event had it, on the desktop.
    pub last: (i32, i32),
    /// Cursor position when the switcher opened; hover selection waits until it moves.
    pub switch_cursor: Option<(i32, i32)>,
    /// Parts of a wheel step not used yet.
    pub turned: i32,
    pub grab: crate::input::Grab,
    pub focus_tray: bool,
    pub focus: Option<(isize, Slot, Place)>,
    /// What the place with the focus is called.
    pub focus_name: String,
    /// The panel was opened by pointing, so it leaves with the pointer and never takes the keyboard.
    pub soft: bool,
    /// Whose keyboard it was before a panel took it.
    before: isize,
    active: bool,
    tray_menu: Option<TrayMenu>,
    passing: Option<Passing>,
    // The world outside.
    /// Screens covered by something that is full screen, and those where a window reaches the bar.
    pub covered: Vec<isize>,
    reached: Vec<isize>,
    /// The screen where the pointer called the bar back.
    pub revealed: Option<isize>,
    pub game: bool,
    game_candidate: Option<(bool, Instant)>,
    visible: bool,
    listening: bool,
    used: (String, i64),
    /// The last notification shown, and when.
    said: (String, Instant),
    /// How many times in a row the screens could not be set up.
    failed: u32,
    pub tray_click: Option<(isize, u32, Instant)>,
    /// Apps being started, how many windows each had before, and how many hops are left.
    starting: Vec<(String, usize, u32)>,
    pub switch_all: Vec<isize>,
    // What was copied; see `clips`.
    pub pasting: Option<crate::clips::Pasting>,
    pub flight: Option<crate::clips::Flight>,
    pub shots: smooth_core::stash::ShotOffers,
    /// The last version of a screenshot that is being drawn on.
    pub sketch: Option<u64>,
    /// What is being dragged into another program.
    pub taking: Option<crate::clips::Taking>,
    /// Bring what is selected into view after the next painting.
    pub reveal: bool,
    apps_at: Option<Instant>,
    /// How long to wait before each further look at them, the next one last.
    apps_again: Vec<u64>,
    /// About updates, from one run to the next.
    memory: Memory,
    /// The pins the order of the apps was made for.
    pins_were: Vec<String>,
    quit: bool,
}

pub fn file(name: &str) -> PathBuf {
    util::data_dir().join(name)
}

impl App {
    pub fn new(run: Run) -> Result<App> {
        let _ = std::fs::create_dir_all(util::data_dir());
        let cfg = Config::load(&file("config.toml"));
        let look = util::system_look();
        win::register()?;
        let host = win::host()?;
        let (link, rx) = Link::new(host);
        let gfx = Gfx::new()?;
        gfx.shared.set_family(&cfg.look.font);
        let mut st = State::new(cfg, look);
        st.user = util::user_name();
        if st.cfg.tray.language {
            st.keyboards.refresh(wins::foreground(), true);
        }
        st.todos = store::load(&file("todos.json"));
        st.own = store::load(&file("events.json"));
        st.stash = store::load(&file("stash.json"));
        st.screen = store::load(&file("screen.json"));
        st.battery = power::battery();
        let startup_restored = !run.trial && !run.hands_off && crate::install::restore_autostart(st.cfg.general.start_with_windows);
        st.autostart = startup_restored || crate::install::autostart();
        let to = Services {
            audio: audio::start(link.post(Msg::Sound)),
            media: media::start(link.post(Msg::Track), link.post(Msg::Players)),
            net: net::start(link.post(Msg::Net)),
            notes: notify::start(link.post(Msg::Notes)),
            light: power::brightness(link.post(Msg::Screens)),
            stats: jobs::stats(&link),
            clips: jobs::clips(&link),
            loader: Loader::new(&link),
        };
        let mut a = App {
            gfx,
            st,
            motion: Motion::default(),
            run,
            link,
            rx,
            host,
            explorer: None,
            to,
            screens: vec![],
            shown: Shown::default(),
            dirty: topic::ALL,
            timers: vec![],
            unsaved: Unsaved::default(),
            lister: wins::Lister::default(),
            walls: HashMap::new(),
            wall_request: 0,
            used_up: HashMap::new(),
            limits_request: 0,
            claude_request: 0,
            file_accounts: Vec::new(),
            agents_at: None,
            hover: None,
            pointer: None,
            last: (0, 0),
            switch_cursor: None,
            turned: 0,
            grab: crate::input::Grab::None,
            focus_tray: false,
            focus: None,
            focus_name: String::new(),
            soft: false,
            before: 0,
            passing: None,
            active: false,
            tray_menu: None,
            covered: vec![],
            reached: vec![],
            revealed: None,
            game: false,
            game_candidate: None,
            visible: true,
            listening: false,
            used: (String::new(), util::now()),
            said: (String::new(), Instant::now()),
            failed: 0,
            tray_click: None,
            starting: vec![],
            switch_all: vec![],
            pasting: None,
            flight: None,
            shots: Default::default(),
            sketch: None,
            taking: None,
            reveal: false,
            apps_at: None,
            apps_again: vec![],
            memory: store::load(&crate::update::memory_file()),
            pins_were: vec![],
            quit: false,
        };
        a.tidy();
        if startup_restored && !a.st.cfg.general.start_with_windows {
            a.set(|c| c.general.start_with_windows = true);
        }
        a.look();
        a.windows();
        a.build()?;
        a.take_over();
        // A maximised app or a full-screen game may already be open at sign-in.
        a.look_around();
        a.bind_keys();
        // Everything else arrives while the bar is already there.
        wins::watch(a.link.post(Msg::Windows));
        os::privacy::watch(a.link.post(Msg::InUse));
        os::apps::watch(a.link.post(|()| Msg::AppsChanged));
        a.refresh_apps();
        a.wallpaper();
        a.power();
        let now = Instant::now();
        for t in [Tick::Minute, Tick::Weather, Tick::Calendars, Tick::Github, Tick::Limits, Tick::Agents] {
            a.at(t, now);
        }
        a.after(Tick::Look, 500);
        a.arrived();
        if !a.st.cfg.general.welcomed && !run.hands_off {
            a.open(What::Welcome(0), None, None);
        }
        Ok(a)
    }

    // Time.

    /// Do this at `when`; an earlier appointment is kept.
    pub fn at(&mut self, t: Tick, when: Instant) {
        match self.timers.iter_mut().find(|x| x.0 == t) {
            Some(x) => x.1 = x.1.min(when),
            None => self.timers.push((t, when)),
        }
    }
    pub fn after(&mut self, t: Tick, ms: u64) {
        self.at(t, Instant::now() + Duration::from_millis(ms));
    }
    /// Do this `ms` from now, however often it was asked for before.
    pub fn later(&mut self, t: Tick, ms: u64) {
        self.cancel(t);
        self.after(t, ms);
    }
    pub fn cancel(&mut self, t: Tick) {
        self.timers.retain(|x| x.0 != t);
    }
    pub fn waiting(&self, t: Tick) -> bool {
        self.timers.iter().any(|x| x.0 == t)
    }

    pub fn main_loop(&mut self) {
        while !self.quit {
            let next = self.settle();
            // The compositor sends what was changed from inside `GetMessageW`. Waiting in any
            // other way, however similar, leaves its changes lying around until something else happens.
            unsafe {
                let mut m = MSG::default();
                let due = next.is_some_and(|t| t <= Instant::now());
                if !due {
                    let ms = next.map_or(60_000, |t| t.saturating_duration_since(Instant::now()).as_millis().min(60_000) as u32 + 1);
                    SetTimer(Some(util::hwnd(self.host)), 1, ms, None);
                    if !GetMessageW(&mut m, None, 0, 0).as_bool() {
                        self.quit = true;
                    }
                    // Without this the key that wakes us up types nothing.
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    if m.message == WM_QUIT {
                        self.quit = true;
                    }
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
            while let Some(e) = win::next() {
                self.event(e);
            }
            self.link.awake();
            while let Ok(m) = self.rx.try_recv() {
                self.message(m);
            }
            let now = Instant::now();
            let due: Vec<Tick> = self.timers.iter().filter(|t| t.1 <= now).map(|t| t.0).collect();
            for t in due {
                self.cancel(t);
                self.tick(t);
            }
        }
        self.leave();
    }

    /// Repaint what changed and find out when something happens next.
    fn settle(&mut self) -> Option<Instant> {
        if self.dirty != 0 {
            self.aside();
            let dirty = std::mem::take(&mut self.dirty);
            self.refresh(dirty);
        }
        let now = Instant::now();
        let mut next = None::<Instant>;
        for s in &mut self.screens {
            if let Some(t) = s.tick(now) {
                next = Some(next.map_or(t, |n| n.min(t)));
            }
        }
        self.timers.iter().map(|t| t.1).chain(next).min()
    }

    fn refresh(&mut self, dirty: u32) {
        let mut failed = false;
        for s in &mut self.screens {
            failed |= s.refresh(&self.st, self.motion, &self.shown, dirty).is_err();
        }
        // The graphics device can be taken away at any time: a driver update, a crash, sleep.
        if failed && self.gfx.recover() {
            self.restyle();
            for s in &mut self.screens {
                let _ = s.refresh(&self.st, self.motion, &self.shown, topic::ALL);
            }
        }
        let wanted: Vec<String> = self.st.wanted.borrow_mut().drain().collect();
        self.take_off();
        if std::mem::take(&mut self.reveal) {
            if let Some((n, slot)) = self.front() {
                let _ = self.screens[n].with(&self.st, self.motion, slot, |cx, s| {
                    let what = s.what.clone();
                    s.page.reveal(cx, &what)
                });
            }
        }
        if !wanted.is_empty() {
            self.thin_out();
        }
        for k in wanted {
            // Remember that it is on its way, or it would be asked for with every repaint.
            if self.st.icons.borrow_mut().insert(k.clone(), None).is_none() {
                self.to.loader.load(k);
            }
        }
        self.check_focus();
        win::set_pan_area(self.pan_area());
        self.demand();
        crate::uia::publish(self);
    }

    /// Start and stop whatever costs something, depending on what is on show.
    fn demand(&mut self) {
        let bar = self.visible && !self.game && self.screens.iter().any(|s| s.side == Side::Here);
        let widget = match self.shown.panel.as_ref().map(|p| &p.what) {
            Some(What::Widget(i)) => Some(*i),
            _ => None,
        };
        let measured = |i: &Island| matches!(i, Island::Memory | Island::Cpu | Island::Disk | Island::Network);
        let stats = matches!(self.panel(), Some(What::Settings(Page::Widgets)))
            || widget.is_some_and(|i| measured(&i))
            || bar && self.screens.iter().any(|s| Island::ALL.iter().any(|i| measured(i) && self.st.shows_on(s.m.id, *i)));
        if stats && !self.waiting(Tick::Stats) {
            // Real numbers as soon as possible: the processor's load needs two looks.
            self.after(
                Tick::Stats,
                if self.st.cpu.len() < 2 {
                    250
                } else if widget.is_some() {
                    1000
                } else {
                    u64::from(self.st.cfg.bar.widgets.interval) * 1000
                },
            );
        } else if !stats {
            self.cancel(Tick::Stats);
        }
        if bar && self.st.cfg.tray.clock && self.st.cfg.tray.seconds {
            if !self.waiting(Tick::TrayClock) {
                let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().subsec_millis();
                self.after(Tick::TrayClock, 1005 - millis as u64);
            }
        } else {
            self.cancel(Tick::TrayClock);
        }
        // The second hand: a running timer, or a song that is being looked at.
        let home = self.shown.panel.as_ref().is_some_and(|p| p.what == What::Home);
        let playing = self.st.track.as_ref().is_some_and(|t| t.playing);
        let running = self.st.timer.as_ref().filter(|t| t.paused.is_none()).map(|t| t.left());
        if let Some(left) = running {
            let ms = left.subsec_millis() as u64 + 2;
            self.after(Tick::Second, if ms > 990 || left.is_zero() { 1 } else { ms });
        } else if playing
            && (home || self.panel() == Some(&What::Widget(Island::Media)) || bar && self.st.cfg.bar.shows(Island::Media) && (self.st.cfg.bar.widgets.progress || self.st.cfg.bar.widgets.remaining))
        {
            self.after(Tick::Second, 1000);
        }
        // When does what the pill shows run out?
        let now = Instant::now();
        let ends = [self.st.volume_until, self.st.toast.as_ref().map(|t| t.until), self.st.code.as_ref().map(|c| c.until), self.st.shot.map(|s| s.until)];
        if let Some(t) = ends.into_iter().flatten().filter(|t| *t > now).min() {
            self.cancel(Tick::Pill);
            self.at(Tick::Pill, t);
        }
        let dance = self.visible && !self.game && playing && !self.motion.reduced && self.screens.iter().any(|s| s.has_wave());
        if dance != self.listening {
            self.listening = dance;
            if dance {
                audio::listen(self.link.post(Msg::Levels));
            } else {
                audio::stop_listening();
                for s in &self.screens {
                    s.levels(&[0.0; 5], Duration::from_millis(250));
                }
            }
        }
    }

    fn tick(&mut self, t: Tick) {
        match t {
            Tick::TrayClock => {
                self.st.now = util::local_now();
                self.dirty |= topic::SECONDS;
            }
            Tick::InputLanguage => self.refresh_keyboard(true),
            Tick::TrayAlert => {
                let now = Instant::now();
                self.st.tray_alerts.retain(|_, t| *t > now);
                if let Some(&due) = self.st.tray_alerts.values().min() {
                    self.after(Tick::TrayAlert, (due - now).as_millis() as u64 + 1);
                }
                self.dirty |= topic::TRAY;
            }
            Tick::Minute => {
                self.st.now = util::local_now();
                let before = self.st.scheduled;
                let r = &self.st.cfg.context;
                if before != r.dark_at((smooth_core::date::minutes(self.st.now) / 60) as u8, self.st.look.dark) {
                    self.look();
                    self.restyle();
                    self.wallpaper();
                }
                self.dirty |= topic::CLOCK | topic::AGENDA;
                self.power();
                if self.st.cfg.tray.bluetooth || self.st.cfg.bar.shows(Island::Bluetooth) {
                    let _ = self.to.net.send(net::Cmd::Devices);
                }
                self.screen_time();
                self.after(Tick::Minute, (60 - self.st.now.rem_euclid(60)) as u64 * 1000 + 20);
            }
            Tick::Second => {
                if self.st.timer.as_ref().is_some_and(|t| t.paused.is_none() && t.left().is_zero()) {
                    self.timer_done();
                }
                self.dirty |= topic::TIMER | if self.st.track.is_some() { topic::MEDIA } else { 0 };
            }
            Tick::Stats => {
                let top = match self.shown.panel.as_ref().map(|p| &p.what) {
                    Some(What::Widget(Island::Memory)) => Some(true),
                    Some(What::Widget(Island::Cpu)) => Some(false),
                    _ => None,
                };
                let _ = self.to.stats.send((top, self.st.cfg.bar.widgets.adapter.clone()));
            }
            Tick::Pill => {
                let now = Instant::now();
                if self.st.toast.as_ref().is_some_and(|t| t.until <= now) {
                    self.st.toast = None;
                }
                if self.st.code.as_ref().is_some_and(|c| c.until <= now) {
                    self.st.code = None;
                    if self.soft && self.panel() == Some(&What::Code) {
                        self.close(false);
                    }
                }
                self.shot_expires();
                self.dirty |= topic::PILL | topic::NOTES;
            }
            Tick::Paste => self.go_on_pasting(),
            Tick::Land => self.land(),
            Tick::Level => self.level(),
            Tick::Windows => {
                self.windows();
                self.look_around();
            }
            Tick::Passing => {
                if let Some(p) = self.passing.take() {
                    let ours = self.screens.iter().any(|s| s.input == p.holder);
                    if ours && wins::foreground() == p.holder && self.shown.panel.is_none() && wins::exists(p.before) {
                        wins::activate(p.before);
                    }
                }
            }
            Tick::Haul => self.haul(),
            Tick::TileDrag => self.track_tile_drag(),
            Tick::Look => {
                self.look_around();
                // Also covers switching layouts when Windows handles all key combinations.
                if self.visible && !self.game {
                    self.refresh_keyboard(false);
                    self.check_space();
                }
                self.after(Tick::Look, if self.game { 500 } else { 2000 });
            }
            Tick::Cover => {
                taskbar::cover();
                self.check_space();
            }
            Tick::Explorer => self.check_explorer(),
            Tick::Tip => self.show_tip(),
            Tick::Unhover => {
                if self.soft {
                    self.close(false);
                }
            }
            Tick::Reveal => {
                if let Some(s) = self.screens.iter().find(|s| s.side != Side::Here && !self.covered.contains(&s.m.id) && self.at_edge(s)) {
                    self.revealed = Some(s.m.id);
                    self.look_around();
                }
            }
            Tick::Hop => self.hop(),
            Tick::Switcher => self.open_switcher(),
            Tick::Apps => {
                self.apps_at = None;
                self.refresh_apps();
                if let Some(ms) = self.apps_again.pop() {
                    self.after(Tick::Apps, ms);
                }
            }
            Tick::Files => {
                let q = self.st.draft(Field::Search).trim().to_string();
                if self.st.cfg.search.files && q.chars().count() >= 2 {
                    jobs::files(&self.link, q);
                }
            }
            Tick::Towns => {
                let q = self.st.draft(Field::Town).trim().to_string();
                if q.chars().count() >= 2 {
                    jobs::towns(&self.link, &q);
                }
            }
            Tick::Rescan => {
                let cmd = match self.panel() {
                    Some(What::Quick(Quick::Wifi)) => net::Cmd::Scan,
                    Some(What::Quick(Quick::Bluetooth)) => net::Cmd::Devices,
                    _ => return,
                };
                let _ = self.to.net.send(cmd);
                self.after(Tick::Rescan, 10_000);
            }
            Tick::Weather => {
                if let Some(t) = &self.st.cfg.weather.town {
                    jobs::weather(&self.link, t);
                    self.after(Tick::Weather, 30 * 60_000);
                }
            }
            Tick::Calendars => {
                let urls = self.st.cfg.feeds.calendars.clone();
                if !urls.is_empty() {
                    jobs::calendars(&self.link, urls);
                    self.after(Tick::Calendars, 30 * 60_000);
                }
            }
            Tick::Github => {
                if !self.st.cfg.feeds.github.is_empty() {
                    jobs::github(&self.link, &self.st.cfg.feeds.github);
                    self.after(Tick::Github, 60 * 60_000);
                }
            }
            Tick::Limits => {
                self.limits_request = self.limits_request.wrapping_add(1);
                jobs::limits(&self.link, &self.st.cfg.ai, self.limits_request);
                self.after(Tick::Claude, 0);
                self.refresh_antigravity(false);
                self.after(Tick::Limits, if self.st.cfg.bar.shows(Island::Ai) { 60_000 } else { 600_000 });
            }
            Tick::Claude => {
                if !self.game {
                    self.claude_request = self.claude_request.wrapping_add(1);
                    jobs::claude(&self.link, self.claude_request);
                }
            }
            Tick::Agents if self.st.cfg.alerts.agents != Agents::Off => {
                let now = smooth_platform::agents::root().and_then(|r| smooth_platform::agents::stamp(&r));
                if now != self.agents_at {
                    self.agents_at = now;
                    jobs::agents(&self.link);
                }
                self.after(Tick::Agents, 2000);
            }
            Tick::Agents => {
                (self.agents_at, self.st.agents) = (None, None);
                self.dirty |= topic::APPS | topic::PILL;
            }
            Tick::Update => {
                if self.st.cfg.general.updates && !self.st.update.busy() {
                    crate::update::look(&self.link);
                    self.after(Tick::Update, LOOK);
                }
            }
            Tick::Clean if self.st.update.busy() => {}
            Tick::Clean => crate::update::clean(),
            Tick::Save => self.save(),
            Tick::Restyle => self.restyle(),
            Tick::Blur => self.wallpaper(),
            Tick::Preview => self.preview_tick(),
            Tick::Maximized => {
                self.st.maximized.clone_from(&self.st.pending_max);
                self.restyle();
            }
            Tick::Found => {
                self.st.editor.highlight = None;
                self.dirty |= topic::VIEW;
            }
            Tick::Display => self.rebuild(),
            Tick::Trim => {
                if self.shown.panel.is_none() {
                    self.thin_out();
                    self.gfx.trim();
                    util::give_back();
                }
            }
            Tick::TrayClick => self.tray_click = None,
            Tick::TrayMenu => self.tray_foreground(true),
        }
    }

    // What the system says.

    fn event(&mut self, e: Ev) {
        match e {
            Ev::Active(h, on) => {
                if !self.screens.iter().any(|s| s.input == h) {
                    return;
                }
                self.active = on;
                if self.tray_menu.is_some() {
                    self.tray_foreground(false);
                    return;
                }
                // Clicking anywhere else closes what is open.
                if !on && !self.soft && self.shown.panel.is_some() && !matches!(self.panel(), Some(What::Switcher | What::Welcome(_))) {
                    self.close(false);
                } else if !on {
                    self.close_menu();
                }
            }
            Ev::Shell(code, h) => self.shell(code, h),
            Ev::Clipboard => {
                if self.st.cfg.feeds.clipboard {
                    let _ = self.to.clips.send(());
                }
            }
            Ev::Settings(what) => {
                self.after(Tick::Minute, 0);
                self.after(Tick::InputLanguage, 80);
                // SPI_SETDESKWALLPAPER
                if what == 0x14 {
                    self.wallpaper();
                }
                let look = util::system_look();
                if look != self.st.look {
                    self.st.look = look;
                    self.look();
                    self.restyle();
                    self.wallpaper();
                }
                self.after(Tick::Display, 400);
            }
            Ev::Display => self.after(Tick::Display, 400),
            Ev::WorkArea => self.after(Tick::Look, 250),
            Ev::Resumed => {
                self.after(Tick::Display, 800);
                self.after(Tick::Minute, 0);
                for t in [Tick::Weather, Tick::Calendars, Tick::Github] {
                    self.later(t, 8000);
                }
                let _ = self.to.net.send(net::Cmd::Refresh);
            }
            Ev::Visible(on) => {
                self.screen_time();
                self.visible = on;
                if on {
                    self.after(Tick::Look, 250);
                }
                self.dirty |= topic::CLOCK;
            }
            Ev::Power => self.power(),
            // All our windows receive the same broadcast, including when our own tray requests icons.
            Ev::Explorer => self.after(Tick::Explorer, 100),
            Ev::Ending => {
                self.screen_time();
                self.save();
            }
            Ev::Call(Call::Quit) => self.quit(),
            Ev::Shortcut(key) => self.shortcut(key),
            Ev::Call(Call::Show) => self.open(What::Settings(Page::General), None, None),
            Ev::ClaudeChanged => self.after(Tick::Claude, 150),
            Ev::Drop(h, files, text) => self.dropped(h, files, text),
            Ev::Drag(h, at) => self.dragged(h, at),
            Ev::Ask(h, n, a) => self.asked(h, n, a),
            e => self.input(e),
        }
    }

    fn shell(&mut self, code: u32, h: isize) {
        const ACTIVATED: [u32; 2] = [4, 0x8004];
        const FLASH: u32 = 0x8006;
        const LANGUAGE: u32 = 8;
        if code == LANGUAGE {
            self.later(Tick::InputLanguage, 60);
            return;
        }
        if code == FLASH && self.pass_to(h) {
            return;
        }
        if code == FLASH {
            if h != self.st.active && self.st.attention.insert(h) {
                self.dirty |= topic::APPS;
                if let Some(id) = self.st.owner.get(&h).cloned() {
                    self.poke(&id, Poke::Hop(LEAP));
                }
            }
            return;
        }
        if ACTIVATED.contains(&code) {
            self.activated();
            for s in &self.screens {
                // A tray app's own popup must be free to appear over Quick settings.
                if !self.tray_menu.as_ref().is_some_and(|menu| menu.input == s.input) {
                    s.raise();
                }
            }
        }
        self.after(Tick::Windows, 40);
    }
    /// Something is about to be started: its window is to have the keyboard.
    pub fn expect(&mut self) {
        let known = self.st.wins.iter().filter(|w| !w.minimized).map(|w| w.hwnd).collect();
        let holder = wins::foreground();
        self.passing = Some(Passing { holder, before: self.before, known });
        // Started from the bar, the keyboard is with another program, where somebody may go on typing.
        let ours = self.screens.iter().any(|s| s.input == holder);
        self.later(Tick::Passing, if ours { 15_000 } else { 5000 });
        wins::let_forward();
    }
    /// This is the window that was started, or one that wants to come forward and may not.
    fn pass_to(&mut self, h: isize) -> bool {
        let Some(p) = self.passing.take() else { return false };
        self.cancel(Tick::Passing);
        // Somebody else has the keyboard by now, most likely the right one.
        let still = wins::foreground() == p.holder && h != p.holder;
        if still {
            wins::activate(h);
        }
        still
    }
    /// Let the icon of an app feel something, wherever it can be seen.
    pub fn poke(&mut self, id: &str, p: Poke) {
        for s in self.screens.iter_mut().filter(|s| s.side == Side::Here) {
            let _ = s.with(&self.st, self.motion, Slot::Bar(Island::Apps), |cx, s| s.page.poke(cx, id, p));
        }
    }
    /// The icon hops until the app has a new window, or it takes too long.
    pub fn starts(&mut self, id: &str) {
        let had = self.open_windows(id);
        self.starting.retain(|s| s.0 != id);
        // An app that is open already may only come to the front.
        self.starting.push((id.into(), had, if had > 0 { 2 } else { 8 }));
        self.later(Tick::Hop, 0);
    }
    fn open_windows(&self, id: &str) -> usize {
        self.st.tasks.iter().find(|t| t.id == id).map_or(0, |t| t.windows.len())
    }
    fn hop(&mut self) {
        let mut list = std::mem::take(&mut self.starting);
        list.retain_mut(|(id, had, left)| {
            let on = *left > 0 && self.open_windows(id) <= *had;
            if on {
                *left -= 1;
                self.poke(id, Poke::Hop(LEAP));
            }
            on
        });
        self.starting = list;
        let time = self.motion.hop();
        if !self.starting.is_empty() && !time.is_zero() {
            self.after(Tick::Hop, time.as_millis() as u64 + 40);
        }
    }
    /// Another window came to the front.
    fn refresh_keyboard(&mut self, force: bool) {
        if !self.st.cfg.tray.language && self.panel() != Some(&What::Keyboard) {
            return;
        }
        let mut h = wins::foreground();
        if self.screens.iter().any(|s| s.input == h) {
            h = self.before;
        }
        if h != 0 && self.st.keyboards.refresh(h, force) {
            self.dirty |= topic::KEYBOARD;
        }
    }

    fn activated(&mut self) {
        let h = wins::root_owner(wins::foreground());
        if self.screens.iter().any(|s| s.input == h) || h == 0 {
            return;
        }
        if self.st.active != h {
            self.screen_time();
            self.st.active = h;
            self.refresh_keyboard(false);
            self.st.attention.remove(&h);
            self.dirty |= topic::APPS;
        }
        self.used.0 = self.st.owner.get(&h).map(|k| self.st.button_key(k).to_string()).unwrap_or_default();
    }

    pub fn message(&mut self, m: Msg) {
        let st = &mut self.st;
        match m {
            Msg::Key(k) => self.key(k),
            Msg::Players(players) => {
                st.players = players;
                self.dirty |= topic::PLAYERS;
            }
            Msg::Track(t) => {
                let new = t.as_ref().and_then(|t| t.cover.clone());
                match new {
                    Some(p) => {
                        if !st.cover.as_ref().is_some_and(|c| std::sync::Arc::ptr_eq(&c.0, &p)) {
                            let tint = smooth_core::color::accent(&p.rgba());
                            st.cover = Some((p.clone(), Bitmap::new(p.w, p.h, p.bgra.clone()), tint));
                        }
                    }
                    None => st.cover = None,
                }
                st.track = t;
                self.dirty |= topic::MEDIA;
            }
            Msg::Levels(v) => {
                st.levels = v;
                for s in self.screens.iter().filter(|s| s.has_wave()) {
                    s.levels(&v, Duration::from_millis(60));
                }
            }
            Msg::Sound(s) => {
                // While a slider is being dragged it knows better.
                let mine = matches!(&self.grab, crate::input::Grab::Slide(Slide::Volume | Slide::App(_), ..));
                if !mine && st.sound != s {
                    st.sound = s;
                    self.dirty |= topic::SOUND;
                }
            }
            Msg::Net(n) => {
                if st.net != n {
                    st.net = n;
                    self.dirty |= topic::NET;
                }
            }
            Msg::Screens(v) => {
                if !matches!(&self.grab, crate::input::Grab::Slide(Slide::Brightness(_), ..)) {
                    st.screens = v;
                    self.dirty |= topic::SOUND;
                }
            }
            Msg::InUse(v) => {
                st.in_use = v;
                self.dirty |= topic::PRIVACY;
            }
            Msg::Notes(e) => self.notes(e),
            Msg::Tray(e) => self.tray(e),
            Msg::Windows(wins::Change::List) => self.after(Tick::Windows, 40),
            Msg::Windows(wins::Change::Foreground) => {
                self.tray_foreground(false);
                if self.game {
                    self.after(Tick::Look, 0);
                }
            }
            Msg::Windows(wins::Change::Moved) => self.after(Tick::Look, 60),
            Msg::Windows(wins::Change::Taskbar) => {
                if self.replacing_taskbar() {
                    taskbar::cover();
                    self.after(Tick::Explorer, 100);
                }
            }
            Msg::Stats(s, top) => {
                st.cpu.push_back(s.cpu);
                st.ram.push_back(s.mem_used as f32 / s.mem_total.max(1) as f32);
                if st.ram.len() > 60 {
                    st.ram.pop_front();
                }
                let widgets = &st.cfg.bar.widgets;
                let trigger = |active: bool, load: f32, limit: u8| load * 100.0 >= limit as f32 - if active { 3.0 } else { 0.0 };
                st.cpu_hot = trigger(st.cpu_hot, s.cpu, widgets.cpu_threshold);
                st.ram_hot = trigger(st.ram_hot, *st.ram.back().unwrap(), widgets.memory_threshold);
                st.traffic.push_back((s.down as f32, s.up as f32));
                while st.cpu.len() > 60 {
                    st.cpu.pop_front();
                }
                while st.traffic.len() > 60 {
                    st.traffic.pop_front();
                }
                st.stats = s;
                if let Some(t) = top {
                    st.top = t;
                }
                self.dirty |= topic::STATS;
            }
            Msg::Copied(c) => self.copied(c),
            Msg::Dragged => self.drag_on(),
            Msg::Taken(yes) => self.taken(yes),
            Msg::Icon(k, p) => {
                // Whatever is still in use will be asked for again.
                if st.icons.borrow().len() > 500 {
                    st.icons.borrow_mut().retain(|k, _| k.starts_with("tray:"));
                }
                st.icons.borrow_mut().insert(k, p.map(|p| Bitmap::new(p.w, p.h, p.bgra)));
                self.dirty |= topic::ICONS;
            }
            Msg::Apps(v) => {
                if st.apps == v {
                    return;
                }
                let gone: Vec<String> = st.apps.iter().map(|a| a.id.clone()).filter(|id| !v.iter().any(|a| a.id == *id)).collect();
                if !gone.is_empty() {
                    let mut icons = st.icons.borrow_mut();
                    for id in &gone {
                        icons.remove(id);
                    }
                    self.dirty |= topic::ICONS;
                }
                st.apps = v;
                self.mend_pins();
                self.windows();
                self.refresh_search();
                self.dirty |= topic::APPS | topic::SEARCH;
            }
            Msg::AppsChanged => {
                self.apps_changed(1200);
            }
            Msg::Uninstalled(_, name, Err(e)) => self.say(&format!("{}: {name}", tr("That did not work")), &e),
            Msg::Uninstalled(id, name, Ok(())) => {
                st.apps.retain(|a| a.id != id);
                st.icons.borrow_mut().remove(&id);
                let start = st.cfg.bar.start_pins.clone().filter(|v| v.contains(&id));
                let bar = Some(st.pins().to_vec()).filter(|v| v.contains(&id));
                if start.is_some() || bar.is_some() {
                    let without = |v: Vec<String>| v.into_iter().filter(|p| *p != id).collect::<Vec<_>>();
                    let (start, bar) = (start.map(without), bar.map(without));
                    self.set(|c| {
                        c.bar.start_pins = start.or(c.bar.start_pins.take());
                        c.bar.pins = bar.or(c.bar.pins.take());
                    });
                }
                self.windows();
                self.refresh_search();
                self.dirty |= topic::APPS | topic::SEARCH | topic::ICONS;
                // Its shortcut may go a moment later, so rescan once it has settled.
                self.apps_changed(2000);
                self.say(&tr("{} is uninstalled").replace("{}", &name), "");
            }
            Msg::Pins(v) => {
                st.taskbar_pins = v.iter().map(|p| p.id.clone()).collect();
                st.shortcuts = v;
                self.mend_pins();
                self.windows();
            }
            Msg::Name(exe, name) => {
                st.names.insert(exe, name);
                self.dirty |= topic::APPS | topic::STATS;
            }
            Msg::Recent(v) => {
                st.recent = v;
                self.dirty |= topic::SEARCH;
            }
            Msg::Files(q, v) => {
                if st.draft(Field::Search).trim() == q {
                    st.results.retain(|h| !matches!(h.icon, IconRef::File(_)));
                    st.results.extend(v.iter().map(crate::search::file_hit));
                    crate::search::sort(&mut st.results);
                    self.dirty |= topic::SEARCH;
                }
            }
            Msg::Weather(w) => match w {
                Some(w) => {
                    st.weather = Some(w);
                    self.dirty |= topic::WEATHER;
                }
                // Perhaps there is no network yet.
                None => self.later(Tick::Weather, 60_000),
            },
            Msg::Towns(v) => {
                st.towns = v;
                self.dirty |= topic::VIEW;
            }
            Msg::Events(v) => {
                st.events = v;
                self.dirty |= topic::AGENDA;
            }
            Msg::Github(v) => {
                st.github = v;
                self.dirty |= topic::GITHUB;
            }
            Msg::Limits(request, accounts, found) => {
                if request != self.limits_request {
                    return;
                }
                if st.found != found {
                    st.found = found;
                    self.dirty |= topic::LIMITS;
                }
                self.file_accounts = accounts;
                self.limits();
            }
            Msg::Claude(request, reading) => {
                if request != self.claude_request {
                    return;
                }
                let changed = st.claude != reading;
                if st.claude_check == Check::Busy {
                    st.claude_check = if changed && reading.plan().is_some() { Check::Idle } else { Check::Same };
                    self.dirty |= topic::LIMITS;
                } else if changed {
                    st.claude_check = Check::Idle;
                }
                if changed {
                    st.claude = reading;
                    self.dirty |= topic::LIMITS;
                    self.limits();
                }
            }
            Msg::Antigravity(generation, result) => {
                if st.antigravity.finish(generation, result) {
                    self.dirty |= topic::LIMITS;
                    self.limits();
                }
            }
            Msg::Release(a) => self.newest(a),
            Msg::Fetched(v) => {
                if st.update.busy() {
                    st.update.stage = Stage::Fetching(v);
                    self.dirty |= topic::UPDATE;
                }
            }
            Msg::Updated(Ok(())) => {
                st.update.stage = Stage::Ready;
                self.dirty |= topic::UPDATE;
                self.keep_timer();
                self.quit();
            }
            Msg::Updated(Err(e)) => {
                if self.panel() != Some(&What::Update) {
                    self.say(tr("That did not work"), &e);
                }
                self.st.update.stage = Stage::Failed(e);
                self.dirty |= topic::UPDATE;
            }
            Msg::Agents(now) => {
                if now != st.agents {
                    self.agents(now);
                }
            }
            Msg::Wallpaper(request, small, accent, blurred) => {
                if request != self.wall_request {
                    return;
                }
                st.wallpaper = Some(Bitmap::new(small.w, small.h, small.bgra));
                self.walls = blurred.into_iter().map(|(id, p)| (id, Bitmap::new(p.w, p.h, p.bgra))).collect();
                let accent = accent.unwrap_or(smooth_core::color::rgb(0x7aa2f7));
                let glass = !self.walls.is_empty();
                if accent != st.accent || glass {
                    st.accent = accent;
                    self.look();
                    self.restyle();
                }
                self.dirty |= topic::WALL;
            }
            Msg::Wallpapers(v) => {
                st.wallpapers = v;
                self.dirty |= topic::WALL;
            }
            Msg::PresetFile(result) => {
                match result {
                    Ok(Some(p)) => {
                        self.st.editor.tab = crate::editor::Tab::Presets;
                        self.open(What::Settings(Page::Look), None, None);
                        self.preview(&p, smooth_core::preset::Parts { appearance: true, layout: self.st.editor.parts.layout, groups: false });
                        self.st.editor.message = tr("Imported preset").into();
                    }
                    Ok(None) => self.st.editor.message = tr("Preset exported").into(),
                    Err(()) => self.st.editor.message = tr("Cannot read or write this preset").into(),
                }
                self.dirty |= topic::VIEW;
            }
            Msg::ProfileLink(key, Some(path)) => self.set(move |c| {
                let group = &mut c.bar.grouping;
                let previous = group.links.insert(key, path.clone());
                if let (Some(old), Some(pins)) = (previous, &mut c.bar.pins) {
                    for p in pins.iter_mut().filter(|p| **p == old) {
                        p.clone_from(&path);
                    }
                }
            }),
            Msg::ProfileLink(_, None) => self.say(tr("Profile shortcut"), tr("Choose a shortcut for this profile.")),
            Msg::ChosenIcon(id, path) => self.set(move |c| {
                c.bar.icons.insert(id.clone(), path.clone());
            }),
            Msg::Picked(p) => self.picked(p),
        }
    }

    // The desktop around.

    /// Everything about how it looks: language, colours, motion.
    pub fn look(&mut self) {
        let (cfg, sys) = (&self.st.cfg, self.st.look);
        smooth_core::i18n::set_language(match cfg.general.language {
            Lang::Auto => sys.language,
            selected => selected,
        });
        self.st.scheduled = cfg.context.dark_at((smooth_core::date::minutes(self.st.now) / 60) as u8, sys.dark);
        let preset = self.st.scheduled_preset();
        let dark = match preset.map_or(cfg.look.theme, |p| p.theme) {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::Auto => sys.dark,
        };
        let accent = match preset.map_or(cfg.look.accent.as_str(), |p| p.accent.as_str()) {
            "windows" => sys.accent.map(|c| smooth_core::color::readable(smooth_core::color::rgb(c))),
            c => Color::parse(c),
        };
        let accent = accent.unwrap_or(self.st.accent);
        self.motion = Motion {
            style: if cfg.look.style == MotionStyle::Calm { Style::Calm } else { Style::Springy },
            speed: match cfg.look.speed {
                MotionSpeed::Relaxed => Speed::Relaxed,
                MotionSpeed::Normal => Speed::Normal,
                MotionSpeed::Snappy => Speed::Snappy,
            },
            reduced: !sys.animations,
        };
        self.st.pal = Palette::new(dark, accent, preset.map_or(cfg.look.tint, |p| p.tint));
    }
    pub fn restyle(&mut self) {
        if self.screens.iter_mut().any(|s| s.restyle(&self.st, self.motion, &self.walls).is_err()) {
            // The compositor may have been reset during a live preview.
            self.after(Tick::Display, 400);
            self.failed = self.failed.max(1);
        }
        self.dirty = topic::ALL;
    }
    pub fn wallpaper(&mut self) {
        self.wall_request = self.wall_request.wrapping_add(1);
        let mut levels = std::collections::BTreeSet::new();
        use smooth_core::appearance::Scope;
        for s in &self.screens {
            for scope in [Scope::Taskbar, Scope::Panels, Scope::Start, Scope::Home, Scope::Menu, Scope::Settings].into_iter().chain(self.st.surfaces().tiles.keys().copied().map(Scope::Tile)) {
                let finish = self.st.finish(scope, s.m.id);
                if self.st.material(&finish) == smooth_core::config::Glass::Wallpaper {
                    levels.insert(finish.blur.unwrap_or(9));
                }
            }
        }
        let v = if levels.is_empty() { vec![] } else { self.screens.iter().map(|s| (s.m.id, s.m.x, s.m.y, s.m.w, s.m.h)).collect() };
        let main = self.screens.first().map_or((0, 0), |s| (s.m.x + s.m.w / 2, s.m.y + s.m.h / 2));
        jobs::wallpaper(&self.link, self.wall_request, main, v, levels);
    }

    fn monitors(&self) -> Vec<util::Monitor> {
        let all = util::monitors();
        match self.run.screens {
            0 if self.st.cfg.bar.all_screens => all,
            0 => all.into_iter().take(1).collect(),
            bits => all.into_iter().enumerate().filter(|(n, _)| bits >> n & 1 == 1).map(|m| m.1).collect(),
        }
    }
    fn build(&mut self) -> Result<()> {
        let mut screens = Vec::new();
        self.st.displays = util::monitors().into_iter().map(crate::context::DisplayInfo::new).collect();
        for m in self.monitors() {
            let mut screen = Overlay::new(&self.gfx, &self.st, &m)?;
            // Only publish a screen after both base styles are usable.
            screen.restyle(&self.st, self.motion, &self.walls)?;
            screens.push(screen);
        }
        self.screens = screens;
        for s in &self.screens {
            crate::drop::accept(s.input);
        }
        self.st.monitor = self.screens.first().map_or(0, |s| s.m.id);
        self.st.main = self.st.monitor;
        let px = if self.screens.iter().any(|s| s.scale > 1.55) { 96 } else { 64 };
        if crate::icons::SIZE.swap(px, Relaxed) != px {
            self.st.icons.borrow_mut().retain(|k, _| k.starts_with("tray:"));
        }
        self.dirty = topic::ALL;
        Ok(())
    }
    /// Screens came, went or changed size.
    fn rebuild(&mut self) {
        let same = {
            let now = self.monitors();
            now.len() == self.screens.len() && now.iter().zip(&self.screens).all(|(a, b)| *a == b.m)
        };
        if same && self.failed == 0 {
            if self.gfx.recover() {
                self.restyle();
            }
            self.check_space();
            return;
        }
        self.cancel_design();
        self.start_over();
        let _ = self.to.light.send(power::Cmd::Refresh);
    }
    pub fn start_over(&mut self) {
        (self.shown, self.hover, self.pointer, self.focus, self.switch_cursor) = (Shown::default(), None, None, None, None);
        self.grab = crate::input::Grab::None;
        self.st.editor.sliding = false;
        self.st.arranging = None;
        self.cancel(Tick::TileDrag);
        self.gfx.recover();
        if self.build().is_ok() {
            let recover = self.failed >= GIVE_BACK;
            self.failed = 0;
            if recover {
                self.take_over();
            } else {
                self.reserve();
            }
        } else {
            self.after(Tick::Display, 2000);
            self.failed += 1;
            if self.failed == GIVE_BACK && !self.run.trial {
                // Nothing to show, so nobody should have to do without the real one.
                keys::stop();
                tray::stop();
                self.explorer = None;
                self.reserve();
                taskbar::give_back(Duration::ZERO);
            }
        }
        self.wallpaper();
        self.look_around();
    }

    fn take_keys(&self) {
        let g = &self.st.cfg.general;
        let on = !self.run.trial && self.failed < GIVE_BACK;
        keys::WIN.store(on && g.win_key, Relaxed);
        keys::ALT_TAB.store(on && g.alt_tab, Relaxed);
        keys::VOLUME.store(on && g.media_keys, Relaxed);
        // The list of Windows does the job when ours has nothing to show.
        let clips = g.clips_key && self.st.cfg.feeds.clipboard;
        keys::CLIPS.store(on && clips, Relaxed);
        if on && !self.game && (g.win_key || g.alt_tab || g.media_keys || clips) {
            keys::start(self.link.post(Msg::Key));
        } else {
            keys::stop();
        }
    }

    fn take_over(&mut self) {
        self.take_keys();
        if self.replacing_taskbar() {
            self.check_explorer();
        } else {
            self.explorer = None;
            self.reserve();
            if !self.run.trial {
                tray::stop();
                taskbar::give_back(Duration::ZERO);
                self.tray(tray::Event::Icons(Vec::new()));
            }
        }
    }

    fn replacing_taskbar(&self) -> bool {
        !self.run.trial && self.failed < GIVE_BACK && self.st.cfg.general.replace_taskbar
    }

    fn check_explorer(&mut self) {
        if !self.replacing_taskbar() {
            return;
        }
        let Some(explorer) = taskbar::explorer_bars().into_iter().next().map(util::id) else {
            self.after(Tick::Explorer, 2000);
            return;
        };
        let previous = self.explorer.replace(explorer);
        if previous != Some(explorer) {
            if previous.is_none() || !taskbar::hidden() {
                taskbar::hide();
            } else {
                taskbar::cover_again();
            }
            for s in &mut self.screens {
                s.forget_strip();
            }
            // Hide and reserve on the same worker in that order. Give Explorer a chance
            // to finish before our own tray starts forwarding requests to it.
            self.reserve();
            if previous.is_none() {
                taskbar::finish(Duration::from_millis(300));
                tray::start(self.link.post(Msg::Tray));
            }
        }
        self.after(Tick::Cover, 500);
    }

    fn check_space(&mut self) {
        if !self.visible || self.game || self.failed >= GIVE_BACK {
            return;
        }
        for s in &mut self.screens {
            s.check_space(&self.st);
        }
    }

    /// Keep maximised windows off the bar, or keep an eye on whether they reach it.
    fn reserve(&mut self) {
        let c = &self.st.cfg;
        wins::FOLLOW.store(c.bar.hide == Hide::Covered, Relaxed);
        let on = self.replacing_taskbar() && self.explorer.is_some() && c.bar.reserve_space && c.bar.hide == Hide::Never;
        for s in &mut self.screens {
            s.reserve(&self.st, on);
        }
    }

    pub fn refresh_apps(&mut self) {
        if self.apps_at.is_none_or(|t| t.elapsed().as_secs() > 600) {
            self.apps_at = Some(Instant::now());
            jobs::apps(&self.link);
        }
    }
    /// Look at the apps again in `ms`, and twice more: Windows takes some seconds to put a new shortcut into its own
    /// list, or to drop one, and does not say when it has.
    fn apps_changed(&mut self, ms: u64) {
        self.apps_at = None;
        self.apps_again = vec![10_000, 4000];
        self.later(Tick::Apps, ms);
    }
    fn refresh_search(&mut self) {
        if self.panel() != Some(&What::Start) {
            return;
        }
        let q = self.st.draft(Field::Search).to_string();
        if q.trim().is_empty() {
            return;
        }
        self.st.results = crate::search::refresh(&self.st, &q, &self.st.results);
        self.st.selected = self.st.selected.min(self.st.results.len().saturating_sub(1));
    }

    /// Exchange pins that cannot be started for the apps they stand for.
    fn mend_pins(&mut self) {
        let st = &mut self.st;
        let apps: Vec<(&str, &str)> = st.apps.iter().map(|a| (a.id.as_str(), a.target.as_str())).collect();
        let mend = |v: &[String]| smooth_core::tasks::mend(v, &st.shortcuts, &apps);
        let (bar, start) = (st.cfg.bar.pins.as_deref().map(mend), st.cfg.bar.start_pins.as_deref().map(mend));
        st.taskbar_pins = mend(&st.taskbar_pins);
        self.set(|c| (c.bar.pins, c.bar.start_pins) = (bar, start));
    }

    /// Read the list of windows and match them with apps.
    pub fn windows(&mut self) {
        let list = self.lister.list();
        if list != self.st.wins {
            self.dirty |= topic::APPS;
            if !self.switch_all.is_empty() {
                self.dirty |= topic::VIEW;
                self.switch_all.retain(|h| list.iter().any(|w| w.hwnd == *h));
                self.sync_switcher();
            }
        }
        self.st.wins = list;
        self.reproject();
        self.activated();
        if let Some(p) = &self.passing {
            if let Some(h) = self.st.wins.iter().find(|w| !w.minimized && !p.known.contains(&w.hwnd)).map(|w| w.hwnd) {
                self.pass_to(h);
            }
        }
    }
    /// Grouping and dragging use the same snapshot that painted the buttons.
    pub fn reproject(&mut self) {
        let st = &mut self.st;
        let list = &st.wins;
        let apps: Vec<(&str, &str)> = st.apps.iter().map(|a| (a.id.as_str(), a.target.as_str())).collect();
        let catalog = smooth_core::groups::Catalog { apps: &apps, shortcuts: &st.shortcuts, rules: &st.cfg.bar.grouping };
        let windows: Vec<_> = list.iter().map(|w| smooth_core::groups::Window { handle: w.hwnd, aumid: &w.aumid, exe: &w.exe }).collect();
        let groups = catalog.project(st.pins(), &windows, &st.groups);
        if st.cfg.bar.pins.is_none() && self.pins_were != groups.pins {
            smooth_core::tasks::pins_first(&mut st.order, &groups.pins);
            self.pins_were.clone_from(&groups.pins);
        }
        let tasks = groups.arrange(&mut st.order, &windows, &st.cfg.bar.hidden_apps, &st.cfg.bar.grouping.order);
        for id in groups.buttons.values().map(|b| &b.icon) {
            if id.contains(":\\") && !st.apps.iter().any(|a| a.id == *id) && !st.names.contains_key(id) {
                st.names.insert(id.clone(), util::file_stem(id));
                jobs::describe(&self.link, id.clone());
            }
        }
        if tasks != st.tasks || groups != st.groups {
            self.dirty |= topic::APPS;
        }
        st.attention.retain(|h| groups.owners.contains_key(h));
        st.owner.clone_from(&groups.owners);
        (st.groups, st.tasks) = (groups, tasks);
    }

    /// Step aside on screens where something covers everything; let go of the keys during games.
    pub fn look_around(&mut self) {
        let front = wins::foreground();
        let mut covered: Vec<isize> = vec![];
        let mut maximized = std::collections::HashSet::new();
        self.reached.clear();
        for s in &self.screens {
            let reaches = |w: &wins::Win| !w.minimized && wins::reaches(w.hwnd, s.m.id, s.area(&self.st));
            if self.st.cfg.bar.hide == Hide::Covered && self.st.wins.iter().any(reaches) {
                self.reached.push(s.m.id);
            }
            // What is in front on that screen decides, not only what has the keyboard.
            let top = self.st.wins.iter().find(|w| w.monitor == s.m.id && !w.minimized).map(|w| w.hwnd);
            if self.st.cfg.context.maximized && top.is_some_and(|hwnd| unsafe { IsZoomed(util::hwnd(hwnd)).as_bool() }) {
                maximized.insert(s.m.id);
            }
            if [Some(front), top].into_iter().flatten().any(|h| wins::fullscreen(h) == Some(s.m.id)) {
                covered.push(s.m.id);
            }
        }
        if self.st.pending_max != maximized {
            self.st.pending_max = maximized;
            self.later(Tick::Maximized, 350);
        }
        let detected_game = self.st.cfg.games.step_aside && !covered.is_empty() && {
            let exe = self.st.wins.iter().find(|w| w.hwnd == front).map(|w| w.exe.to_lowercase()).unwrap_or_default();
            let known = wins::likely_game_path(&exe) || self.st.cfg.games.exes.iter().any(|e| exe.ends_with(&e.to_lowercase())) || wins::listed_game(&exe);
            wins::fullscreen(front).is_some() && known || wins::game_running()
        };
        let candidate = self.game_candidate;
        let game = if detected_game == self.game {
            self.game_candidate = None;
            self.game
        } else if candidate.is_some_and(|(value, started)| value == detected_game && started.elapsed() >= GAME_SETTLE) {
            self.game_candidate = None;
            detected_game
        } else {
            if candidate.is_none_or(|(value, _)| value != detected_game) {
                self.game_candidate = Some((detected_game, Instant::now()));
            }
            self.game
        };
        if game != self.game {
            self.game = game;
            if game {
                self.close(false);
                self.pause_game_work();
                keys::stop();
            } else {
                self.take_keys();
                self.check_explorer();
                self.resume_game_work();
            }
            for s in &self.screens {
                s.vanish(game);
            }
            self.dirty |= topic::CLOCK;
        }
        if let Some(m) = self.revealed {
            // Shown by the pointer at the edge; hidden again once the pointer is elsewhere.
            let near = !covered.contains(&m) && self.screens.iter().any(|s| s.m.id == m && self.near(s));
            let busy = self.shown.panel.is_some() || self.shown.menu.is_some() || !matches!(self.grab, crate::input::Grab::None);
            if !near && !busy {
                self.revealed = None;
            } else {
                self.after(Tick::Look, 400);
            }
        }
        self.covered = covered;
        self.aside();
    }

    /// Suspend work that has no visible value while a game owns the screen.
    fn pause_game_work(&mut self) {
        for tick in [Tick::Stats, Tick::TrayClock, Tick::Weather, Tick::Calendars, Tick::Github, Tick::Limits, Tick::Claude, Tick::Agents, Tick::Update] {
            self.cancel(tick);
        }
    }

    /// Refresh paused data shortly after the game gives the desktop back.
    fn resume_game_work(&mut self) {
        if self.st.cfg.weather.town.is_some() {
            self.after(Tick::Weather, 1000);
        }
        if !self.st.cfg.feeds.calendars.is_empty() {
            self.after(Tick::Calendars, 1000);
        }
        if !self.st.cfg.feeds.github.is_empty() {
            self.after(Tick::Github, 1000);
        }
        if self.st.cfg.alerts.agents != Agents::Off {
            self.after(Tick::Agents, 1000);
        }
        if self.st.cfg.general.updates {
            self.after(Tick::Update, 1000);
        }
        self.after(Tick::Limits, 1000);
        self.demand();
    }
    /// Show as much of the bar on each screen as is wanted there.
    pub fn aside(&mut self) {
        for n in 0..self.screens.len() {
            let id = self.screens[n].m.id;
            let full = self.covered.contains(&id);
            self.screens[n].keep_off(&self.st, full);
            let s = &self.screens[n];
            let away = full || self.st.cfg.bar.hide == Hide::Always || self.reached.contains(&id);
            // It does not leave from under the pointer, except for something that is full screen.
            if away && !full && s.side == Side::Here && self.revealed.is_none() && self.near(s) {
                self.revealed = Some(id);
                self.after(Tick::Look, 400);
            }
            let s = &self.screens[n];
            let panel = self.shown.panel.as_ref().filter(|p| p.monitor == id).map(|p| in_the_middle(&p.what));
            let cargo = self.shown.cargo.as_ref().is_some_and(|c| s.concerns(c)) || self.taking.as_ref().is_some_and(|t| s.touches(t.size, t.at));
            let menu = self.shown.menu.as_ref().is_some_and(|p| p.monitor == id);
            // A screenshot preview can float above the pill while the other islands stay hidden.
            let shot = panel.is_some() && self.panel() == Some(&What::Shot);
            // Nor does the pill, while it is pointed at.
            let pointed = s.side == Side::Pill && matches!(self.hover, Some((w, Slot::Bar(Island::Pill), _)) if w == s.input);
            let side = Side::of(Scene {
                away,
                revealed: self.revealed == Some(id),
                used: panel == Some(false) && !shot || panel.is_none() && menu,
                middle: panel == Some(true) || cargo || self.shown.picker.as_ref().is_some_and(|p| p.monitor == id),
                news: self.st.cfg.bar.home_tile.popups_enabled() && (pointed || shot || self.news(full)),
            });
            if s.side != side {
                let from = self.along(&self.screens[n]);
                self.screens[n].step_aside(&self.st, self.motion, side, from);
                self.dirty |= topic::CLOCK;
            }
            if pointed {
                self.after(Tick::Look, 400);
            }
        }
    }
    /// Has the pill something to say that is worth coming out for? Over a video only the volume is.
    fn news(&self, full: bool) -> bool {
        let (st, now) = (&self.st, Instant::now());
        let secs = Duration::from_secs(st.cfg.alerts.seconds as u64);
        // A code is offered for longer than anyone wants the pill in the way.
        let code = st.code.as_ref().is_some_and(|c| c.until > now && (c.copied || c.until - now + secs > CODE));
        let shot = st.shot.is_some_and(|s| s.until > now);
        st.volume_until.is_some_and(|t| t > now) || !full && (shot || st.toast.as_ref().is_some_and(|t| t.until > now) || code)
    }
    /// Where the pointer is on the desktop. Automatic checks only pretend to have one.
    pub fn pointer(&self) -> (i32, i32) {
        if self.run.hands_off {
            self.last
        } else {
            util::cursor()
        }
    }
    /// How far the pointer is from the edge the bar is at, if it is on that screen.
    pub fn depth(&self, s: &Overlay) -> Option<i32> {
        let (x, y) = self.pointer();
        (util::monitor_at(x, y) == s.m.id).then_some(if self.st.edge(s.m.id) == Edge::Bottom { s.m.y + s.m.h - y } else { y - s.m.y })
    }
    /// Where along the bar the pointer is, if it is on that screen.
    fn along(&self, s: &Overlay) -> Option<f32> {
        let (x, y) = self.pointer();
        (util::monitor_at(x, y) == s.m.id).then(|| s.point(x - s.m.x, 0).0)
    }
    pub fn at_edge(&self, s: &Overlay) -> bool {
        self.depth(s).is_some_and(|d| (d as f32) <= (6.0 * s.scale).max(4.0))
    }
    fn near(&self, s: &Overlay) -> bool {
        self.depth(s).is_some_and(|d| (d as f32) < (crate::layout::strip(&self.st, s.ctx) + 18.0).max(80.0) * s.scale)
    }

    fn power(&mut self) {
        let b = power::battery();
        if b != self.st.battery {
            let old = self.st.on_battery();
            self.st.battery = b;
            let rule = &self.st.cfg.context;
            if old != self.st.on_battery() && (rule.battery_wallpaper || rule.battery_calm) {
                self.restyle();
                self.wallpaper();
            }
            self.dirty |= topic::POWER;
        }
    }
    /// Give the time since the last look to the app that was in front, unless nobody was there.
    fn screen_time(&mut self) {
        let now = util::now();
        let secs = now - self.used.1;
        self.used.1 = now;
        if self.visible && (1..=300).contains(&secs) && util::idle_seconds() < 180 && !self.used.0.is_empty() {
            let id = self.used.0.clone();
            self.st.screen.add(self.st.today(), &id, secs);
            self.unsaved.screen = true;
            self.after(Tick::Save, 60_000);
            self.dirty |= topic::SCREEN;
        }
    }

    // Panels.

    pub fn panel(&self) -> Option<&What> {
        self.shown.panel.as_ref().map(|p| &p.what)
    }
    /// The screen to open something on when nobody said which.
    pub fn here(&self) -> isize {
        let (x, y) = util::cursor();
        let m = util::monitor_at(x, y);
        if self.screens.iter().any(|s| s.m.id == m) {
            m
        } else {
            self.st.monitor
        }
    }
    pub fn screen(&self, id: isize) -> Option<&Overlay> {
        self.screens.iter().find(|s| s.m.id == id)
    }

    /// Open a panel. `from`: what it belongs to; found out when not given.
    pub fn open(&mut self, what: What, monitor: Option<isize>, from: Option<Rect>) {
        if !matches!(what, What::Settings(_)) && self.st.editor.previewing() {
            self.cancel_design();
        }
        self.st.arranging = None;
        self.clear_tray_menu();
        self.close_menu();
        self.cancel(Tick::Unhover);
        // A screen that has just lost its bar cannot show anything.
        let monitor = monitor.filter(|m| self.screen(*m).is_some()).unwrap_or_else(|| match &self.shown.panel {
            Some(p) => p.monitor,
            None => self.here(),
        });
        let island = match &what {
            What::Widget(Island::Ai) if self.st.cfg.bar.resource_cluster => Island::Memory,
            What::Widget(i) => *i,
            What::Overflow => Island::Tray,
            What::Calendar | What::Keyboard | What::Weather | What::Quick(_) => Island::Status,
            What::Start | What::Home if crate::overlay::grows_from(&self.st, &what).is_none() => Island::Apps,
            What::Windows(_) => Island::Apps,
            _ if !self.st.home_in_row() => Island::Status,
            _ => Island::Pill,
        };
        let from = from.or_else(|| {
            let s = self.screen(monitor)?;
            if !matches!(what, What::Overflow | What::Calendar | What::Keyboard) && (crate::overlay::grows_from(&self.st, &what).is_some() || crate::overlay::panel_owner(&what).is_none()) {
                return s.island(island).or_else(|| s.island(Island::Pill));
            }
            // Keyboard shortcuts and deeper Quick settings pages use the same button as a click.
            let target = match &what {
                What::Quick(_) => &What::Quick(Quick::Main),
                What::Home if island == Island::Apps => &What::Start,
                _ => &what,
            };
            let bar = s.surface(Slot::Bar(island)).or_else(|| s.surface(Slot::Bar(Island::Status))).or_else(|| s.surface(Slot::Bar(Island::Pill)))?;
            let button = bar.page.out.spots.iter().find(|b| matches!(&b.act, Act::Toggle(w) if w == target));
            Some(button.map_or(bar.rect, |b| b.r.offset(bar.rect.x, bar.rect.y)))
        });
        if matches!(self.panel(), Some(What::Settings(_))) {
            self.st.drafts.remove(&Field::FindSetting);
            self.st.editor.highlight = None;
        }
        let fresh = self.panel() != Some(&what);
        let was = std::mem::take(&mut self.soft);
        self.shown.panel = Some(Panel { what: what.clone(), monitor, from: from.unwrap_or(rect(0.0, 0.0, 0.0, 0.0)) });
        self.passing = None;
        self.shown.tip = None;
        self.st.monitor = monitor;
        self.focus = None;
        self.set_field(None);
        if fresh {
            self.st.switch_hover = None;
            self.switch_cursor = matches!(what, What::Switcher).then(|| self.pointer());
        }
        if fresh || was {
            self.prepare(&what);
        }
        self.dirty |= topic::VIEW;
        if what != What::Switcher && !self.run.hands_off {
            if let Some(h) = self.screen(monitor).map(|s| s.input) {
                let front = wins::foreground();
                if front != h {
                    if !self.screens.iter().any(|s| s.input == front) {
                        self.before = front;
                    }
                    win::focus(h);
                }
            }
        }
    }
    /// Open by pointing: no keyboard, and it leaves with the pointer.
    pub fn open_soft(&mut self, what: What, monitor: isize, from: Rect) {
        self.shown.panel = Some(Panel { what, monitor, from });
        self.shown.tip = None;
        self.soft = true;
        self.dirty |= topic::VIEW;
    }
    /// Have ready what a panel is going to show.
    fn prepare(&mut self, w: &What) {
        self.st.mixer = false;
        let watch = matches!(w, What::Quick(Quick::Sound));
        let _ = self.to.audio.send(audio::Cmd::Watch(watch));
        match w {
            What::Start => {
                self.st.drafts.insert(Field::Search, TextBox::default());
                (self.st.results, self.st.selected) = (vec![], 0);
                self.set_field(Some(Field::Search));
                self.refresh_apps();
                if self.st.cfg.search.recent {
                    jobs::recent(&self.link);
                }
            }
            What::Clips => self.open_clips(),
            What::Overflow => tray::refresh(),
            What::Keyboard => self.refresh_keyboard(true),
            What::Calendar | What::Home => {
                self.st.now = util::local_now();
                self.st.day = self.st.today();
            }
            What::Quick(q) => {
                if matches!(q, Quick::Main | Quick::Tray) {
                    tray::refresh();
                }
                self.st.mode = power::mode();
                self.st.plans = power::plans();
                let _ = self.to.light.send(power::Cmd::Refresh);
                match q {
                    Quick::Wifi | Quick::Bluetooth => {
                        self.forget_password();
                        self.after(Tick::Rescan, 0);
                    }
                    Quick::Main => {
                        let _ = self.to.net.send(net::Cmd::Refresh);
                    }
                    _ => {}
                }
            }
            What::Update if self.st.update.release.is_none() => self.look_for_update(),
            What::Widget(Island::Apps) => {
                self.st.drafts.remove(&Field::FindApp);
                self.set_field(Some(Field::FindApp));
            }
            What::Widget(Island::Wallpaper) => jobs::wallpapers(&self.link),
            What::Widget(Island::Ai) | What::Settings(Page::Ai) => self.after(Tick::Limits, 0),
            What::Widget(Island::ScreenTime) => {
                self.st.screen_day = 0;
                self.screen_time();
            }
            What::Widget(Island::Memory | Island::Cpu | Island::Disk | Island::Network) => {
                self.st.top.clear();
                self.later(Tick::Stats, 0);
            }
            What::Settings(page) => {
                if *page == Page::Widgets {
                    self.st.adapters = os::stats::adapters();
                    self.later(Tick::Stats, 0);
                }
                if *page == Page::SystemTray {
                    let _ = self.to.net.send(net::Cmd::Devices);
                }
                self.st.color_fields();
                let c = &self.st.cfg;
                let game_paths = c.games.exes.join("; ");
                for (f, t) in [(Field::Name, &c.general.name), (Field::HomeText, &c.bar.home_tile.text), (Field::Font, &c.look.font), (Field::Github, &c.feeds.github), (Field::GamePaths, &game_paths)]
                {
                    self.st.drafts.insert(f, TextBox::new(t));
                }
                if let Some(k) = self.st.editing_button.as_ref() {
                    for (field, values) in [(Field::Alias, &c.bar.grouping.aliases), (Field::BadgeColor, &c.bar.grouping.colors), (Field::FolderName, &c.bar.grouping.folders)] {
                        self.st.drafts.insert(field, TextBox::new(values.get(k).map_or("", String::as_str)));
                    }
                }
                self.st.autostart = crate::install::autostart();
            }
            _ => {}
        }
    }
    /// Close what is open. `back`: return the keyboard to whoever had it.
    pub fn close(&mut self, back: bool) {
        self.st.arranging = None;
        self.clear_tray_menu();
        self.close_menu();
        self.shown.tip = None;
        let Some(p) = self.shown.panel.take() else { return };
        self.set_field(None);
        self.cancel_design();
        self.st.drafts.remove(&Field::FindSetting);
        self.st.editor.highlight = None;
        self.forget_password();
        if matches!(p.what, What::Welcome(_)) && !self.st.cfg.general.welcomed {
            self.set(|c| c.general.welcomed = true);
        }
        let _ = self.to.audio.send(audio::Cmd::Watch(false));
        self.focus = None;
        self.soft = false;
        self.switch_cursor = None;
        self.dirty |= topic::VIEW;
        self.later(Tick::Trim, 5000);
        let mine = wins::foreground();
        if back && self.before != 0 && self.screens.iter().any(|s| s.input == mine) && wins::exists(self.before) {
            wins::activate(self.before);
        }
        self.before = 0;
    }
    pub fn forget_password(&mut self) {
        self.st.wifi_ask = None;
        self.st.drafts.remove(&Field::WifiPassword);
    }
    pub fn close_menu(&mut self) {
        if self.shown.menu.take().is_some() {
            self.focus = None;
            self.dirty |= topic::VIEW;
        }
    }
    pub fn open_menu(&mut self, what: What, monitor: isize, x: f32, y: f32) {
        self.clear_tray_menu();
        self.shown.tip = None;
        self.cancel(Tick::Tip);
        self.focus = None;
        self.shown.menu = Some(Panel { what, monitor, from: rect(x, y, 0.0, 0.0) });
        self.dirty |= topic::VIEW;
        if !self.run.hands_off {
            if let Some(h) = self.screen(monitor).map(|s| s.input) {
                if wins::foreground() != h {
                    self.before = wins::foreground();
                    win::focus(h);
                }
            }
        }
    }
    /// Whether this is already open, in any of its variants.
    pub fn is_open(&self, w: &What, monitor: isize) -> bool {
        self.shown.panel.as_ref().is_some_and(|p| p.monitor == monitor && (p.what == *w || matches!((&p.what, w), (What::Quick(_), What::Quick(_)))))
    }

    // Things that happen to the user.

    fn notes(&mut self, e: notify::Event) {
        match e {
            notify::Event::Denied => self.st.notes_denied = true,
            notify::Event::All(v, new) => {
                self.st.notes_denied = false;
                self.st.notes = v;
                // Pictures of people go when their messages do.
                let notes = &self.st.notes;
                self.st.icons.borrow_mut().retain(|k, _| k.strip_prefix(FACE).is_none_or(|p| notes.iter().any(|n| n.face.as_ref().is_some_and(|f| f.path == p))));
                if let Some(id) = self.st.toast.as_ref().map(|t| t.note.id).filter(|id| *id != 0) {
                    match self.st.notes.iter().find(|n| n.id == id).cloned() {
                        Some(note) => {
                            if let Some(toast) = &mut self.st.toast {
                                toast.note = note;
                            }
                        }
                        None => self.st.toast = None,
                    }
                }
                let fresh: Vec<_> = self.st.notes.iter().filter(|n| new.contains(&n.id) && !self.st.cfg.alerts.muted.contains(&n.aumid)).cloned().collect();
                for n in fresh.into_iter().rev() {
                    self.toast(n);
                }
            }
        }
        self.dirty |= topic::NOTES;
    }
    pub fn quiet(&self) -> bool {
        self.st.quiet()
    }
    /// Let the pill say something.
    pub fn toast(&mut self, n: notify::Note) {
        if self.st.cfg.context.presentation {
            return;
        }
        // The same thing said twice: by a program and by the phone, or as a balloon that Windows
        // turns into a notification.
        let text = format!("{}\n{}", n.title, n.body);
        let again = self.said.0 == text && self.said.1.elapsed() < Duration::from_secs(4);
        self.said = (text, Instant::now());
        if again || self.told_by_shot(&n.aumid) {
            return;
        }
        // The agents of T3 Code are told about by `agents`, which knows the thread.
        if self.st.cfg.alerts.agents != Agents::Off && self.st.t3().is_some_and(|a| a.id == self.st.sender(&n)) {
            return;
        }
        let secs = Duration::from_secs(self.st.cfg.alerts.seconds as u64);
        if self.st.cfg.alerts.codes {
            if let Some(d) = smooth_core::codes::find(&format!("{}\n{}", n.title, n.body)) {
                let from = if n.title.is_empty() { n.app.clone() } else { n.title.clone() };
                self.keep(StashKind::Code { code: d.clone(), from: from.clone() });
                if self.st.cfg.bar.home_tile.popups_enabled() {
                    self.st.code = Some(Code { digits: d, from, copied: false, until: Instant::now() + CODE });
                    self.dirty |= topic::PILL;
                }
                return;
            }
        }
        if self.st.cfg.bar.home_tile.popups_enabled() && self.st.cfg.alerts.in_pill && !self.quiet() {
            self.st.toast = Some(Toast { note: n, until: Instant::now() + secs, to: To::Sender });
            self.dirty |= topic::NOTES;
        }
    }
    /// A message of our own.
    pub fn say(&mut self, title: &str, body: &str) {
        crate::uia::announce(self, &format!("{title} {body}"));
        if !self.st.cfg.bar.home_tile.popups_enabled() {
            return;
        }
        let n = notify::Note { id: 0, app: smooth_core::APP.into(), aumid: String::new(), title: title.into(), body: body.into(), at: util::now(), face: None, link: None };
        self.st.toast = Some(Toast { note: n, until: Instant::now() + Duration::from_secs(self.st.cfg.alerts.seconds as u64), to: To::Sender });
        self.dirty |= topic::NOTES;
    }
    /// Whether the tray icons are shown in a panel, which has the keyboard. On the bar they leave it where it is.
    fn tray_in_panel(&self) -> bool {
        matches!(self.panel(), Some(What::Quick(Quick::Main) | What::Overflow))
    }
    /// A tray app can only take focus for its menu if the foreground app grants it. Until the menu is gone the bar stays
    /// below it.
    pub fn begin_tray_menu(&mut self, input: isize, window: isize, pid: u32) {
        if pid == 0 || self.run.hands_off {
            return;
        }
        let panel = self.tray_in_panel();
        if panel && wins::foreground() != input {
            win::focus(input);
        }
        self.tray_menu = Some(TrayMenu { window, pid, input, focus: MenuFocus::Waiting });
        // On the bar nothing waits to be closed, so a slow program may take its time.
        self.later(Tick::TrayMenu, if panel { 500 } else { 3000 });
    }

    pub fn resume_tray_input(&mut self, input: isize) {
        if !self.run.hands_off && self.tray_in_panel() && self.tray_menu.as_ref().is_some_and(|menu| menu.input == input) && wins::foreground() != input {
            win::focus(input);
        }
    }

    fn clear_tray_menu(&mut self) {
        self.tray_menu = None;
        self.cancel(Tick::TrayMenu);
    }

    fn tray_foreground(&mut self, settled: bool) {
        let Some(menu) = &mut self.tray_menu else { return };
        let front = wins::foreground();
        let foreground = if front == menu.input {
            Foreground::Panel
        } else if wins::pid(util::hwnd(front)) == menu.pid {
            Foreground::Owner
        } else {
            Foreground::Elsewhere
        };
        match menu.focus.change(foreground, settled, wins::exists(menu.window)) {
            tray_menu::Action::KeepWaiting => {}
            tray_menu::Action::TrackOwner => {
                menu.focus = MenuFocus::App;
                self.cancel(Tick::TrayMenu);
            }
            tray_menu::Action::WaitForExit => self.later(Tick::TrayMenu, 120),
            tray_menu::Action::Clear => self.clear_tray_menu(),
            tray_menu::Action::Close => self.close(false),
            tray_menu::Action::Restore => {
                let input = menu.input;
                self.clear_tray_menu();
                if self.tray_in_panel() {
                    win::focus(input);
                }
            }
        }
    }

    fn tray(&mut self, e: tray::Event) {
        match e {
            tray::Event::Icons(v) => {
                // Offer a running Vietnamese input switch at first setup. Later pin choices are the user's.
                if !self.st.cfg.general.welcomed && self.st.cfg.bar.tray_pins.is_empty() && matches!(self.panel(), Some(What::Welcome(_))) {
                    if let Some(ime) = v.iter().find(|t| t.available() && t.input_switch()) {
                        self.set(|cfg| cfg.bar.toggle_tray_pin(&ime.pin_key));
                    }
                }
                let mut icons = self.st.icons.borrow_mut();
                for i in v.len()..self.st.tray.len() {
                    icons.remove(&format!("tray:{i}"));
                }
                for (i, t) in v.iter().enumerate() {
                    if self.st.tray.get(i).is_some_and(|old| old.image == t.image) {
                        continue;
                    }
                    let b = t.image.as_ref().map(|p| Bitmap::new(p.w, p.h, p.bgra.clone()));
                    icons.insert(format!("tray:{i}"), b);
                }
                drop(icons);
                self.st.tray = v;
                self.dirty |= topic::TRAY;
            }
            tray::Event::Balloon { hwnd, title, body } => {
                if !self.st.quiet() {
                    let seconds = u64::from(self.st.cfg.tray.attention_seconds);
                    for icon in self.st.tray.iter().filter(|i| i.hwnd == hwnd && self.st.cfg.tray.attention.contains(&i.pin_key)) {
                        self.st.tray_alerts.insert(icon.pin_key.clone(), Instant::now() + Duration::from_secs(seconds));
                        self.dirty |= topic::TRAY;
                    }
                    if !self.st.tray_alerts.is_empty() && !self.waiting(Tick::TrayAlert) {
                        self.after(Tick::TrayAlert, 1000 * seconds);
                    }
                }
                let exe = self.st.tray.iter().find(|i| i.hwnd == hwnd).and_then(|i| util::process_path(tray::owner_pid(i))).unwrap_or_default();
                let id = self.st.apps.iter().find(|a| a.target.eq_ignore_ascii_case(&exe)).map_or(exe, |a| a.id.clone());
                if !self.st.cfg.alerts.muted.contains(&id) {
                    let app = self.st.app_name(&id);
                    self.toast(notify::Note { id: 0, app, aumid: id, title, body, at: util::now(), face: None, link: None });
                }
            }
        }
    }
    /// Reading the files takes no time, so wait long enough for the button to show that it was pressed.
    pub fn refresh_claude(&mut self) {
        if self.st.claude_check != Check::Busy && !self.game {
            self.st.claude_check = Check::Busy;
            // A reading already on its way does not answer this press.
            self.claude_request = self.claude_request.wrapping_add(1);
            self.later(Tick::Claude, 500);
            self.dirty |= topic::LIMITS;
        }
    }

    pub fn refresh_antigravity(&mut self, manual: bool) {
        if self.st.cfg.ai.antigravity && !self.game && self.st.antigravity.refresh(&self.link, manual) {
            self.dirty |= topic::LIMITS;
        }
    }

    /// Combine local and CLI readings, then say when a limit is nearly used up or back.
    fn limits(&mut self) {
        let mut accounts = self.file_accounts.clone();
        if let Some(plan) = self.st.claude.plan() {
            usage::add_reading(&mut accounts, plan.clone());
        }
        if let Some(live) = &self.st.antigravity.plan {
            usage::add_reading(&mut accounts, live.clone());
        }
        if self.st.accounts != accounts {
            self.st.accounts = accounts;
            self.dirty |= topic::LIMITS;
        }
        let now = util::now();
        let seats = usage::seats(&self.st.cfg.ai, &self.st.accounts);
        let mut news = vec![];
        for (p, seat) in self.st.accounts.iter().zip(seats) {
            for w in &p.windows {
                let is = w.current(now);
                let was = self.used_up.insert((p.id.clone(), w.label.clone(), w.length), is.used);
                if let Some(t) = was.and_then(|was| usage::turn(was, is.used)).filter(|_| seat != Seat::Hidden) {
                    news.push((p.name.clone(), t, is));
                }
            }
        }
        if self.st.cfg.ai.warn && !self.quiet() {
            for (name, t, w) in news {
                let what = crate::views::ai::window_name(&w);
                let limit = |used| crate::views::bar::limit(&self.st.cfg.ai, used);
                match t {
                    Turn::NearlyOut if w.resets_at > now => {
                        self.say(&format!("{name}: {}", tr("limit nearly used up")), &format!("{what}: {}, {} {}", limit(w.used), tr("resets in"), smooth_core::date::span(w.resets_at - now)))
                    }
                    Turn::NearlyOut => self.say(&format!("{name}: {}", tr("limit nearly used up")), &format!("{what}: {}", limit(w.used))),
                    Turn::Fresh => self.say(&format!("{name}: {}", tr("limit is back")), &what),
                }
            }
        }
    }
    /// Agents have moved on. What matters most is told, unless the user is looking at T3 Code anyway.
    fn agents(&mut self, now: Option<Vec<Agent>>) {
        let was = std::mem::replace(&mut self.st.agents, now);
        self.dirty |= topic::APPS | topic::PILL;
        let (Some(was), Some(now)) = (was, &self.st.agents) else { return };
        let mut news = smooth_core::agents::news(&was, now);
        news.retain(|a| a.phase.wanted(self.st.cfg.alerts.agents));
        let Some(a) = news.into_iter().max_by_key(|a| (a.phase.waits(), a.phase == Phase::Failed)).cloned() else { return };
        let app = self.st.t3().map_or(String::new(), |a| a.id.clone());
        let looking = !app.is_empty() && self.st.owner.get(&self.st.active) == Some(&app);
        if looking || self.quiet() {
            return;
        }
        let body = [crate::views::bar::doing(a.phase), a.project.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
        self.say(&a.title, &body);
        if let Some(t) = &mut self.st.toast {
            (t.note.app, t.note.aumid, t.to) = ("T3 Code".into(), app, To::Thread(a.id));
        }
    }
    // New versions.

    /// The first moments of this copy. If it is an update, or one that had to be taken back, that is worth a word.
    fn arrived(&mut self) {
        let kept = file("timer.json");
        if kept.exists() {
            let t: KeptTimer = store::load(&kept);
            let _ = std::fs::remove_file(kept);
            if let Some(ms) = t.now(util::now()) {
                let left = Duration::from_millis(ms as u64);
                self.st.timer = Some(Timer { total: t.total, ends: Instant::now() + left, paused: t.paused.then_some(left), focus: t.focus });
            }
        }
        if cfg!(feature = "msi") {
            return;
        }
        let was = self.memory.clone();
        let own = Version::own();
        let news = self.memory.begin(own);
        if self.memory != was {
            crate::install::refresh();
            let _ = store::save(&crate::update::memory_file(), &self.memory);
        }
        // Whoever has just updated may ask at once what is new. Otherwise there is no hurry, and maybe no network yet.
        self.after(Tick::Update, if news == Some(News::Updated) { 1000 } else { 40_000 });
        // By then the old copy has seen that this one is well.
        self.after(Tick::Clean, 40_000);
        let own = own.to_string();
        match news {
            Some(News::Updated) => self.say_update(&tr("Smooth is now {}").replace("{}", &own), tr("Click to see what is new")),
            Some(News::Failed(v)) => self.say_update(&tr("Smooth {} did not start").replace("{}", &v), &tr("So this is {} again").replace("{}", &own)),
            None => {}
        }
    }
    /// A word about a version; a click on it shows more.
    fn say_update(&mut self, title: &str, body: &str) {
        self.say(title, body);
        if let Some(t) = &mut self.st.toast {
            t.to = To::Update;
            t.until += Duration::from_secs(6);
        }
    }
    pub fn look_for_update(&mut self) {
        if !cfg!(feature = "msi") && !self.st.update.busy() {
            self.st.update.stage = Stage::Looking;
            self.dirty |= topic::UPDATE;
            crate::update::look(&self.link);
        }
    }
    fn newest(&mut self, a: Answer) {
        let u = &mut self.st.update;
        if u.busy() {
            return;
        }
        let asked = u.stage == Stage::Looking;
        u.stage = Stage::Rest;
        match a {
            Answer::Newest(r) => (u.release, u.looked) = (Some(r), Some(util::local_now())),
            Answer::Nothing => u.looked = Some(util::local_now()),
            Answer::Silence => {
                if asked {
                    u.stage = Stage::Failed(tr("GitHub does not answer").into());
                }
                self.later(Tick::Update, 30 * 60_000);
            }
        }
        self.dirty |= topic::UPDATE;
        // Told once for each version, and not while somebody wants quiet. A later look tells it then.
        let Some(v) = self.st.update.newer().map(|r| r.version) else { return };
        let looking = asked || matches!(self.panel(), Some(What::Update));
        if (looking || !self.quiet() && !self.game) && self.memory.tell(v) {
            let _ = store::save(&crate::update::memory_file(), &self.memory);
            if looking {
                return;
            }
            self.say_update(&tr("Smooth {} is here").replace("{}", &v.to_string()), tr("Click to see what is new"));
        }
    }
    /// A timer goes on in the next copy.
    fn keep_timer(&self) {
        if let Some(t) = &self.st.timer {
            let t = KeptTimer { total: t.total, left: t.left().as_millis() as i64, at: util::now(), paused: t.paused.is_some(), focus: t.focus };
            let _ = store::save(&file("timer.json"), &t);
        }
    }

    fn timer_done(&mut self) {
        let Some(t) = self.st.timer.take() else { return };
        unsafe {
            let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONASTERISK);
        }
        let len = smooth_core::date::exact(t.total);
        self.say(if t.focus { tr("Focus is over") } else { tr("Time is up") }, &len);
        self.dirty |= topic::TIMER;
    }

    // Settings and files.

    /// Change the settings and do whatever follows from the change.
    pub fn set(&mut self, f: impl FnOnce(&mut Config)) {
        let was = self.st.cfg.clone();
        f(&mut self.st.cfg);
        self.st.cfg.repair();
        let now = self.st.cfg.clone();
        if was == now {
            return;
        }
        self.st.arranging = None;
        let appearance = matches!(self.panel(), Some(What::Settings(Page::Look)));
        let previewing = self.st.editor.previewing();
        self.st.editor.record(&was, &now, appearance);
        if !previewing && self.st.editor.previewing() && self.st.scheduled.is_some() {
            self.later(Tick::Blur, 120);
        }
        if matches!(self.grab, crate::input::Grab::Slide(..)) {
            self.st.editor.sliding = true;
        }
        if self.st.editor.save_bar_settings(&now.bar)
            || was.presets != now.presets
            || (smooth_core::config::General { size: now.general.size, ..was.general.clone() }) != now.general
            || was.home != now.home
            || was.ai != now.ai
            || was.feeds != now.feeds
            || was.weather != now.weather
            || was.games != now.games
            || was.search != now.search
            || was.alerts != now.alerts
        {
            self.unsaved.config = true;
            self.later(Tick::Save, 400);
        }
        if was.look != now.look || was.general.language != now.general.language {
            if was.look.font != now.look.font {
                self.gfx.shared.set_family(&now.look.font);
            }
            self.look();
            let levels = |c: &Config| c.look.blur_levels(self.st.look.transparency, util::win11());
            if levels(&was) != levels(&now) {
                self.wall_request = self.wall_request.wrapping_add(1);
                self.later(Tick::Blur, 120);
            }
            self.after(Tick::Restyle, 25);
        }
        let screens_changed = was.context.screens != now.context.screens;
        if was.context != now.context || was.presets != now.presets {
            if was.context.shortcuts != now.context.shortcuts || was.context.home_key != now.context.home_key {
                self.bind_keys();
            }
            self.look();
            self.after(Tick::Restyle, 25);
            self.later(Tick::Blur, 150);
            self.after(Tick::Look, 0);
        }
        if was.context.presentation != now.context.presentation {
            self.st.toast = None;
            self.st.code = None;
            self.st.shot = None;
            self.st.editing_button = None;
            self.shown.tip = None;
        }
        let scale_changed = screens_changed && self.st.displays.iter().any(|m| was.context.screens.get(&m.key).and_then(|d| d.size) != now.context.screens.get(&m.key).and_then(|d| d.size));
        if scale_changed || was.general.size != now.general.size || was.bar.edge != now.bar.edge || was.bar.all_screens != now.bar.all_screens {
            let open = self.shown.panel.clone();
            self.start_over();
            // Stay in the settings while trying things out.
            if let Some(p) = open {
                self.open(p.what, Some(p.monitor), None);
            }
        }
        let keys = |c: &Config| {
            let g = &c.general;
            (g.win_key, g.alt_tab, g.media_keys, g.clips_key && c.feeds.clipboard)
        };
        if was.general.replace_taskbar != now.general.replace_taskbar {
            self.take_over();
            self.look_around();
        } else {
            if keys(&was) != keys(&now) {
                self.take_keys();
            }
            if was.bar.reserve_space != now.bar.reserve_space || was.bar.hide != now.bar.hide {
                self.reserve();
                self.look_around();
            }
        }
        if !now.bar.home_tile.popups_enabled() && was.bar.home_tile.popups_enabled() {
            self.st.volume_until = None;
            self.st.toast = None;
            self.st.code = None;
            self.cancel(Tick::Pill);
        }
        if !now.bar.home_tile.popups_enabled() || !now.alerts.shots || !now.feeds.clipboard {
            self.drop_shot();
        }
        if now.tray.language && !was.tray.language {
            self.refresh_keyboard(true);
        }
        if now.tray.seconds && !was.tray.seconds {
            self.st.now = util::local_now();
        }
        if (now.tray.bluetooth || now.bar.shows(Island::Bluetooth)) && (!was.tray.bluetooth || !was.bar.shows(Island::Bluetooth)) {
            let _ = self.to.net.send(net::Cmd::Devices);
        }
        if was.weather.town != now.weather.town {
            self.st.weather = None;
            self.st.towns.clear();
            self.later(Tick::Weather, 0);
        }
        if was.feeds.calendars != now.feeds.calendars {
            self.st.events.clear();
            self.later(Tick::Calendars, 0);
        }
        if was.alerts.agents != now.alerts.agents {
            self.after(Tick::Agents, 0);
        }
        if was.ai.antigravity != now.ai.antigravity {
            if now.ai.antigravity {
                self.refresh_antigravity(true);
            } else {
                self.st.antigravity.clear();
                self.limits();
            }
        }
        if was.ai.sources != now.ai.sources || was.ai.t3 != now.ai.t3 || was.ai.codex != now.ai.codex || was.bar.shows(Island::Ai) != now.bar.shows(Island::Ai) {
            self.after(Tick::Limits, 0);
        }
        if now.general.updates && !was.general.updates {
            self.look_for_update();
        }
        if was.feeds.github != now.feeds.github {
            self.st.github.clear();
            self.later(Tick::Github, 0);
        }
        if was.bar.pins.is_some() && now.bar.pins.is_none() {
            self.pins_were.clear();
        }
        if was.bar.pins != now.bar.pins || was.bar.hidden_apps != now.bar.hidden_apps || was.bar.grouping != now.bar.grouping {
            if was.bar.grouping.order != now.bar.grouping.order && !now.bar.grouping.order.is_empty() {
                self.st.order.sort_by_key(|k| now.bar.grouping.order.iter().position(|p| p == k).unwrap_or(usize::MAX));
            }
            self.reproject();
        }
        if was.bar.pins != now.bar.pins || was.bar.start_pins != now.bar.start_pins {
            crate::search::pins_changed(&mut self.st);
        }
        if was.bar.widgets.adapter != now.bar.widgets.adapter {
            self.st.traffic.clear();
            self.later(Tick::Stats, 0);
        }
        if screens_changed || was.bar.geometry != now.bar.geometry || was.bar.icon_size != now.bar.icon_size || was.bar.spacing != now.bar.spacing {
            self.reserve();
        }
        if was.bar.geometry != now.bar.geometry {
            self.after(Tick::Restyle, 0);
        }
        if was.bar.buttons.zoom != now.bar.buttons.zoom
            || was.bar.buttons.reach != now.bar.buttons.reach
            || was.bar.icons != now.bar.icons
            || was.bar.magnify != now.bar.magnify
            || was.bar.icon_size != now.bar.icon_size
        {
            self.after(Tick::Restyle, 0);
        }
        self.dirty = topic::ALL;
    }

    pub fn save(&mut self) {
        let u = std::mem::take(&mut self.unsaved);
        let st = &self.st;
        let mut ok = true;
        if u.config {
            ok &= st.editor.for_disk(&st.cfg).save(&file("config.toml")).is_ok();
        }
        if u.todos {
            ok &= store::save(&file("todos.json"), &st.todos).is_ok();
        }
        if u.own {
            ok &= store::save(&file("events.json"), &st.own).is_ok();
        }
        if u.stash {
            ok &= store::save(&file("stash.json"), &st.stash).is_ok();
        }
        if u.screen {
            ok &= store::save(&file("screen.json"), &st.screen).is_ok();
        }
        if self.st.editor.failed == ok {
            self.st.editor.failed = !ok;
            self.dirty |= topic::VIEW;
        }
        if !ok {
            // The disk may be full or busy; what is not written yet is not forgotten.
            self.unsaved = u;
            self.later(Tick::Save, 30_000);
        }
    }

    pub fn quit(&mut self) {
        self.quit = true;
    }
    fn leave(&mut self) {
        self.screen_time();
        self.save();
        audio::stop_listening();
        keys::stop();
        tray::stop();
        self.screens.clear();
        if !self.run.trial {
            taskbar::give_back(Duration::from_secs(2));
        }
    }

    // For the parts of the program that live in other files.

    pub fn link_host(&self) -> isize {
        self.host
    }
    /// Whose keyboard it was before a panel took it, or 0.
    pub fn before(&self) -> isize {
        self.before
    }
}

/// Start the interface and stay in it until the end.
pub fn start(run: Run) -> Result<()> {
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
    // Animations need it for as long as the thread runs.
    let _queue =
        unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
    // For dragging things onto the bar.
    unsafe { windows::Win32::System::Ole::OleInitialize(None)? };
    App::new(run)?.main_loop();
    Ok(())
}
