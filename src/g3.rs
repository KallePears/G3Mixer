use crate::protocol::{self, Input, Lights, FADERS, PADS};
use hidapi::{HidApi, HidDevice, HidError, HidResult};
use std::convert::Infallible;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

const VID: u16 = 0x352f;
const PID: u16 = 0x0010;
const CONTROL_INTERFACE: i32 = 6;

pub enum Cmd {
    Level(usize, u8),
    Mute(usize, bool),
    Lights(Lights),
    PadLights([bool; PADS]),
    Keys(Keys),
    Pause(bool),
    Release(Sender<()>),
}

pub enum Event {
    Connected,
    Disconnected,
    Fader(usize, u8),
    MuteButton(usize),
    Keys(Keys),
    Pad(usize, u16),
}

#[derive(Clone, Copy, PartialEq)]
pub struct Keys {
    pub monitor: bool,
    pub noise: u8,
}

#[derive(Clone, Copy)]
struct Channel {
    level: u8,
    muted: bool,
}

struct Mixer {
    channels: Vec<Channel>,
    lights: Lights,
    keys: Keys,
    pads: [bool; PADS],
    paused: bool,
}

enum Stop {
    Quit,
    Lost,
}

impl From<HidError> for Stop {
    fn from(_: HidError) -> Self {
        Stop::Lost
    }
}

pub fn spawn(
    events: Sender<Event>,
    initial: Vec<(u8, bool)>,
    lights: Lights,
    keys: Keys,
    paused: bool,
) -> Sender<Cmd> {
    let (tx, rx) = channel();
    let mixer = Mixer {
        channels: initial
            .into_iter()
            .map(|(level, muted)| Channel { level, muted })
            .collect(),
        lights,
        keys,
        pads: [false; PADS],
        paused,
    };
    thread::spawn(move || run(rx, events, mixer));
    tx
}

fn run(rx: Receiver<Cmd>, events: Sender<Event>, mut mixer: Mixer) {
    loop {
        if !mixer.paused {
            if let Some(dev) = open() {
                let stop = match serve(&dev, &rx, &events, &mut mixer) {
                    Ok(never) => match never {},
                    Err(stop) => stop,
                };
                let _ = events.send(Event::Disconnected);
                if let Stop::Quit = stop {
                    return;
                }
            }
        }
        match rx.recv_timeout(Duration::from_millis(1500)) {
            Ok(Cmd::Release(done)) => {
                let _ = done.send(());
                return;
            }
            Ok(cmd) => mixer.remember(cmd),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

impl Mixer {
    fn remember(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Level(i, v) => self.channels[i].level = v,
            Cmd::Mute(i, m) => self.channels[i].muted = m,
            Cmd::Lights(l) => self.lights = l,
            Cmd::PadLights(p) => self.pads = p,
            Cmd::Keys(k) => self.keys = k,
            Cmd::Pause(p) => self.paused = p,
            Cmd::Release(_) => {}
        }
    }
}

fn open() -> Option<HidDevice> {
    let api = HidApi::new().ok()?;
    let mut candidates: Vec<_> = api
        .device_list()
        .filter(|d| d.vendor_id() == VID && d.product_id() == PID)
        .filter(|d| d.interface_number() == CONTROL_INTERFACE || d.usage_page() >= 0xff00)
        .collect();
    candidates.sort_by_key(|d| d.interface_number() != CONTROL_INTERFACE);
    candidates
        .into_iter()
        .find_map(|d| api.open_path(d.path()).ok())
}

fn send(dev: &HidDevice, frame: &[u8]) -> HidResult<()> {
    dev.write(frame)?;
    thread::sleep(Duration::from_millis(3));
    Ok(())
}

fn write(dev: &HidDevice, addr: u16, value: u16) -> HidResult<()> {
    send(dev, &protocol::write_frame(addr, value))
}

fn write_all(dev: &HidDevice, writes: impl IntoIterator<Item = (u16, u16)>) -> HidResult<()> {
    writes
        .into_iter()
        .try_for_each(|(addr, value)| write(dev, addr, value))
}

fn release(dev: &HidDevice) {
    let _ = write_all(
        dev,
        [
            (protocol::CONTROL, 0),
            (protocol::OTG_LEFT, 100),
            (protocol::OTG_RIGHT, 100),
        ],
    );
}

fn pad_lights(
    dev: &HidDevice,
    pads: &[bool; PADS],
    changed: impl Fn(usize) -> bool,
) -> HidResult<()> {
    for k in (0..PADS).filter(|&k| changed(k)) {
        write(dev, protocol::pad_color_addr(k), protocol::PAD_ALERT_COLOR)?;
        write(dev, protocol::pad_light_addr(k), pads[k] as u16)?;
    }
    Ok(())
}

fn push_all(dev: &HidDevice, mixer: &Mixer) -> HidResult<()> {
    write_all(dev, mixer.lights.writes())?;
    write(dev, protocol::MONITOR, mixer.keys.monitor as u16)?;
    write(dev, protocol::NOISE, mixer.keys.noise as u16)?;
    pad_lights(dev, &mixer.pads, |_| true)?;
    for (i, c) in mixer.channels.iter().enumerate() {
        write(dev, protocol::level_addr(i), c.level as u16)?;
        write(
            dev,
            protocol::mute_led_addr(i),
            protocol::mute_led_value(c.muted),
        )?;
    }
    Ok(())
}

fn take_control(dev: &HidDevice, mixer: &Mixer) -> HidResult<()> {
    let mut buf = [0u8; 65];
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1200) {
        if dev.read_timeout(&mut buf, 50)? > 0 {
            break;
        }
    }
    write_all(
        dev,
        [
            (protocol::CONTROL, 1),
            (protocol::OTG_LEFT, 0),
            (protocol::OTG_RIGHT, 0),
        ],
    )?;
    push_all(dev, mixer)?;
    for i in 0..FADERS {
        send(dev, &protocol::read_frame(protocol::fader_addr(i)))?;
    }
    Ok(())
}

fn on_input(
    dev: &HidDevice,
    input: Input,
    events: &Sender<Event>,
    mixer: &mut Mixer,
    dirty: &mut [bool; FADERS],
) -> HidResult<()> {
    let keys_before = mixer.keys;
    match input {
        Input::Fader(i, v) => {
            if mixer.channels[i].level != v {
                mixer.channels[i].level = v;
                dirty[i] = true;
            }
            let _ = events.send(Event::Fader(i, v));
        }
        Input::MuteButton(i) => {
            let _ = events.send(Event::MuteButton(i));
        }
        Input::Resync => push_all(dev, mixer)?,
        Input::MonitorButton => {
            mixer.keys.monitor = !mixer.keys.monitor;
            write(dev, protocol::MONITOR, mixer.keys.monitor as u16)?;
        }
        Input::NoiseButton => {
            mixer.keys.noise = (mixer.keys.noise + 1) % protocol::NOISE_LEVELS;
            write(dev, protocol::NOISE, mixer.keys.noise as u16)?;
        }
        Input::Monitor(on) => mixer.keys.monitor = on,
        Input::Noise(level) => mixer.keys.noise = level,
        Input::Pad(k, v) => {
            let _ = events.send(Event::Pad(k, v));
        }
    }
    if mixer.keys != keys_before {
        let _ = events.send(Event::Keys(mixer.keys));
    }
    Ok(())
}

fn on_cmd(
    dev: &HidDevice,
    cmd: Cmd,
    mixer: &mut Mixer,
    dirty: &mut [bool; FADERS],
) -> Result<(), Stop> {
    match cmd {
        Cmd::Level(i, v) if mixer.channels[i].level != v => {
            mixer.channels[i].level = v;
            dirty[i] = true;
        }
        Cmd::Mute(i, m) => {
            mixer.channels[i].muted = m;
            write(dev, protocol::mute_led_addr(i), protocol::mute_led_value(m))?;
        }
        Cmd::Keys(k) => {
            let before = mixer.keys;
            mixer.keys = k;
            if k.monitor != before.monitor {
                write(dev, protocol::MONITOR, k.monitor as u16)?;
            }
            if k.noise != before.noise {
                write(dev, protocol::NOISE, k.noise as u16)?;
            }
        }
        Cmd::Pause(true) => {
            release(dev);
            mixer.paused = true;
            return Err(Stop::Lost);
        }
        Cmd::Release(done) => {
            release(dev);
            let _ = done.send(());
            return Err(Stop::Quit);
        }
        other => mixer.remember(other),
    }
    Ok(())
}

fn serve(
    dev: &HidDevice,
    rx: &Receiver<Cmd>,
    events: &Sender<Event>,
    mixer: &mut Mixer,
) -> Result<Infallible, Stop> {
    take_control(dev, mixer)?;
    let _ = events.send(Event::Connected);
    let mut buf = [0u8; 65];
    let mut dirty = [false; FADERS];
    let mut sent_lights = mixer.lights;
    let mut sent_pads = mixer.pads;
    let mut read_errors = 0;
    loop {
        match dev.read_timeout(&mut buf, 15) {
            Ok(n) => {
                read_errors = 0;
                for (addr, value) in protocol::parse(&buf[..n]) {
                    if let Some(input) = protocol::decode(addr, value) {
                        on_input(dev, input, events, mixer, &mut dirty)?;
                    }
                }
            }
            Err(_) => {
                read_errors += 1;
                if read_errors >= 5 {
                    return Err(Stop::Lost);
                }
            }
        }
        loop {
            match rx.try_recv() {
                Ok(cmd) => on_cmd(dev, cmd, mixer, &mut dirty)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    release(dev);
                    return Err(Stop::Quit);
                }
            }
        }
        if mixer.lights != sent_lights {
            write_all(dev, mixer.lights.changes(&sent_lights))?;
            sent_lights = mixer.lights;
        }
        if mixer.pads != sent_pads {
            pad_lights(dev, &mixer.pads, |k| mixer.pads[k] != sent_pads[k])?;
            sent_pads = mixer.pads;
        }
        for (i, flag) in dirty.iter_mut().enumerate() {
            if std::mem::take(flag) {
                write(dev, protocol::level_addr(i), mixer.channels[i].level as u16)?;
            }
        }
    }
}
