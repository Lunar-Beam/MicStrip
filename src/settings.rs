//! Everything the user can set, the built-in presets, and saving to disk.

use crate::dsp::{LEAST, MOST};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub const BANDS: usize = 10;
/// This is what an EQ preset holds.
pub type Bands = [Band; BANDS];

/// The processing settings. This is what a full preset holds.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub ai: Ai,
    pub reduction: Reduction,
    pub gate: Gate,
    pub eq: Eq,
    pub compressor: Compressor,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Ai {
    pub on: bool,
    /// 0 to 100 %
    pub strength: f32,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Reduction {
    pub background_on: bool,
    /// The most that steady noise is turned down, in dB
    pub background: f32,
    pub impact_on: bool,
    /// 0 to 100 %
    pub impact: f32,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Gate {
    pub on: bool,
    pub auto: bool,
    /// dB
    pub threshold: f32,
    /// ms
    pub attack: f32,
    /// ms
    pub hold: f32,
    /// ms
    pub release: f32,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Eq {
    pub on: bool,
    pub bands: Bands,
    /// 0 to 100 %
    pub warmth: f32,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Band {
    pub kind: BandKind,
    /// Hz
    pub freq: f32,
    /// dB
    pub gain: f32,
    pub q: f32,
    /// Works only when it's needed: cuts what is too much, and boosts until there's enough.
    #[serde(default)]
    pub dynamic: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum BandKind {
    Off,
    Bell,
    LowShelf,
    HighShelf,
    LowCut,
    HighCut,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Compressor {
    pub on: bool,
    /// dB
    pub threshold: f32,
    pub ratio: f32,
    /// ms
    pub attack: f32,
    /// ms
    pub release: f32,
    /// dB
    pub makeup: f32,
}

impl Default for Ai {
    fn default() -> Self {
        Self { on: true, strength: 100.0 }
    }
}

impl Default for Reduction {
    fn default() -> Self {
        Self { background_on: false, background: 12.0, impact_on: false, impact: 50.0 }
    }
}

impl Default for Gate {
    fn default() -> Self {
        Self { on: true, auto: true, threshold: -50.0, attack: 2.0, hold: 150.0, release: 120.0 }
    }
}

impl Default for Eq {
    fn default() -> Self {
        Self { on: true, bands: bands([0.0; BANDS]), warmth: 0.0 }
    }
}

impl Default for Compressor {
    fn default() -> Self {
        Self { on: true, threshold: -20.0, ratio: 3.0, attack: 5.0, release: 120.0, makeup: 3.0 }
    }
}

/// The ten bands at their usual places, with these gains.
fn bands(gains: [f32; BANDS]) -> Bands {
    const FREQS: [f32; BANDS] = [60., 100., 125., 250., 400., 1000., 2000., 4000., 8000., 16000.];
    std::array::from_fn(|i| Band { kind: BandKind::Bell, freq: FREQS[i], gain: gains[i], q: 0.7, dynamic: false })
}

pub trait Preset: Copy + PartialEq + Serialize + DeserializeOwned {
    /// The folder its files are in.
    const FOLDER: &'static str;
    fn built_in() -> Vec<(&'static str, Self)>;
    /// Brings values from a file back into the range the controls allow.
    fn clamp(&mut self);
}

impl Preset for Settings {
    const FOLDER: &'static str = "presets";

    fn built_in() -> Vec<(&'static str, Self)> {
        let base = Settings::default();
        let eq = |name| Eq { bands: Bands::built_in().iter().find(|p| p.0 == name).unwrap().1, ..base.eq };
        vec![
            ("Default", base),
            (
                "Broadcast",
                Settings {
                    eq: eq("Warm broadcast"),
                    compressor: Compressor { threshold: -24.0, ratio: 4.0, makeup: 6.0, ..base.compressor },
                    ..base
                },
            ),
            (
                "Noisy room",
                Settings {
                    ai: Ai { on: true, strength: 100.0 },
                    reduction: Reduction { background_on: true, impact_on: true, ..base.reduction },
                    eq: eq("Clarity"),
                    ..base
                },
            ),
            (
                "Untouched",
                Settings {
                    ai: Ai { on: false, ..base.ai },
                    gate: Gate { on: false, ..base.gate },
                    eq: Eq { on: false, ..base.eq },
                    compressor: Compressor { on: false, ..base.compressor },
                    ..base
                },
            ),
        ]
    }

    fn clamp(&mut self) {
        let fix = |v: &mut f32, lo, hi| *v = v.clamp(lo, hi);
        fix(&mut self.ai.strength, 0.0, 100.0);
        fix(&mut self.reduction.background, 0.0, 30.0);
        fix(&mut self.reduction.impact, 0.0, 100.0);
        fix(&mut self.gate.threshold, -80.0, 0.0);
        fix(&mut self.gate.attack, 0.1, 100.0);
        fix(&mut self.gate.hold, 0.0, 1000.0);
        fix(&mut self.gate.release, 5.0, 1000.0);
        fix(&mut self.compressor.threshold, -60.0, 0.0);
        fix(&mut self.compressor.ratio, 1.0, 20.0);
        fix(&mut self.compressor.attack, 0.1, 100.0);
        fix(&mut self.compressor.release, 5.0, 1000.0);
        fix(&mut self.compressor.makeup, 0.0, 24.0);
        fix(&mut self.eq.warmth, 0.0, 100.0);
        self.eq.bands.clamp();
    }
}

impl Preset for Bands {
    const FOLDER: &'static str = "eq";

    fn built_in() -> Vec<(&'static str, Self)> {
        // Gains, then bands with another kind, frequency and width, then which ones are dynamic
        let preset = |gains, edits: &[(usize, BandKind, f32, f32)], dynamic: &[usize]| {
            let mut bands = bands(gains);
            dynamic.iter().for_each(|&i| bands[i].dynamic = true);
            for &(i, kind, freq, q) in edits {
                bands[i] = Band { kind, freq, q, ..bands[i] };
            }
            bands
        };
        use BandKind::*;
        vec![
            ("Flat", preset([0.0; BANDS], &[], &[])),
            ("Warm broadcast", preset([3., 6., 0., 0., -3., 0., 0., 0., 5.5, 0.], &[(8, HighShelf, 5000.0, 0.7)], &[])),
            (
                "Deep and warm",
                preset(
                    [0., 3., 3., 1.5, -2., 0., 0., 1., 1.5, 0.],
                    &[(0, LowCut, 50.0, 0.7), (4, Bell, 450.0, 1.0), (8, HighShelf, 8000.0, 0.7)],
                    &[],
                ),
            ),
            (
                "Podcast",
                preset(
                    [0., 0., 2., -2., -2., 0., 1., 2.5, 3., 0.],
                    &[(0, LowCut, 80.0, 0.7), (2, Bell, 150.0, 0.7), (8, HighShelf, 8000.0, 0.7)],
                    &[8],
                ),
            ),
            ("Clarity", preset([0., 0., 0., -3., -2., 0., 2., 3., 3., 0.], &[(0, LowCut, 80.0, 0.7), (8, HighShelf, 8000.0, 0.7)], &[])),
            ("Bright", preset([0., 0., 0., -1.5, -1.5, 0., 1., 3., 5., 0.], &[(0, LowCut, 70.0, 0.7), (8, HighShelf, 7000.0, 0.7)], &[8])),
            // Words that get through the noise of a game
            (
                "Game chat",
                preset([0., 0., 0., -3., -2., 0., 3., 4., 0., 0.], &[(0, LowCut, 120.0, 0.7), (9, HighCut, 14_000.0, 0.7)], &[7]),
            ),
            // They sound thin and scratchy.
            (
                "Headset mic",
                preset(
                    [0., 0., 4., 2., 0., -2., 0., 1.5, -3., 0.],
                    &[(2, Bell, 150.0, 0.7), (5, Bell, 1200.0, 1.0), (8, Bell, 7000.0, 1.0)],
                    &[8],
                ),
            ),
            ("Soft", preset([0., 1.5, 1.5, 1., 0., 0., -1.5, -3., -3., 0.], &[(8, HighShelf, 8000.0, 0.7)], &[])),
            ("Less boom", preset([0., -4., 0., -4., 0., 0., 1., 2., 0., 0.], &[(0, LowCut, 90.0, 0.7)], &[])),
            ("Less nasal", preset([0., 0., 1.5, 0., 0., -5., 0., 0., 0., 0.], &[(5, Bell, 900.0, 1.4)], &[])),
            ("Less harsh", preset([0., 0., 0., 0., 0., 0., 0., -4., -6., 0.], &[(7, Bell, 3500.0, 1.2), (8, Bell, 7000.0, 1.0)], &[7, 8])),
            (
                "Telephone",
                preset(
                    [0., 0., 0., 0., 0., 4., 0., 0., 0., 0.],
                    &[(0, LowCut, 400.0, 0.9), (5, Bell, 1500.0, 0.7), (9, HighCut, 3000.0, 0.9)],
                    &[],
                ),
            ),
        ]
    }

    fn clamp(&mut self) {
        for b in self {
            b.freq = b.freq.clamp(20.0, 20_000.0);
            b.gain = b.gain.clamp(-12.0, 12.0);
            b.q = b.q.clamp(0.1, 10.0);
        }
    }
}

/// Which devices are used. Kept apart from the presets, which should work on any computer.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Routing {
    /// `None` is the system's default microphone.
    pub input: Option<String>,
    /// 0 mixes all channels, n takes only channel n.
    pub channel: usize,
    /// Find the mic level automatically
    pub auto_gain: bool,
    /// dB. In automatic mode it's what was learned for this microphone, `None` if nothing yet.
    pub gain: Option<f32>,
    /// Take what the default output plays out of the microphone
    pub remove_speakers: bool,
    /// Where the finished signal goes. `None` sends it nowhere.
    pub output: Option<String>,
    /// The setup of a virtual cable was started. It becomes the output as soon as it's there.
    pub take_cable: bool,
    /// That happened. Its spare device gets turned off, once: whoever turns it on again wants it.
    pub hide_spare: bool,
    pub monitor_on: bool,
    /// `None` is the system's default output.
    pub monitor: Option<String>,
    /// 0 to 100 %
    pub monitor_volume: f32,
}

impl Default for Routing {
    fn default() -> Self {
        Self {
            input: None,
            channel: 0,
            auto_gain: true,
            gain: None,
            remove_speakers: false,
            output: None,
            take_cable: false,
            hide_spare: false,
            monitor_on: false,
            monitor: None,
            monitor_volume: 50.0,
        }
    }
}

/// The part of the routing that the effects need.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Mic {
    pub auto: bool,
    /// dB, for when it isn't automatic
    pub gain: f32,
}

/// What is restored on the next start.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub routing: Routing,
    pub settings: Settings,
    pub preset: String,
    pub eq_preset: String,
    pub close_to_tray: bool,
    pub minimize_to_tray: bool,
}

/// The app's folder, `%APPDATA%\MicStrip` on Windows.
pub fn folder() -> PathBuf {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("MICSTRIP_DIR")
        .or_else(|| {
            Some(var("APPDATA").or_else(|| var("XDG_CONFIG_HOME")).or_else(|| Some(var("HOME")?.join(".config")))?.join("MicStrip"))
        })
        .unwrap_or_else(|| "MicStrip".into())
}

static LOCK: OnceLock<fs::File> = OnceLock::new();

/// Whether another copy of the app is running. It would play the microphone a second time and
/// overwrite the settings. That copy is asked to show itself, unless this one is `hidden` as well.
pub fn is_second_copy(hidden: bool) -> bool {
    match lock(&folder()) {
        Ok(file) => {
            let _ = LOCK.set(file); // held until the app ends, however it ends
            false
        }
        Err(fs::TryLockError::WouldBlock) => {
            if !hidden {
                let _ = fs::write(folder().join("show"), "");
            }
            true
        }
        // Without a folder to write to, the app still works.
        Err(fs::TryLockError::Error(_)) => false,
    }
}

/// Lets another copy start, for when this one ends.
pub fn make_room() {
    let _ = LOCK.get().map(fs::File::unlock);
}

fn lock(folder: &Path) -> Result<fs::File, fs::TryLockError> {
    fs::create_dir_all(folder).map_err(fs::TryLockError::Error)?;
    let file = fs::File::create(folder.join("lock")).map_err(fs::TryLockError::Error)?;
    file.try_lock()?;
    Ok(file)
}

/// Whether a second copy was started since the last call.
pub fn asked_to_show() -> bool {
    fs::remove_file(folder().join("show")).is_ok()
}

impl State {
    /// The saved state, or `None` on the first start.
    pub fn load() -> Option<Self> {
        let path = folder().join("state.json");
        let text = fs::read_to_string(&path).ok()?;
        match serde_json::from_str::<Self>(&text) {
            Ok(mut state) => {
                state.settings.clamp();
                state.routing.monitor_volume = state.routing.monitor_volume.clamp(0.0, 100.0);
                state.routing.gain = state.routing.gain.map(|gain| gain.clamp(LEAST, MOST));
                // Never start with the microphone on the speakers: it could howl unexpectedly.
                state.routing.monitor_on = false;
                Some(state)
            }
            Err(_) => {
                // Keep the unreadable file, the next save would overwrite it.
                let _ = fs::rename(&path, path.with_extension("unreadable.json"));
                None
            }
        }
    }

    pub fn save(&self) -> io::Result<()> {
        write(folder().join("state.json"), self)
    }
}

/// Writes next to the file first, so a crash can't leave half a file.
fn write(path: PathBuf, value: &impl Serialize) -> io::Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    let part = path.with_extension("part");
    fs::write(&part, serde_json::to_string_pretty(value)?)?;
    fs::rename(part, path)
}

pub fn load_presets<P: Preset>() -> Vec<(String, P)> {
    let mut found: Vec<(String, P)> = fs::read_dir(folder().join(P::FOLDER))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "json" {
                return None;
            }
            let mut preset: P = serde_json::from_str(&fs::read_to_string(&path).ok()?).ok()?;
            preset.clamp();
            Some((path.file_stem()?.to_str()?.to_owned(), preset))
        })
        .collect();
    found.sort_by_key(|p| p.0.to_lowercase());
    found
}

/// The name as it can be used for a file, or `None` if nothing usable is left.
pub fn file_name(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|c| c.is_alphanumeric() || " -_()&+".contains(*c)).take(60).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

pub fn save_preset<P: Preset>(name: &str, preset: &P) -> io::Result<()> {
    write(folder().join(P::FOLDER).join(format!("{name}.json")), preset)
}

pub fn delete_preset<P: Preset>(name: &str) -> io::Result<()> {
    fs::remove_file(folder().join(P::FOLDER).join(format!("{name}.json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_copy_gets_the_lock() {
        let folder = std::env::temp_dir().join(format!("micstrip-lock-{}", std::process::id()));
        let first = lock(&folder).unwrap();
        assert!(matches!(lock(&folder), Err(fs::TryLockError::WouldBlock)));
        drop(first);
        drop(lock(&folder).unwrap());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn presets_survive_saving_and_bad_files_are_tamed() {
        for (_, preset) in Settings::built_in() {
            let mut back: Settings = serde_json::from_str(&serde_json::to_string(&preset).unwrap()).unwrap();
            back.clamp();
            assert_eq!(back, preset);
        }
        for (name, preset) in Bands::built_in() {
            let mut back: Bands = serde_json::from_str(&serde_json::to_string(&preset).unwrap()).unwrap();
            back.clamp();
            assert_eq!(back, preset);
            // Bands add up, and more than that only runs into the limiter.
            let most = (20..20_000).step_by(20).map(|f| preset.iter().map(|b| b.response()(f as f32)).sum::<f32>()).fold(0.0, f32::max);
            assert!(most < 8.0, "{name} boosts by {most} dB");
        }
        // Saved before bands could be dynamic
        assert!(!serde_json::from_str::<Band>(r#"{"kind":"Bell","freq":60.0,"gain":3.0,"q":0.7}"#).unwrap().dynamic);
        let mut odd: Settings = serde_json::from_str(r#"{"gate":{"attack":-5,"threshold":900},"unknown":1}"#).unwrap();
        odd.clamp();
        assert_eq!((odd.gate.attack, odd.gate.threshold), (0.1, 0.0));
        assert_eq!(odd.eq, Eq::default());
        assert_eq!(file_name("../..\\evil:name").as_deref(), Some("evilname"));
        assert_eq!(file_name(" / "), None);
    }
}
