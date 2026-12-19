use crate::protocol::{Lights, FADERS, PADS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

#[derive(Serialize, Deserialize, Clone)]
pub struct Fader {
    pub name: String,
    pub apps: Vec<String>,
    pub everything_else: bool,
    pub level: u8,
    pub muted: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PadAction {
    #[default]
    None,
    PlayPause,
    NextTrack,
    PreviousTrack,
    MicMute,
    MuteFader {
        fader: usize,
    },
    Output {
        id: String,
    },
    Shortcut {
        keys: Vec<u16>,
        label: String,
    },
    Open {
        target: String,
        #[serde(default)]
        label: String,
    },
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    pub faders: Vec<Fader>,
    pub auto_output: bool,
    pub ranking: Vec<String>,
    pub fallback: String,
    pub hidden_outputs: Vec<String>,
    pub dark: bool,
    pub show_levels: bool,
    pub presence: bool,
    pub scaling: bool,
    pub lights: Lights,
    pub monitor: bool,
    pub noise: u8,
    pub pads: [PadAction; PADS],
    pub names: BTreeMap<String, String>,
}

const BOSE: &str = "{0.0.0.00000000}.{9fac7297-579a-4a1d-a1ac-416f809417d6}";
const HDB_630: &str = "{0.0.0.00000000}.{38545e4c-1d89-40cd-b6c7-ffd201c5732b}";
const MIC_RX: &str = "{0.0.0.00000000}.{5599cb31-ff8d-40f0-abfb-f0647d1a2d9c}";
const G3_SPEAKERS: &str = "{0.0.0.00000000}.{90bc78a7-dac7-4093-8496-4bc36dc90be1}";
const LG_MONITOR: &str = "{0.0.0.00000000}.{2f2b67b3-9f70-426b-9d75-f430189bae84}";

fn fader(name: &str, apps: &[&str], everything_else: bool) -> Fader {
    Fader {
        name: name.into(),
        apps: apps.iter().map(|a| a.to_string()).collect(),
        everything_else,
        level: 100,
        muted: false,
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            faders: vec![
                fader("1", &[], true),
                fader("2", &["tidalplayer.exe"], false),
                fader("3", &["librewolf.exe", "system"], false),
                fader("4", &["discord.exe"], false),
            ],
            auto_output: true,
            ranking: vec![BOSE.into(), HDB_630.into(), MIC_RX.into()],
            fallback: G3_SPEAKERS.into(),
            hidden_outputs: vec![LG_MONITOR.into()],
            dark: false,
            show_levels: false,
            presence: false,
            scaling: false,
            lights: Lights::default(),
            monitor: false,
            noise: 0,
            pads: Default::default(),
            names: known_names(),
        }
    }
}

fn known_names() -> BTreeMap<String, String> {
    [
        (BOSE, "Speakers (Bose Mini II SE SoundLink)"),
        (HDB_630, "Headphones (HDB 630)"),
        (G3_SPEAKERS, "Speakers (G3)"),
    ]
    .into_iter()
    .map(|(id, name)| (id.to_string(), name.to_string()))
    .collect()
}

const FILE: &str = "config.json";
const BROKEN_FILE: &str = "config.broken.json";

impl Config {
    pub fn load(dir: &Path) -> (Self, Option<String>) {
        let file = dir.join(FILE);
        let (mut cfg, problem) = match std::fs::read_to_string(&file) {
            Ok(text) => match serde_json::from_str::<Config>(&text) {
                Ok(cfg) if cfg.faders.len() == FADERS => (cfg, None),
                _ => {
                    let _ = std::fs::rename(&file, dir.join(BROKEN_FILE));
                    let note = format!(
                        "Your settings file couldn't be read, so G3 Mixer started fresh. \
                         The old one is saved as {BROKEN_FILE}."
                    );
                    (Config::default(), Some(note))
                }
            },
            Err(_) => (Config::default(), None),
        };
        for (id, name) in known_names() {
            cfg.names.entry(id).or_insert(name);
        }
        let old_names = ["Game", "Music", "Browser", "Voice"];
        for (i, f) in cfg.faders.iter_mut().enumerate() {
            if f.name == old_names[i] {
                f.name = (i + 1).to_string();
            }
        }
        (cfg, problem)
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let temp = dir.join(format!("{FILE}.tmp"));
        std::fs::write(&temp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(temp, dir.join(FILE))
    }

    pub fn fader_for(&self, exe: &str) -> usize {
        self.faders
            .iter()
            .position(|f| f.apps.iter().any(|a| a == exe))
            .or_else(|| self.faders.iter().position(|f| f.everything_else))
            .unwrap_or(0)
    }
}
