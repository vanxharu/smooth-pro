//! Doing what was asked for.
use crate::app::{App, Tick};
use crate::jobs;
use crate::overlay::{grows_from, panel_owner, Slot};
use crate::state::*;
use crate::surface::{Poke, STEP};
use crate::views::topic;
use smooth_core::config::{BluetoothIcon, ClickAction, Island};
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::removal::Remove;
use smooth_core::stash::StashKind;
use smooth_core::store::{OwnEvent, Todo};
use smooth_core::{quickadd, Rect};
use smooth_platform::{apps, audio, clipboard, media, net, notify, power, taskbar, tray, util, wallpaper, wins};
use std::time::{Duration, Instant};

/// Where an action was started.
#[derive(Clone, Copy)]
pub struct At {
    pub monitor: isize,
    pub slot: Slot,
    pub from: Rect,
    pub x: f32,
    pub y: f32,
}

impl App {
    pub fn act(&mut self, a: Act, at: At) {
        // A menu is gone once something was chosen from it.
        if at.slot == Slot::Menu {
            self.close_menu();
        }
        let selected = self.st.arranging.take();
        if selected.is_some() {
            self.dirty |= topic::VIEW;
        }
        match a {
            Act::Design(cmd) => self.design(cmd, at.monitor),
            Act::Arrange(i) => {
                if let Some((from, _)) = selected {
                    self.set(|c| c.bar.move_to(from, i));
                } else {
                    self.st.arranging = Some((i, i));
                    self.dirty |= topic::VIEW;
                }
            }
            Act::BalanceApps => {
                let Some(screen) = self.screen(at.monitor) else { return };
                let row: Vec<_> = screen.bar.iter().map(|(i, s)| (*i, s.rect)).collect();
                let cfg = &self.st.cfg;
                if let Some(target) = smooth_core::layout::balance_target(&row, cfg.bar.spacing as f32, cfg.tray.align_right) {
                    self.set(|c| c.bar.move_to(Island::Apps, target));
                }
            }
            Act::None | Act::Slide(_) => {}
            Act::Open(What::Menu(m)) => {
                // A menu of the bar has nothing to do with the panel that is open next to it.
                if matches!(at.slot, Slot::Bar(i) if self.panel().is_some_and(|p| grows_from(&self.st, p) != Some(i))) {
                    self.close(false);
                }
                self.open_menu(What::Menu(m), at.monitor, at.x, at.y)
            }
            // It must not take the keyboard from whatever the screenshot is for.
            Act::Open(What::Shot) => self.open_soft(What::Shot, at.monitor, at.from),
            Act::Open(w) => {
                let from = matches!(w, What::Windows(_)).then_some(at.from);
                self.open(w, Some(at.monitor), from)
            }
            Act::Toggle(w) => {
                if self.is_open(&w, at.monitor) && !self.soft {
                    self.close(true)
                } else {
                    let from = (grows_from(&self.st, &w).is_none() && panel_owner(&w).is_some()
                        || matches!(w, What::Overflow | What::Keyboard | What::Calendar | What::Widget(smooth_core::config::Island::Apps)))
                    .then_some(at.from);
                    self.open(w, Some(at.monitor), from)
                }
            }
            Act::Close => self.close(true),

            Act::App(id) | Act::NewWindow(id) if id.starts_with("folder:") => {
                self.open_menu(What::Menu(Menu::Folder(id["folder:".len()..].into())), at.monitor, at.x, at.y);
            }
            Act::App(id) => self.app(&id, at.monitor),
            Act::Windows(id) => self.open(What::Windows(id), Some(at.monitor), Some(at.from)),
            Act::Launch(id) => self.launch(id, false),
            Act::Admin(id) => self.launch(id, true),
            Act::NewWindow(id) => self.launch(id, false),
            Act::EditButton(id) => {
                self.set_field(None);
                self.st.editing_button = Some(id.clone());
                let rules = &self.st.cfg.bar.grouping;
                for (field, values) in [(Field::Alias, &rules.aliases), (Field::BadgeColor, &rules.colors), (Field::FolderName, &rules.folders)] {
                    self.st.drafts.insert(field, TextBox::new(values.get(&id).map_or("", String::as_str)));
                }
                self.open(What::Settings(Page::Apps), Some(at.monitor), None);
            }
            Act::LinkProfile(key) => {
                self.close(false);
                jobs::link_profile(&self.link, key);
            }
            Act::Pin(id) => {
                let Some(id) = self.st.target(&id) else { return };
                let mut v = self.st.pins().to_vec();
                if !v.contains(&id) {
                    v.push(id);
                }
                self.set(|c| c.bar.pins = Some(v));
            }
            Act::Unpin(id) => {
                let mut v = self.st.pins().to_vec();
                let group = self.st.groups.buttons.get(&id);
                v.retain(|p| *p != id && !group.is_some_and(|b| b.pins.contains(p)));
                self.set(|c| c.bar.pins = Some(v));
            }
            Act::StartPin(id, on) => {
                let mut v = crate::views::start::pinned(&self.st);
                v.retain(|p| *p != id);
                if on {
                    v.push(id);
                }
                self.set(|c| c.bar.start_pins = Some(v));
            }
            Act::Uninstall(id) => {
                self.expect();
                self.close(false);
                if let Some(a) = self.st.app(&id).cloned() {
                    if matches!(a.remove, Remove::Package(_)) {
                        self.say(&tr("Uninstalling {}").replace("{}", &a.name), "");
                    }
                    jobs::uninstall(&self.link, a);
                }
            }
            Act::HideApp(id) => self.set(|c| c.bar.hidden_apps.push(id)),
            Act::ChooseIcon(id) => {
                self.close(false);
                jobs::choose_icon(&self.link, id);
            }
            Act::ResetIcon(id) => self.set(|c| {
                c.bar.icons.remove(&id);
            }),
            Act::CloseApp(id) => {
                for h in self.windows_of(&id, at.monitor) {
                    wins::close(h);
                }
            }
            Act::EndTask(id) => {
                if !self.st.can_end(&id, at.monitor) {
                    return;
                }
                let mut pids: Vec<u32> = self.st.windows_on(&id, at.monitor).into_iter().map(|w| w.pid).collect();
                pids.sort_unstable();
                pids.dedup();
                let failed = pids.into_iter().filter(|p| !wins::end_task(*p)).count();
                if failed > 0 {
                    self.say(tr("Windows did not allow it"), &self.st.app_name(&id));
                }
            }
            Act::EndProcess(pid) => {
                if !wins::end_task(pid) {
                    self.say(tr("Windows did not allow it"), "");
                }
            }
            Act::Window(h) => {
                if self.panel() == Some(&What::Switcher) {
                    self.end_switch();
                } else {
                    self.close(false);
                }
                wins::activate(h);
            }
            Act::CloseWindow(h) => self.close_window(h),

            Act::Media(c) => {
                if c == media::Cmd::Toggle {
                    // Do not wait for the player to answer.
                    if let Some(t) = &mut self.st.track {
                        (t.position, t.at, t.playing) = (t.now(), Instant::now(), !t.playing);
                        self.dirty |= topic::MEDIA;
                    }
                }
                let _ = self.to.media.send(c);
            }
            Act::Timer(s) => self.timer(s, false),
            Act::Focus => self.timer(self.st.cfg.home.focus_minutes * 60, true),
            Act::TimerPause => {
                if let Some(t) = &mut self.st.timer {
                    match t.paused.take() {
                        Some(left) => t.ends = Instant::now() + left,
                        None => t.paused = Some(t.left()),
                    }
                }
                self.cancel(Tick::Second);
                self.dirty |= topic::TIMER;
            }
            Act::TimerStop => {
                self.st.timer = None;
                self.cancel(Tick::Second);
                self.dirty |= topic::TIMER;
            }

            Act::Tab(t) => {
                self.set_field(None);
                self.st.tab = t;
                self.dirty |= topic::VIEW;
            }
            Act::Paste(id) => self.paste(id),
            Act::StashCopy(id) => self.copy_item(id),
            Act::Sort(s) => self.sort_clips(s),
            Act::Edit(p) => self.draw_on(p),
            Act::StashPin(id) => {
                if let Some(i) = self.st.stash.items.iter_mut().find(|i| i.id == id) {
                    i.pinned ^= true;
                }
                self.forget_pictures(vec![]);
            }
            Act::StashDelete(id) => {
                let gone = self.st.stash.remove(id);
                self.forget_pictures(gone);
            }
            Act::StashClear => {
                let gone = self.st.stash.clear();
                self.forget_pictures(gone);
            }
            Act::TodoDone(i) => {
                if let Some(t) = self.st.todos.get_mut(i) {
                    t.done ^= true;
                }
                self.todos_changed();
            }
            Act::TodoDelete(i) => {
                if i < self.st.todos.len() {
                    self.st.todos.remove(i);
                }
                self.todos_changed();
            }
            Act::Agent(id) => {
                if self.st.toast.as_ref().is_some_and(|t| t.to == To::Thread(id.clone())) {
                    self.st.toast = None;
                    self.dirty |= topic::NOTES;
                }
                if let Some(link) = smooth_platform::agents::root().and_then(|r| smooth_platform::agents::link(&r, &id)) {
                    self.act(Act::Url(link), at);
                }
            }
            Act::NoteOpen(id) => {
                let note = self.st.notes.iter().find(|n| n.id == id).or(self.st.toast.as_ref().map(|t| &t.note)).cloned();
                self.dismiss(id);
                match note {
                    Some(notify::Note { link: Some(l), .. }) => self.act(Act::Url(l), at),
                    Some(n) if !n.aumid.is_empty() => self.show(&self.st.sender(&n)),
                    _ => {}
                }
            }
            Act::NoteDismiss(id) => self.dismiss(id),
            Act::NotesClear => {
                let _ = self.to.notes.send(notify::Cmd::Clear);
                self.st.notes.clear();
                self.st.toast = None;
                self.dirty |= topic::NOTES;
            }
            Act::CopyCode => {
                if let Some(c) = self.st.code.clone() {
                    if self.copy(&c.digits) {
                        self.st.code = Some(Code { copied: true, until: Instant::now() + Duration::from_millis(1800), ..c });
                        self.dirty |= topic::PILL;
                    }
                }
            }

            Act::Day(d) => {
                self.st.day = d;
                self.dirty |= topic::VIEW;
            }
            Act::Month => {
                if self.panel() == Some(&What::Calendar) {
                    self.st.calendar_month ^= true;
                } else {
                    self.st.month ^= true;
                }
                self.dirty |= topic::VIEW;
            }
            Act::EventDelete(i) => {
                if i < self.st.own.len() {
                    self.st.own.remove(i);
                }
                self.events_changed();
            }
            Act::Field(f) => self.set_field(Some(f)),
            Act::Submit(f) => self.submit(f),
            Act::Result(i) => {
                if let Some(h) = self.st.results.get(i).cloned() {
                    self.act(h.act, at);
                }
            }

            Act::Session(s) => {
                self.close(false);
                self.save();
                match s {
                    Session::Lock => util::session::lock(),
                    Session::Sleep => util::session::sleep(),
                    Session::SignOut => util::session::sign_out(),
                    Session::Restart => util::session::restart(),
                    Session::ShutDown => util::session::shut_down(),
                }
            }

            Act::Wifi(on) => {
                self.st.net.wifi = Some(on);
                let _ = self.to.net.send(net::Cmd::WifiPower(on));
                if on {
                    self.after(Tick::Rescan, 0);
                }
                self.dirty |= topic::NET;
            }
            Act::RefreshWifi => self.after(Tick::Rescan, 0),
            Act::Bluetooth(on) => {
                self.st.net.bluetooth = Some(on);
                let _ = self.to.net.send(net::Cmd::BluetoothPower(on));
                if on && (self.st.cfg.tray.bluetooth || self.st.cfg.bar.shows(Island::Bluetooth)) {
                    let _ = self.to.net.send(net::Cmd::Devices);
                }
                self.dirty |= topic::NET;
            }
            Act::Connect(ssid, ask) => {
                if ask {
                    self.st.drafts.insert(Field::WifiPassword, TextBox::default());
                    self.st.wifi_ask = Some(ssid);
                    self.set_field(Some(Field::WifiPassword));
                    self.dirty |= topic::VIEW;
                } else {
                    self.st.wifi_ask = None;
                    let _ = self.to.net.send(net::Cmd::Connect(ssid, None));
                }
            }
            Act::Disconnect => {
                let _ = self.to.net.send(net::Cmd::Disconnect);
            }
            Act::Output(id) => {
                self.st.sound.device.clone_from(&id);
                let _ = self.to.audio.send(audio::Cmd::Device(id));
                self.dirty |= topic::SOUND;
            }
            Act::Mixer => {
                self.st.mixer ^= true;
                let _ = self.to.audio.send(audio::Cmd::Watch(self.st.mixer));
                self.dirty |= topic::SOUND;
            }
            Act::Mute => {
                self.st.sound.muted ^= true;
                let _ = self.to.audio.send(audio::Cmd::ToggleMute);
                self.dirty |= topic::SOUND;
            }
            Act::MuteApp(exe, on) => {
                for s in self.st.sound.sessions.iter_mut().filter(|s| s.exe == exe) {
                    s.muted = on;
                }
                let _ = self.to.audio.send(audio::Cmd::SessionMute(exe, on));
                self.dirty |= topic::SOUND;
            }
            Act::Mode(m) => {
                power::set_mode(m);
                self.st.mode = power::mode();
                self.dirty |= topic::POWER;
            }
            Act::Plan(id) => {
                power::set_plan(id);
                self.st.plans = power::plans();
                self.st.mode = power::mode();
                self.dirty |= topic::POWER;
            }

            Act::Keyboard(profile) => {
                self.close(true);
                if smooth_platform::keyboard::select(profile).is_err() {
                    self.say(tr("Keyboard layout"), tr("Use Win + Space to switch layouts"));
                }
                self.later(Tick::InputLanguage, 100);
            }
            Act::TouchKeyboard => {
                let input = self.screen(at.monitor).map(|s| s.input).unwrap_or_default();
                self.close(true);
                if !smooth_platform::keyboard::show_touch(input).unwrap_or(false) {
                    util::open("osk.exe");
                }
            }
            Act::Desktop => {
                self.close(true);
                if !self.run.hands_off {
                    let _ = wins::toggle_desktop();
                }
            }
            Act::WindowsNotifications => {
                self.close(true);
                if !self.run.hands_off {
                    smooth_platform::keys::notifications();
                }
            }
            Act::Tray(i) => {
                let Some(icon) = self.st.tray.get(i) else { return };
                let again = self.tray_click.take().is_some_and(|(h, uid, t)| (h, uid) == (icon.hwnd, icon.uid) && t.elapsed() < tray::double_click_time());
                if !again {
                    self.tray_click = Some((icon.hwnd, icon.uid, Instant::now()));
                    self.later(Tick::TrayClick, tray::double_click_time().as_millis() as u64);
                }
                self.tray_icon(i, at, if again { tray::Click::Double } else { tray::Click::Left });
            }
            Act::TrayMenu(i) => self.tray_icon(i, at, tray::Click::Right),

            Act::Wallpaper(p) => util::thread("set wallpaper", move || {
                wallpaper::set(&p);
            }),
            Act::ScreenDay(d) => {
                self.st.screen_day = d.clamp(-59, 0);
                self.dirty |= topic::VIEW | topic::SCREEN;
            }
            Act::Url(u) => {
                self.expect();
                self.close(false);
                let shot = u.starts_with("ms-screenclip:");
                let spotify = u.starts_with("spotify:");
                util::thread("open", move || {
                    if shot {
                        // Our own panel should not be in the picture.
                        std::thread::sleep(Duration::from_millis(350));
                    }
                    if spotify {
                        util::open_spotify(&u);
                    } else {
                        util::open(&u);
                    }
                });
            }
            Act::Reveal(p) => {
                self.expect();
                self.close(false);
                util::thread("open", move || util::reveal(&p));
            }
            Act::Copy(t) => {
                if self.copy(&t) {
                    self.close(true);
                    self.say(tr("Copied"), &t);
                }
            }
            Act::Town(t) => {
                self.st.drafts.insert(Field::Town, TextBox::default());
                self.set_field(None);
                self.set(|c| c.weather.town = Some(t));
            }
            Act::Set(f) => {
                if matches!(self.panel(), Some(What::Settings(_))) {
                    self.set_field(None);
                }
                self.set(|c| f(c));
                if matches!(self.panel(), Some(What::Settings(Page::Look))) {
                    self.st.color_fields();
                }
            }
            Act::Autostart(on) => {
                if let Err(e) = crate::install::set_autostart(on) {
                    self.say(tr("That did not work"), &e.message());
                } else if cfg!(feature = "msi") {
                    self.set(|c| c.general.start_with_windows = on);
                }
                self.st.autostart = crate::install::autostart();
                self.dirty |= topic::VIEW;
            }
            Act::ClaudeSetup => {
                if let Err(e) = crate::install::claude_setup() {
                    self.say(tr("That did not work"), &e);
                }
                self.after(Tick::Claude, 0);
            }
            Act::RefreshClaude => self.refresh_claude(),
            Act::RefreshAi => {
                self.refresh_claude();
                self.refresh_antigravity(true);
            }
            Act::RefreshAntigravity => self.refresh_antigravity(true),
            Act::LookForUpdate => self.look_for_update(),
            Act::Update => {
                if cfg!(feature = "msi") {
                    return;
                }
                if let (Some(r), false) = (self.st.update.newer().cloned(), self.st.update.busy()) {
                    self.st.update.stage = Stage::Fetching(0.0);
                    self.dirty |= topic::UPDATE;
                    crate::update::fetch(&self.link, r, self.run.trial);
                }
            }
            Act::ColorPicker => {
                self.close(false);
                crate::pick::colour(&self.link);
            }
            Act::Quit => self.quit(),
            Act::RestartExplorer => util::thread("explorer", || {
                let mut pids: Vec<u32> = taskbar::explorer_bars().into_iter().map(wins::pid).collect();
                pids.dedup();
                for p in pids {
                    wins::end(p);
                }
                // Windows usually starts it again by itself.
                std::thread::sleep(Duration::from_secs(3));
                if taskbar::explorer_bars().is_empty() {
                    util::run("explorer.exe", "", false);
                }
            }),
        }
    }

    fn windows_of(&self, id: &str, monitor: isize) -> Vec<isize> {
        self.st.windows_on(id, monitor).iter().map(|w| w.hwnd).collect()
    }
    /// A click on an app: start it, bring it forward, put it away, or go to its next window.
    fn app(&mut self, id: &str, monitor: isize) {
        let w = self.windows_of(id, monitor);
        let front = w.iter().position(|h| *h == self.st.active);
        let away = front.is_some_and(|i| self.st.wins.iter().any(|x| x.hwnd == w[i] && x.minimized));
        let Some(first) = w.first().copied() else {
            return self.launch(id.to_string(), false);
        };
        let buttons = &self.st.cfg.bar.buttons;
        if w.len() > 1 && buttons.click == ClickAction::List {
            self.open(What::Windows(id.into()), Some(monitor), None);
            return;
        }
        match front.filter(|_| !away) {
            Some(_) if w.len() == 1 && !buttons.minimize_active || w.len() > 1 && buttons.click == ClickAction::Recent => self.close(false),
            Some(i) if w.len() == 1 => {
                self.close(false);
                self.poke(id, Poke::Dip);
                wins::minimize(w[i]);
            }
            Some(_) => {
                self.close(false);
                self.poke(id, Poke::Hop(STEP));
                // The one at the very back comes next, so clicking again goes through all of them.
                wins::activate(*w.last().unwrap());
            }
            None => {
                self.close(false);
                self.poke(id, Poke::Hop(STEP));
                wins::activate(first);
            }
        }
    }
    /// A click on something an app said: bring it forward. Unlike a click on its icon, this never puts it away.
    fn show(&mut self, id: &str) {
        // On whatever screen it is.
        let all: Vec<isize> = self.st.wins.iter().filter(|w| self.st.owner.get(&w.hwnd).is_some_and(|o| o == id)).map(|w| w.hwnd).collect();
        let Some(w) = smooth_core::tasks::to_show(&all, self.st.active) else {
            return self.launch(id.to_string(), false);
        };
        self.close(false);
        self.poke(id, Poke::Hop(STEP));
        wins::activate(w);
    }
    fn launch(&mut self, id: String, admin: bool) {
        let Some(target) = self.st.target(&id) else {
            self.say(tr("Profile shortcut"), tr("Choose a shortcut for this profile."));
            return;
        };
        let key = self.st.button_key(&id);
        if self.st.cfg.bar.grouping.links.contains_key(key) && apps::shortcut_profile(&target).as_deref() != Some(key) {
            self.say(tr("Profile shortcut"), tr("Choose a shortcut for this profile."));
            return;
        }
        self.expect();
        self.close(false);
        self.starts(&id);
        util::thread("launch", move || {
            apps::launch(&target, admin);
        });
    }
    fn timer(&mut self, secs: i64, focus: bool) {
        self.st.timer = Some(Timer { total: secs, ends: Instant::now() + Duration::from_secs(secs.max(1) as u64), paused: None, focus });
        self.cancel(Tick::Second);
        self.dirty |= topic::TIMER;
        if self.panel() == Some(&What::Start) {
            self.close(true);
        }
    }
    fn dismiss(&mut self, id: u32) {
        if id != 0 {
            let _ = self.to.notes.send(notify::Cmd::Remove(id));
            self.st.notes.retain(|n| n.id != id);
        }
        if self.st.toast.as_ref().is_some_and(|t| t.note.id == id) {
            self.st.toast = None;
        }
        self.dirty |= topic::NOTES;
    }
    pub fn tray_icon(&mut self, i: usize, at: At, c: tray::Click) {
        // Keyboard users can have their pointer on an entirely different monitor.
        if let (Some(t), Some(screen)) = (self.st.tray.get(i).cloned(), self.screen(at.monitor)) {
            let x = screen.m.x + (at.x * screen.scale).round() as i32;
            let y = screen.m.y + (at.y * screen.scale).round() as i32;
            // Some programs open their menu with the left button too.
            if c == tray::Click::Right || self.shown.panel.is_none() {
                self.begin_tray_menu(screen.input, t.hwnd, tray::owner_pid(&t));
            }
            tray::click(&t, c, x, y);
        }
    }
    pub fn copy(&self, t: &str) -> bool {
        // Automatic checks leave the user's clipboard alone.
        if self.run.hands_off {
            return true;
        }
        clipboard::write(self.link_host(), &clipboard::Clip::Text(t.into()))
    }
    fn todos_changed(&mut self) {
        self.unsaved.todos = true;
        self.after(Tick::Save, 500);
        self.dirty |= topic::LISTS;
    }
    fn events_changed(&mut self) {
        self.unsaved.own = true;
        self.after(Tick::Save, 500);
        self.dirty |= topic::AGENDA;
    }

    /// Enter in a field, or the button next to it.
    pub fn submit(&mut self, f: Field) {
        let text = self.st.draft(f).trim().to_string();
        let clear = |a: &mut App| {
            a.st.drafts.insert(f, TextBox::default());
            a.dirty |= topic::EDIT;
        };
        match f {
            Field::FindSetting => {
                if let Some(cmd) = crate::views::settings::find::first(&text) {
                    self.design(cmd, self.st.monitor);
                }
            }
            Field::FindApp => {
                let m = self.st.monitor;
                if let Some(ctx) = self.screen(m).map(|s| s.ctx) {
                    if let Some((_, act)) = crate::views::widgets::more(&self.st, ctx).into_iter().next() {
                        self.act(act, self.keyboard());
                    }
                }
            }
            Field::Search | Field::Filter | Field::Clips => {}
            Field::Todo | Field::Agenda => {
                let today = self.st.today();
                let Some(e) = quickadd::parse(&text, today) else { return };
                // On another day's page a day has to be named only to mean a different one.
                let day = if f == Field::Agenda && e.day == today { self.st.day } else { e.day };
                match (f, e.minutes) {
                    (Field::Todo, None) => {
                        self.st.todos.push(Todo { text: e.title, done: false, day });
                        self.todos_changed();
                    }
                    (_, m) => {
                        self.st.own.push(OwnEvent { title: e.title, start: day.at(m.unwrap_or(0)) });
                        self.events_changed();
                        if f == Field::Todo {
                            self.st.day = day;
                        }
                    }
                }
                clear(self);
            }
            Field::Timer => {
                if let Some(s) = quickadd::duration(&text) {
                    clear(self);
                    self.set_field(None);
                    self.timer(s, false);
                }
            }
            Field::WifiPassword => {
                if let Some(ssid) = self.st.wifi_ask.take() {
                    let _ = self.to.net.send(net::Cmd::Connect(ssid, Some(self.st.draft(f).to_string())));
                }
                clear(self);
                self.set_field(None);
                self.dirty |= topic::VIEW;
            }
            Field::Town => {
                if let Some(t) = self.st.towns.first().cloned() {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| c.weather.town = Some(t));
                }
            }
            Field::Calendar => {
                let url = text.replacen("webcal://", "https://", 1);
                if url.starts_with("http://") {
                    self.say(tr("Only addresses that start with https:// work"), "");
                } else if url.starts_with("https://") {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| {
                        if !c.feeds.calendars.contains(&url) {
                            c.feeds.calendars.push(url)
                        }
                    });
                }
            }
            Field::Limits => {
                // Explorer copies paths in quotes.
                let from = text.trim().trim_matches('"').to_string();
                if from.starts_with("http://") {
                    self.say(tr("Only addresses that start with https:// work"), "");
                } else if from.starts_with("https://") || std::path::Path::new(&from).is_file() {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| {
                        if !c.ai.sources.contains(&from) {
                            c.ai.sources.push(from)
                        }
                    });
                } else if !from.is_empty() {
                    self.say(tr("There is no such file"), &from);
                }
            }
            Field::DisplayColor(_)
            | Field::Hex(_)
            | Field::Number(_)
            | Field::PresetName
            | Field::Name
            | Field::HomeText
            | Field::Alias
            | Field::BadgeColor
            | Field::FolderName
            | Field::GamePaths
            | Field::Font
            | Field::Github
            | Field::BluetoothName(_) => self.set_field(None),
        }
    }
    /// Fields that hold a setting take effect when they are left.
    pub fn commit_field(&mut self) {
        let Some(f) = self.st.field else { return };
        let t = self.st.draft(f).trim().to_string();
        match f {
            Field::DisplayColor(id) => {
                let Some(key) = self.st.displays.iter().find(|d| d.screen.id == id).map(|m| m.key.clone()) else { return };
                let valid = smooth_core::color::Color::parse(&t);
                if valid.is_some() || t.is_empty() {
                    self.set(|c| {
                        let f = &mut c.context.screens.entry(key).or_default().finish;
                        f.paint = valid.map(|_| smooth_core::appearance::Paint::Custom);
                        f.color = valid.map(|color| color.hex().to_uppercase());
                    });
                } else {
                    self.st.editor.message = tr("Enter a colour like #83ABFF.").into();
                }
                self.st.drafts.remove(&f);
            }
            Field::Hex(sw) => {
                let scope = self.st.editor.scope;
                if t.is_empty() || smooth_core::color::Color::parse(&t).is_some() {
                    let old = sw.value(&self.st.cfg, scope);
                    if t != old && !(t.is_empty() && old == "windows") {
                        self.set(|c| sw.set(c, scope, &t));
                    }
                } else {
                    self.st.editor.message = tr("Enter a colour like #83ABFF.").into();
                }
                self.st.color_fields();
            }
            Field::Number(k) => {
                if let Ok(n) = t.parse::<i32>() {
                    self.set(k.assign(&self.st, Some(n)));
                }
                self.st.drafts.remove(&f);
            }
            Field::Name => self.set(|c| c.general.name = t),
            Field::HomeText => self.set(|c| c.bar.home_tile.text = t.chars().take(80).collect()),
            Field::Alias | Field::BadgeColor | Field::FolderName => {
                let Some(key) = self.st.editing_button.clone() else { return };
                if f == Field::BadgeColor && !t.is_empty() && smooth_core::color::Color::parse(&t).is_none() {
                    self.say(tr("Colour"), tr("Enter a colour like #83ABFF."));
                    return;
                }
                self.set(|c| {
                    let rule = &mut c.bar.grouping;
                    let map = match f {
                        Field::Alias => &mut rule.aliases,
                        Field::FolderName => &mut rule.folders,
                        _ => &mut rule.colors,
                    };
                    if t.is_empty() {
                        map.remove(&key);
                    } else {
                        map.insert(key, t.chars().take(40).collect());
                    }
                });
            }
            Field::Font => self.set(|c| c.look.font = t),
            Field::GamePaths => {
                let paths = t.split([';', '\n', '\r']).map(|path| path.trim().trim_matches('"').replace('/', "\\").to_lowercase()).filter(|path| !path.is_empty()).take(32).collect();
                self.set(|c| c.games.exes = paths);
            }
            Field::Github => {
                // A pasted address of the profile is fine too.
                let name = t.trim_end_matches('/').rsplit(['/', '@']).next().unwrap_or("").to_string();
                self.set(|c| c.feeds.github = name)
            }
            Field::BluetoothName(key) => {
                let Some(name) = self.st.net.devices.iter().find(|d| bluetooth_key(&d.name) == key).map(|d| d.name.clone()) else {
                    self.st.drafts.remove(&f);
                    return;
                };
                let label = t.chars().filter(|c| !c.is_control()).take(40).collect::<String>();
                self.set(|c| {
                    if label.is_empty() {
                        let remove = c.bluetooth.devices.get_mut(&name).is_some_and(|v| {
                            v.label.clear();
                            v.icon == BluetoothIcon::Auto
                        });
                        if remove {
                            c.bluetooth.devices.remove(&name);
                        }
                    } else {
                        c.bluetooth.devices.entry(name).or_default().label = label;
                    }
                });
                self.st.drafts.remove(&f);
            }
            _ => {}
        }
    }

    /// The colour under the pointer, and the click that takes it.
    pub fn picked(&mut self, p: Option<(smooth_core::color::Color, i32, i32, bool)>) {
        self.shown.picker = None;
        self.dirty |= topic::VIEW;
        let Some((c, x, y, taken)) = p else { return };
        let hex = c.hex();
        if taken {
            self.copy(&hex);
            self.keep(StashKind::Text(hex.clone()));
            self.say(tr("Copied"), &hex);
        } else {
            self.cursor_tip(hex, x, y);
        }
    }

    /// To-dos ticked off before today have done their duty.
    pub fn tidy(&mut self) {
        let today = self.st.today();
        self.st.todos.retain(|t| !(t.done && t.day < today));
        let old = self.st.now - 90 * 86400;
        self.st.own.retain(|e| e.start > old);
    }
}
