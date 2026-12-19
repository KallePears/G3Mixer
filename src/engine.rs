use crate::actions;
use crate::audio::{self, Audio, Output};
use crate::config::{Config, PadAction};
use crate::g3::{self, Cmd, Event};
use crate::presence::{self, Song};
use crate::protocol::{Lights, FADERS, NOISE_LEVELS, PADS};
use crate::sys;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::window::Color;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, State, Theme};

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Level { fader: usize, value: u8 },
    ToggleMute { fader: usize },
    Assign { exe: String, fader: usize },
    Rename { fader: usize, name: String },
    Output { id: String },
    Rank { id: String, step: Step },
    Setting { setting: Setting, on: bool },
    Lights { lights: Lights },
    Pad { pad: usize, action: PadAction },
    ToggleMonitor,
    StepNoise,
    ResetRouting,
    CloseArena,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Up,
    Down,
    Add,
    Remove,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    AutoOutput,
    Login,
    Dark,
    ShowLevels,
    Presence,
    Scaling,
}

enum Msg {
    Request(Request),
    Sessions,
    Drift,
    Say(String),
    Quit(Sender<()>),
}

#[derive(Serialize, Clone, Default, PartialEq)]
pub struct AppView {
    exe: String,
    name: String,
    running: bool,
    playing: bool,
}

#[derive(Serialize, Clone, Default, PartialEq)]
pub struct FaderView {
    name: String,
    level: u8,
    muted: bool,
    everything_else: bool,
    apps: Vec<AppView>,
}

#[derive(Serialize, Clone, Default, PartialEq)]
pub struct OutputView {
    id: String,
    name: String,
    current: bool,
    rank: Option<usize>,
    fallback: bool,
    connected: bool,
}

#[derive(Serialize, Clone, Default, PartialEq)]
pub struct Snapshot {
    connected: bool,
    mic_connected: bool,
    mic: Option<u8>,
    arena: bool,
    login: bool,
    auto: bool,
    dark: bool,
    show_levels: bool,
    presence: bool,
    scaling: bool,
    song: Option<Song>,
    lights: Lights,
    pads: Vec<PadAction>,
    pad_lights: Vec<bool>,
    monitor: bool,
    noise: u8,
    audio_ok: bool,
    faders: Vec<FaderView>,
    outputs: Vec<OutputView>,
    notice: String,
    notice_id: u32,
}

pub struct Bus {
    tx: Sender<Msg>,
    snap: Arc<Mutex<Snapshot>>,
}

fn display_name(exe: &str) -> String {
    match exe {
        audio::SYSTEM => "System sounds".into(),
        "tidalplayer.exe" => "TIDAL".into(),
        "discord.exe" => "Discord".into(),
        "librewolf.exe" => "LibreWolf".into(),
        "steam.exe" | "steamwebhelper.exe" => "Steam".into(),
        "javaw.exe" => "Minecraft Java".into(),
        "minecraft.exe" => "Minecraft".into(),
        "overwatch.exe" => "Overwatch".into(),
        "xboxpcapp.exe" => "Xbox".into(),
        _ => capitalize(exe.strip_suffix(".exe").unwrap_or(exe)),
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

struct Engine {
    app: AppHandle,
    dir: PathBuf,
    cfg: Config,
    g3: Sender<Cmd>,
    inbox: Sender<Msg>,
    wake: audio::Wake,
    audio: Option<Audio>,
    outputs: Vec<Output>,
    current: Option<String>,
    last_auto: Option<String>,
    connected: bool,
    mic: Option<Option<u8>>,
    song: Option<Song>,
    presence: Arc<AtomicBool>,
    arena: bool,
    login: bool,
    notice: String,
    notice_id: u32,
    save_at: Option<Instant>,
    save_failed: bool,
    pad_lights: [bool; PADS],
    shared: Arc<Mutex<Snapshot>>,
}

impl Engine {
    fn apply(&mut self) {
        if self.arena {
            return;
        }
        let targets: Vec<(u8, bool)> = self.cfg.faders.iter().map(|f| (f.level, f.muted)).collect();
        let cfg = &self.cfg;
        if let Some(a) = self.audio.as_ref() {
            a.apply(|exe| targets[cfg.fader_for(exe)]);
        }
    }

    fn save_soon(&mut self) {
        self.save_at = Some(Instant::now() + Duration::from_millis(800));
    }

    fn save(&mut self) {
        match self.cfg.save(&self.dir) {
            Ok(()) => self.save_failed = false,
            Err(e) if !self.save_failed => {
                self.save_failed = true;
                self.say(&format!("Couldn't save your settings: {e}"));
            }
            Err(_) => {}
        }
    }

    fn device(&self, cmd: Cmd) {
        let _ = self.g3.send(cmd);
    }

    fn press(&mut self, keys: &[u16]) {
        if actions::press(keys).is_err() {
            self.say(
                "Windows blocked the key press. It can't reach apps running as administrator.",
            );
        }
    }

    fn say(&mut self, text: &str) {
        self.notice = text.to_string();
        self.notice_id += 1;
    }

    fn visible(&self, o: &Output) -> bool {
        !self.cfg.hidden_outputs.contains(&o.id)
            && !o.name.contains("Maono Arena")
            && !o.name.contains("G3 PC-2")
    }

    fn refresh_outputs(&mut self) {
        if let Some(a) = &self.audio {
            self.outputs = a.outputs();
            self.current = a.default_output();
        }
        let mut learned = false;
        for o in &self.outputs {
            if self.cfg.names.get(&o.id) != Some(&o.name) && !o.name.is_empty() {
                self.cfg.names.insert(o.id.clone(), o.name.clone());
                learned = true;
            }
        }
        if learned {
            self.save_soon();
        }
    }

    fn set_output(&mut self, id: &str) -> Result<(), String> {
        let audio = self.audio.as_ref().ok_or("Windows audio isn't available")?;
        audio.set_default_output(id).map_err(|e| e.message())?;
        self.current = Some(id.to_string());
        Ok(())
    }

    fn auto_switch(&mut self) {
        if !self.cfg.auto_output || self.arena {
            return;
        }
        let present = |id: &String| self.outputs.iter().any(|o| &o.id == id);
        let target = self
            .cfg
            .ranking
            .iter()
            .find(|id| present(id))
            .or_else(|| Some(&self.cfg.fallback).filter(|id| present(id)))
            .cloned();
        let Some(target) = target else { return };
        if self.current.as_ref() == Some(&target) {
            self.last_auto = Some(target);
            return;
        }
        if self.last_auto.as_ref() != Some(&target) {
            self.last_auto = Some(target.clone());
            let _ = self.set_output(&target);
        }
    }

    fn tick(&mut self) {
        let arena = sys::arena_running();
        if arena != self.arena {
            self.arena = arena;
            self.device(Cmd::Pause(arena));
        }
        if self.audio.is_none() {
            self.audio = Audio::new(self.wake.clone()).ok();
        }
        self.refresh_outputs();
        if let Some(a) = self.audio.as_mut() {
            a.refresh_sessions();
        }
        self.apply();
        self.auto_switch();
        self.update_pad_lights();
    }

    fn handle(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Request(request) => self.request(request),
            Msg::Sessions => {
                if let Some(a) = self.audio.as_mut() {
                    a.refresh_sessions();
                }
                self.apply();
            }
            Msg::Drift => self.apply(),
            Msg::Say(text) => self.say(&text),
            Msg::Quit(done) => {
                let (tx, rx) = channel();
                if self.g3.send(Cmd::Release(tx)).is_ok() {
                    let _ = rx.recv_timeout(Duration::from_millis(1200));
                }
                self.save();
                let _ = done.send(());
                return false;
            }
        }
        true
    }

    fn request(&mut self, request: Request) {
        match request {
            Request::Level { fader, value } if fader < FADERS => {
                let value = value.min(100);
                self.cfg.faders[fader].level = value;
                self.device(Cmd::Level(fader, value));
                self.apply();
                self.save_soon();
            }
            Request::ToggleMute { fader } if fader < FADERS => self.toggle_mute(fader),
            Request::Assign { exe, fader } if fader < FADERS => {
                for f in &mut self.cfg.faders {
                    f.apps.retain(|a| a != &exe);
                }
                if !self.cfg.faders[fader].everything_else {
                    self.cfg.faders[fader].apps.push(exe);
                }
                self.apply();
                self.save_soon();
            }
            Request::Rename { fader, name } if fader < FADERS => {
                let name = name.trim();
                if !name.is_empty() {
                    self.cfg.faders[fader].name = name.chars().take(16).collect();
                    self.save_soon();
                }
            }
            Request::Output { id } => self.choose_output(&id),
            Request::Rank { id, step } => self.rank(id, step),
            Request::Setting { setting, on } => self.set(setting, on),
            Request::Lights { lights } => {
                let lights = lights.sanitized();
                if lights != self.cfg.lights {
                    self.cfg.lights = lights;
                    self.device(Cmd::Lights(lights));
                    self.save_soon();
                }
            }
            Request::Pad { pad, action } if pad < PADS => {
                self.cfg.pads[pad] = action;
                self.update_pad_lights();
                self.save_soon();
            }
            Request::ToggleMonitor => {
                self.cfg.monitor = !self.cfg.monitor;
                self.send_keys();
            }
            Request::StepNoise => {
                self.cfg.noise = (self.cfg.noise + 1) % NOISE_LEVELS;
                self.send_keys();
            }
            Request::ResetRouting => {
                let result = self.audio.as_ref().map(|a| a.reset_app_routing());
                self.say(match result {
                    Some(Ok(())) => "Every app now plays through the Windows default output.",
                    _ => "Couldn't reset app routing. Use Reset in Settings › Sound › Volume mixer instead.",
                });
            }
            Request::CloseArena => {
                sys::close_arena();
                thread::sleep(Duration::from_millis(400));
                self.tick();
            }
            _ => {}
        }
    }

    fn choose_output(&mut self, id: &str) {
        self.cfg.auto_output = false;
        if let Err(e) = self.set_output(id) {
            self.say(&format!(
                "Windows didn't switch to that output ({e}). Try again, or pick it in Sound settings."
            ));
        }
        self.save_soon();
    }

    fn rank(&mut self, id: String, step: Step) {
        let ranking = &mut self.cfg.ranking;
        let at = ranking.iter().position(|x| *x == id);
        match (step, at) {
            (Step::Add, None) => ranking.push(id),
            (Step::Remove, Some(i)) => {
                ranking.remove(i);
            }
            (Step::Up, Some(i)) if i > 0 => ranking.swap(i, i - 1),
            (Step::Down, Some(i)) if i + 1 < ranking.len() => ranking.swap(i, i + 1),
            _ => return,
        }
        self.last_auto = None;
        self.auto_switch();
        self.save_soon();
    }

    fn set(&mut self, setting: Setting, on: bool) {
        match setting {
            Setting::AutoOutput => {
                self.cfg.auto_output = on;
                self.last_auto = None;
                self.auto_switch();
            }
            Setting::Login => {
                if let Err(e) = sys::set_launch_at_login(on) {
                    self.say(&format!("Couldn't change Start with Windows: {e}"));
                }
                self.login = sys::launch_at_login();
                return;
            }
            Setting::Dark => {
                self.cfg.dark = on;
                apply_theme(&self.app, on);
            }
            Setting::ShowLevels => self.cfg.show_levels = on,
            Setting::Presence => {
                self.cfg.presence = on;
                self.presence.store(on, Ordering::Relaxed);
            }
            Setting::Scaling => {
                self.cfg.scaling = on;
                apply_scaling(&self.app, on);
            }
        }
        self.save_soon();
    }

    fn send_keys(&mut self) {
        self.device(Cmd::Keys(g3::Keys {
            monitor: self.cfg.monitor,
            noise: self.cfg.noise,
        }));
        self.save_soon();
    }

    fn toggle_mute(&mut self, i: usize) {
        let m = !self.cfg.faders[i].muted;
        self.cfg.faders[i].muted = m;
        self.device(Cmd::Mute(i, m));
        self.apply();
        self.update_pad_lights();
        self.save_soon();
    }

    fn on_g3(&mut self, e: Event) {
        match e {
            Event::Connected => self.connected = true,
            Event::Disconnected => self.connected = false,
            Event::Fader(i, v) => {
                if self.cfg.faders[i].level != v {
                    self.cfg.faders[i].level = v;
                    self.apply();
                    self.save_soon();
                }
            }
            Event::MuteButton(i) => self.toggle_mute(i),
            Event::Keys(k) => {
                self.cfg.monitor = k.monitor;
                self.cfg.noise = k.noise;
                self.save_soon();
            }
            Event::Pad(k, 1) => self.run_pad(k),
            Event::Pad(_, _) => {}
        }
    }

    fn run_pad(&mut self, k: usize) {
        match self.cfg.pads[k].clone() {
            PadAction::None => self.say(&format!(
                "Pad {} doesn't do anything yet. Click it on screen to pick an action.",
                k + 1
            )),
            PadAction::PlayPause => self.press(&[actions::PLAY_PAUSE]),
            PadAction::NextTrack => self.press(&[actions::NEXT_TRACK]),
            PadAction::PreviousTrack => self.press(&[actions::PREVIOUS_TRACK]),
            PadAction::MicMute => match self.audio.as_ref().and_then(|a| a.toggle_mic()) {
                Some(true) => self.say("Microphone muted"),
                Some(false) => self.say("Microphone unmuted"),
                None => self.say("Couldn't find a default microphone to mute."),
            },
            PadAction::MuteFader { fader } if fader < FADERS => self.toggle_mute(fader),
            PadAction::Output { id } => self.choose_output(&id),
            PadAction::Shortcut { keys, .. } => self.press(&keys),
            PadAction::Open { target, .. } => {
                let inbox = self.inbox.clone();
                actions::open(&target, move |text| {
                    let _ = inbox.send(Msg::Say(text));
                });
            }
            _ => {}
        }
        self.update_pad_lights();
    }

    fn update_pad_lights(&mut self) {
        let mic = self.cfg.pads.contains(&PadAction::MicMute)
            && self.audio.as_ref().and_then(|a| a.mic_muted()) == Some(true);
        let lights = std::array::from_fn(|k| match &self.cfg.pads[k] {
            PadAction::MicMute => mic,
            PadAction::MuteFader { fader } => self.cfg.faders.get(*fader).is_some_and(|f| f.muted),
            _ => false,
        });
        if lights != self.pad_lights {
            self.pad_lights = lights;
            self.device(Cmd::PadLights(lights));
        }
    }

    fn fader_views(&self) -> Vec<FaderView> {
        let sessions = self.audio.as_ref().map(|a| a.sessions()).unwrap_or(&[]);
        self.cfg
            .faders
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let mut exes: Vec<String> = f.apps.clone();
                for s in sessions {
                    if self.cfg.fader_for(&s.exe) == i && !exes.contains(&s.exe) {
                        exes.push(s.exe.clone());
                    }
                }
                let mut apps: Vec<AppView> = exes
                    .into_iter()
                    .map(|exe| AppView {
                        name: display_name(&exe),
                        running: sessions.iter().any(|s| s.exe == exe),
                        playing: sessions.iter().any(|s| s.exe == exe && s.active),
                        exe,
                    })
                    .collect();
                apps.sort_by(|a, b| {
                    b.running
                        .cmp(&a.running)
                        .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                FaderView {
                    name: f.name.clone(),
                    level: f.level,
                    muted: f.muted,
                    everything_else: f.everything_else,
                    apps,
                }
            })
            .collect()
    }

    fn output_views(&self) -> Vec<OutputView> {
        let mut outputs: Vec<OutputView> = self
            .outputs
            .iter()
            .filter(|o| self.visible(o))
            .map(|o| OutputView {
                id: o.id.clone(),
                name: o.name.clone(),
                current: self.current.as_ref() == Some(&o.id),
                rank: self.cfg.ranking.iter().position(|r| r == &o.id),
                fallback: o.id == self.cfg.fallback,
                connected: true,
            })
            .collect();
        for (rank, id) in self.cfg.ranking.iter().enumerate() {
            if !outputs.iter().any(|o| &o.id == id) {
                outputs.push(OutputView {
                    id: id.clone(),
                    name: self
                        .cfg
                        .names
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| "Unknown device".into()),
                    current: false,
                    rank: Some(rank),
                    fallback: false,
                    connected: false,
                });
            }
        }
        outputs.sort_by_key(|o| {
            (
                o.rank.unwrap_or(usize::MAX),
                o.fallback,
                o.name.to_lowercase(),
            )
        });
        outputs
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            connected: self.connected,
            mic_connected: self.mic.is_some(),
            mic: self.mic.flatten(),
            arena: self.arena,
            login: self.login,
            auto: self.cfg.auto_output,
            dark: self.cfg.dark,
            show_levels: self.cfg.show_levels,
            presence: self.cfg.presence,
            scaling: self.cfg.scaling,
            song: self.song.clone(),
            lights: self.cfg.lights,
            pads: self.cfg.pads.to_vec(),
            pad_lights: self.pad_lights.to_vec(),
            monitor: self.cfg.monitor,
            noise: self.cfg.noise,
            audio_ok: self.audio.is_some(),
            faders: self.fader_views(),
            outputs: self.output_views(),
            notice: self.notice.clone(),
            notice_id: self.notice_id,
        }
    }

    fn publish(&mut self) {
        let snap = self.snapshot();
        let mut shared = self.shared.lock().unwrap();
        if *shared != snap {
            *shared = snap.clone();
            drop(shared);
            let _ = self.app.emit("state", snap);
        }
    }

    fn run(
        mut self,
        rx: Receiver<Msg>,
        g3_rx: Receiver<Event>,
        mic_rx: Receiver<Option<Option<u8>>>,
        song_rx: Receiver<Option<Song>>,
    ) {
        let mut next_tick = Instant::now();
        let mut next_check = Instant::now();
        loop {
            let mut dirty = false;
            while let Ok(ev) = g3_rx.try_recv() {
                self.on_g3(ev);
                dirty = true;
            }
            while let Ok(m) = mic_rx.try_recv() {
                self.mic = m;
                dirty = true;
            }
            while let Ok(s) = song_rx.try_recv() {
                self.song = s;
                dirty = true;
            }
            match rx.recv_timeout(Duration::from_millis(15)) {
                Ok(msg) => {
                    if !self.handle(msg) {
                        return;
                    }
                    dirty = true;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if Instant::now() >= next_tick {
                self.tick();
                next_tick = Instant::now() + Duration::from_secs(1);
                dirty = true;
            }
            if Instant::now() >= next_check {
                self.apply();
                next_check = Instant::now() + Duration::from_millis(250);
            }
            if self.save_at.is_some_and(|t| Instant::now() >= t) {
                self.save_at = None;
                self.save();
            }
            if dirty {
                self.publish();
            }
        }
    }
}

pub fn apply_theme(app: &AppHandle, dark: bool) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_theme(Some(if dark { Theme::Dark } else { Theme::Light }));
        let _ = w.set_background_color(Some(if dark {
            Color(0x1b, 0x1e, 0x22, 255)
        } else {
            Color(0xe3, 0xe5, 0xe8, 255)
        }));
    }
}

pub fn apply_scaling(app: &AppHandle, on: bool) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_resizable(on);
        let _ = w.set_maximizable(on);
        if !on {
            let _ = w.unmaximize();
            let _ = w.set_size(LogicalSize::new(1080.0, 660.0));
        }
    }
}

pub fn start(app: AppHandle, dir: PathBuf) -> Bus {
    let (tx, rx) = channel::<Msg>();
    let (cfg, problem) = Config::load(&dir);
    apply_theme(&app, cfg.dark);
    apply_scaling(&app, cfg.scaling);
    let shared = Arc::new(Mutex::new(Snapshot {
        dark: cfg.dark,
        ..Snapshot::default()
    }));
    let snap = shared.clone();
    let wake_tx = tx.clone();
    let inbox = tx.clone();
    let wake: audio::Wake = Arc::new(move |sessions_changed| {
        let _ = wake_tx.send(if sessions_changed {
            Msg::Sessions
        } else {
            Msg::Drift
        });
    });
    thread::spawn(move || {
        let (g3_tx, g3_rx) = channel();
        let arena = sys::arena_running();
        let keys = g3::Keys {
            monitor: cfg.monitor,
            noise: cfg.noise.min(NOISE_LEVELS - 1),
        };
        let g3 = g3::spawn(
            g3_tx,
            cfg.faders.iter().map(|f| (f.level, f.muted)).collect(),
            cfg.lights,
            keys,
            arena,
        );
        let presence_on = cfg.presence;
        let engine = Engine {
            app,
            dir,
            cfg,
            g3,
            inbox,
            audio: Audio::new(wake.clone()).ok(),
            wake,
            outputs: Vec::new(),
            current: None,
            last_auto: None,
            connected: false,
            mic: None,
            song: None,
            presence: Arc::new(AtomicBool::new(presence_on)),
            arena,
            login: sys::launch_at_login(),
            notice_id: problem.is_some() as u32,
            notice: problem.unwrap_or_default(),
            save_at: None,
            save_failed: false,
            pad_lights: [false; PADS],
            shared,
        };
        let (mic_tx, mic_rx) = channel();
        crate::mic::spawn(mic_tx);
        let (song_tx, song_rx) = channel();
        presence::spawn(engine.presence.clone(), song_tx);
        engine.run(rx, g3_rx, mic_rx, song_rx);
    });
    Bus { tx, snap }
}

pub fn shutdown(app: &AppHandle) {
    if let Some(bus) = app.try_state::<Bus>() {
        let (tx, rx) = channel();
        if bus.tx.send(Msg::Quit(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_millis(2000));
        }
    }
}

#[tauri::command]
pub fn get_state(bus: State<Bus>) -> Snapshot {
    bus.snap.lock().unwrap().clone()
}

#[tauri::command]
pub fn send(bus: State<Bus>, request: Request) {
    let _ = bus.tx.send(Msg::Request(request));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Request {
        serde_json::from_str(json).unwrap_or_else(|e| panic!("{json}: {e}"))
    }

    #[test]
    fn requests_from_the_window_parse() {
        let sent = [
            r#"{"type":"level","fader":0,"value":50}"#,
            r#"{"type":"toggle_mute","fader":1}"#,
            r#"{"type":"assign","exe":"discord.exe","fader":3}"#,
            r#"{"type":"rename","fader":2,"name":"Games"}"#,
            r#"{"type":"output","id":"{0.0.0.00000000}.{x}"}"#,
            r#"{"type":"rank","id":"x","step":"up"}"#,
            r#"{"type":"rank","id":"x","step":"remove"}"#,
            r#"{"type":"setting","setting":"show_levels","on":true}"#,
            r#"{"type":"setting","setting":"auto_output","on":false}"#,
            r#"{"type":"lights","lights":{"ring":"solid","brightness":40}}"#,
            r#"{"type":"pad","pad":0,"action":{"kind":"open","target":"C:\\x.exe","label":"X"}}"#,
            r#"{"type":"toggle_monitor"}"#,
            r#"{"type":"step_noise"}"#,
            r#"{"type":"reset_routing"}"#,
            r#"{"type":"close_arena"}"#,
        ];
        for json in sent {
            parse(json);
        }
        assert!(matches!(
            parse(r#"{"type":"rank","id":"x","step":"down"}"#),
            Request::Rank {
                step: Step::Down,
                ..
            }
        ));
        assert!(serde_json::from_str::<Request>(r#"{"type":"set_level"}"#).is_err());
    }
}
