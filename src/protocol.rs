use serde::{Deserialize, Serialize};

pub const FADERS: usize = 4;
pub const PADS: usize = 4;

pub const CONTROL: u16 = 0x100b;
pub const OTG_LEFT: u16 = 0x2102;
pub const OTG_RIGHT: u16 = 0x2103;
pub const RESYNC: u16 = 0x202b;
pub const MONITOR: u16 = 0x2058;
pub const MONITOR_BUTTON: u16 = 0x2059;
pub const NOISE: u16 = 0x205e;
pub const NOISE_BUTTON: u16 = 0x205f;
pub const NOISE_LEVELS: u8 = 3;

pub const MIC_LINK: u16 = 0x41;
pub const MIC_SYNC: u16 = 0x45;
pub const MIC_BATTERY: [u16; 2] = [0x209e, 0x289e];

pub fn level_addr(i: usize) -> u16 {
    0x202d + 3 * i as u16
}

pub fn fader_addr(i: usize) -> u16 {
    0x202e + 3 * i as u16
}

pub fn mute_led_addr(i: usize) -> u16 {
    0x203e + 3 * i as u16
}

pub fn mute_button_addr(i: usize) -> u16 {
    0x203f + 3 * i as u16
}

pub fn mute_led_value(muted: bool) -> u16 {
    if muted {
        1
    } else {
        2
    }
}

pub fn pad_addr(k: usize) -> u16 {
    0x204b + 3 * k as u16
}

pub fn pad_color_addr(k: usize) -> u16 {
    0x2049 + 3 * k as u16
}

pub fn pad_light_addr(k: usize) -> u16 {
    0x204a + 3 * k as u16
}

pub const PAD_ALERT_COLOR: u16 = 6;

fn frame(cmd: u8, addr: u16, value: Option<u16>) -> Vec<u8> {
    let mut f = vec![0, 0xc4, 0, 0, 0, cmd];
    f.extend_from_slice(&addr.to_le_bytes());
    if let Some(v) = value {
        f.extend_from_slice(&v.to_le_bytes());
    }
    let len = (f.len() + 1) as u16;
    f[2..4].copy_from_slice(&len.to_le_bytes());
    let sum = f[1..].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
    f.extend_from_slice(&0u16.wrapping_sub(sum).to_le_bytes());
    f.resize(65, 0);
    f
}

pub fn write_frame(addr: u16, value: u16) -> Vec<u8> {
    frame(3, addr, Some(value))
}

pub fn read_frame(addr: u16) -> Vec<u8> {
    frame(4, addr, None)
}

pub fn with_report_id(mut frame: Vec<u8>, id: u8) -> Vec<u8> {
    if id == frame[1] {
        frame.remove(0);
    } else {
        frame[0] = id;
    }
    frame
}

pub fn output_report_id(descriptor: &[u8]) -> u8 {
    let mut i = 0;
    let mut id = 0;
    while i < descriptor.len() {
        let prefix = descriptor[i];
        if prefix == 0xfe {
            i += 3 + descriptor.get(i + 1).copied().unwrap_or(0) as usize;
            continue;
        }
        let size = match prefix & 3 {
            3 => 4,
            s => s as usize,
        };
        let data = descriptor.get(i + 1).copied().unwrap_or(0);
        match prefix & 0xfc {
            0x84 => id = data,
            0x90 => return id,
            _ => {}
        }
        i += 1 + size;
    }
    id
}

pub fn parse(buf: &[u8]) -> Vec<(u16, u16)> {
    let b = if buf.len() > 1 && buf[0] != 0xc4 && buf[1] == 0xc4 {
        &buf[1..]
    } else {
        buf
    };
    let mut out = Vec::new();
    if b.len() < 9 || b[0] != 0xc4 || !(b[4] == 3 || b[4] == 4) {
        return out;
    }
    let len = (u16::from_le_bytes([b[1], b[2]]) as usize).min(b.len());
    let end = len.max(11).saturating_sub(2).min(b.len());
    let mut o = 5;
    while o + 4 <= end {
        let addr = u16::from_le_bytes([b[o], b[o + 1]]);
        if addr == 0 {
            break;
        }
        out.push((addr, u16::from_le_bytes([b[o + 2], b[o + 3]])));
        o += 4;
    }
    out
}

pub enum Input {
    Fader(usize, u8),
    MuteButton(usize),
    Resync,
    MonitorButton,
    NoiseButton,
    Monitor(bool),
    Noise(u8),
    Pad(usize, u16),
}

pub fn decode(addr: u16, value: u16) -> Option<Input> {
    match (addr, value) {
        (RESYNC, 1) => return Some(Input::Resync),
        (MONITOR_BUTTON, 2) => return Some(Input::MonitorButton),
        (NOISE_BUTTON, 2) => return Some(Input::NoiseButton),
        (MONITOR, v) => return Some(Input::Monitor(v != 0)),
        (NOISE, v) => return Some(Input::Noise((v as u8).min(NOISE_LEVELS - 1))),
        _ => {}
    }
    if let Some(k) = (0..PADS).find(|&k| addr == pad_addr(k)) {
        return Some(Input::Pad(k, value));
    }
    (0..FADERS).find_map(|i| {
        if addr == fader_addr(i) {
            Some(Input::Fader(i, value.min(100) as u8))
        } else if addr == mute_button_addr(i) && value == 1 {
            Some(Input::MuteButton(i))
        } else {
            None
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ring {
    Sound,
    Solid,
    Breathing,
    Off,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Lights {
    pub ring: Ring,
    pub style: u8,
    pub ring_color: u8,
    pub brightness: u8,
    pub live: u8,
    pub personal: u8,
    pub chat: u8,
    pub muted: u8,
    pub unmuted: u8,
    pub keys_white: bool,
}

pub const RING_COLORS: [u8; 4] = [0, 2, 4, 6];
pub const MUTED_COLORS: [u8; 4] = [0, 1, 5, 6];
pub const UNMUTED_COLORS: [u8; 4] = [2, 4, 3, 7];

impl Default for Lights {
    fn default() -> Self {
        Self {
            ring: Ring::Off,
            style: 3,
            ring_color: 6,
            brightness: 10,
            live: 1,
            personal: 7,
            chat: 2,
            muted: 6,
            unmuted: 7,
            keys_white: false,
        }
    }
}

fn pick(value: u8, allowed: &[u8], fallback: u8) -> u8 {
    if allowed.contains(&value) {
        value
    } else {
        fallback
    }
}

impl Lights {
    pub fn sanitized(self) -> Self {
        let defaults = Self::default();
        Self {
            style: self.style.clamp(1, 3),
            ring_color: pick(self.ring_color, &RING_COLORS, defaults.ring_color),
            brightness: self.brightness.min(100),
            live: self.live.min(7),
            personal: self.personal.min(7),
            chat: self.chat.min(7),
            muted: pick(self.muted, &MUTED_COLORS, defaults.muted),
            unmuted: pick(self.unmuted, &UNMUTED_COLORS, defaults.unmuted),
            ..self
        }
    }

    pub fn ring_effect(&self) -> (u16, u16) {
        let step = match self.ring_color {
            0 => 0,
            2 => 1,
            4 => 2,
            _ => 3,
        };
        match self.ring {
            Ring::Off => (0, 0),
            Ring::Sound => (1, self.style.clamp(1, 3) as u16 - 1),
            Ring::Solid => (1, 3 + step),
            Ring::Breathing => (1, 7 + step),
        }
    }

    fn muted_slot(&self) -> u16 {
        MUTED_COLORS
            .iter()
            .position(|&c| c == self.muted)
            .unwrap_or(MUTED_COLORS.len() - 1) as u16
    }

    pub fn writes(&self) -> Vec<(u16, u16)> {
        let keys = self.keys_white as u16;
        let (on, effect) = self.ring_effect();
        vec![
            (0x2023, self.brightness.min(100) as u16),
            (0x2056, keys),
            (0x205b, keys),
            (0x2027, self.live as u16),
            (0x2029, self.personal as u16),
            (0x2028, self.chat as u16),
            (0x203b, self.muted_slot()),
            (0x203c, self.unmuted as u16),
            (0x2022, on),
            (0x2024, effect),
        ]
    }

    pub fn changes(&self, from: &Lights) -> Vec<(u16, u16)> {
        let old = from.writes();
        self.writes()
            .into_iter()
            .filter(|w| !old.contains(w))
            .collect()
    }
}

pub fn mic_battery(link: u16, batteries: [Option<u16>; 2], wired: bool) -> Option<Option<u8>> {
    let [mic1, mic2] = link.to_le_bytes();
    let i = if wired || mic1 != 0 {
        0
    } else if mic2 != 0 {
        1
    } else {
        return None;
    };
    Some(
        batteries[i]
            .filter(|v| (1..=100).contains(v))
            .map(|v| v as u8),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .map(|h| u8::from_str_radix(h, 16).unwrap())
            .collect()
    }

    #[test]
    fn matches_arena_frames() {
        for (addr, value, bytes) in [
            (0x2023, 10, "00 c4 0b 00 00 03 23 20 0a 00 e1 fe"),
            (0x100b, 1, "00 c4 0b 00 00 03 0b 10 01 00 12 ff"),
            (0x2033, 100, "00 c4 0b 00 00 03 33 20 64 00 77 fe"),
            (0x204a, 0, "00 c4 0b 00 00 03 4a 20 00 00 c4 fe"),
        ] {
            let f = write_frame(addr, value);
            assert_eq!(f.len(), 65);
            assert_eq!(&f[..12], &hex(bytes)[..]);
            assert!(f[12..].iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn read_frame_shape() {
        let f = read_frame(0x202e);
        assert_eq!(&f[..8], &hex("00 c4 09 00 00 04 2e 20")[..]);
        let sum = f[1..8].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
        assert_eq!(sum.wrapping_add(u16::from_le_bytes([f[8], f[9]])), 0);
    }

    #[test]
    fn parses_single_and_multi() {
        let single = &write_frame(0x2031, 57)[1..];
        assert_eq!(parse(single), vec![(0x2031, 57)]);
        assert_eq!(parse(&write_frame(0x2031, 57)), vec![(0x2031, 57)]);
        let mut multi = vec![
            0xc4, 15, 0, 0, 4, 0x2e, 0x20, 40, 0, 0x31, 0x20, 70, 0, 0xaa, 0xbb,
        ];
        multi.resize(64, 0);
        assert_eq!(parse(&multi), vec![(0x202e, 40), (0x2031, 70)]);
        assert!(parse(&[0xc4, 9, 0, 0, 6, 3, 0, 0, 0]).is_empty());
    }

    #[test]
    fn decodes_controls() {
        assert!(matches!(decode(0x2034, 120), Some(Input::Fader(2, 100))));
        assert!(matches!(decode(0x2042, 1), Some(Input::MuteButton(1))));
        assert!(decode(0x2042, 0).is_none());
        assert!(matches!(decode(0x202b, 1), Some(Input::Resync)));
        assert!(decode(0x202d, 50).is_none());
    }

    #[test]
    fn ring_effect_codes_match_arena() {
        let mut l = Lights::default();
        l.ring = Ring::Off;
        assert_eq!(l.ring_effect(), (0, 0));
        l.ring = Ring::Sound;
        for (style, code) in [(1, 0), (2, 1), (3, 2)] {
            l.style = style;
            assert_eq!(l.ring_effect(), (1, code));
        }
        for (ring, base) in [(Ring::Solid, 3), (Ring::Breathing, 7)] {
            l.ring = ring;
            for (color, step) in [(0, 0), (2, 1), (4, 2), (6, 3)] {
                l.ring_color = color;
                assert_eq!(l.ring_effect(), (1, base + step));
            }
        }
    }

    #[test]
    fn sanitizes_out_of_range_values() {
        let l = Lights {
            style: 9,
            ring_color: 3,
            brightness: 250,
            live: 12,
            muted: 2,
            unmuted: 6,
            ..Lights::default()
        }
        .sanitized();
        assert_eq!(
            (
                l.style,
                l.ring_color,
                l.brightness,
                l.live,
                l.muted,
                l.unmuted
            ),
            (3, 6, 100, 7, 6, 7)
        );
    }

    #[test]
    fn writes_only_what_changed() {
        let a = Lights::default();
        let b = Lights {
            brightness: 40,
            ring: Ring::Solid,
            ..a
        };
        assert_eq!(b.changes(&a), vec![(0x2023, 40), (0x2022, 1), (0x2024, 6)]);
        assert!(a.changes(&a).is_empty());
        assert_eq!(a.writes().len(), 10);
    }

    #[test]
    fn muted_color_is_sent_as_its_slot() {
        let slots: Vec<u16> = MUTED_COLORS
            .iter()
            .map(|&muted| {
                let l = Lights {
                    muted,
                    ..Lights::default()
                };
                l.writes()
                    .into_iter()
                    .find(|(a, _)| *a == 0x203b)
                    .unwrap()
                    .1
            })
            .collect();
        assert_eq!(slots, vec![0, 1, 2, 3]);
        let a = Lights::default();
        let b = Lights { muted: 5, ..a };
        assert_eq!(b.changes(&a), vec![(0x203b, 2)]);
    }

    #[test]
    fn lights_json_round_trip() {
        let l: Lights = serde_json::from_str(r#"{"ring":"breathing","ring_color":2}"#).unwrap();
        assert_eq!(l.ring, Ring::Breathing);
        assert_eq!(l.ring_effect(), (1, 8));
        assert_eq!(l.brightness, 10);
    }

    #[test]
    fn mic_battery_follows_the_connected_mic() {
        let none = [None, None];
        assert_eq!(
            mic_battery(0x0100, [Some(0), Some(38)], false),
            Some(Some(38))
        );
        assert_eq!(
            mic_battery(0x0001, [Some(40), Some(72)], false),
            Some(Some(40))
        );
        assert_eq!(
            mic_battery(0x0000, [Some(40), Some(72)], true),
            Some(Some(40))
        );
        assert_eq!(mic_battery(0x0000, [Some(40), Some(72)], false), None);
        assert_eq!(mic_battery(0x0100, none, false), Some(None));
        assert_eq!(mic_battery(0x0001, [Some(0), None], false), Some(None));
        assert_eq!(mic_battery(0x0001, [Some(255), None], false), Some(None));
        let mut f = write_frame(MIC_LINK, 0x0057)[1..].to_vec();
        f[4] = 4;
        assert_eq!(parse(&f), vec![(MIC_LINK, 0x57)]);
    }

    #[test]
    fn finds_the_output_report_id() {
        let desc = [
            0x06, 0x00, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x03, 0x09, 0x01, 0x15, 0x00, 0x26,
            0xff, 0x00, 0x75, 0x08, 0x95, 0x3f, 0x81, 0x02, 0x09, 0x02, 0x95, 0x3f, 0x91, 0x02,
            0xc0,
        ];
        assert_eq!(output_report_id(&desc), 3);
        assert_eq!(
            output_report_id(&[0x06, 0x00, 0xff, 0xa1, 0x01, 0x91, 0x02, 0xc0]),
            0
        );
    }

    #[test]
    fn report_id_goes_on_and_comes_off() {
        let f = with_report_id(read_frame(MIC_LINK), 3);
        assert_eq!(&f[..4], &[3, 0xc4, 9, 0]);
        let mut reply = write_frame(MIC_LINK, 0x0050);
        reply[0] = 3;
        reply[5] = 4;
        assert_eq!(parse(&reply), vec![(MIC_LINK, 0x50)]);
    }

    #[test]
    fn decodes_buttons_and_pads() {
        assert!(matches!(decode(0x2059, 2), Some(Input::MonitorButton)));
        assert!(decode(0x2059, 1).is_none());
        assert!(matches!(decode(0x205f, 2), Some(Input::NoiseButton)));
        assert!(matches!(decode(0x2058, 1), Some(Input::Monitor(true))));
        assert!(matches!(decode(0x205e, 9), Some(Input::Noise(2))));
        assert!(matches!(decode(0x204b, 1), Some(Input::Pad(0, 1))));
        assert!(matches!(decode(0x2054, 2), Some(Input::Pad(3, 2))));
        assert!(decode(0x2057, 1).is_none());
    }

    #[test]
    fn report_id_c4_is_the_frame_start() {
        let f = with_report_id(read_frame(0x42), 0xc4);
        assert_eq!(f.len(), 64);
        assert_eq!(
            &f[..9],
            &[0xc4, 0x09, 0x00, 0x00, 0x04, 0x42, 0x00, 0xed, 0xfe]
        );
        let g = with_report_id(read_frame(0x42), 0);
        assert_eq!(g.len(), 65);
        assert_eq!(&g[..2], &[0x00, 0xc4]);
    }
}
