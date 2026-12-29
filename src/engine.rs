//! Moves audio: microphone -> effects -> output and monitor.
//!
//! The effects run right in the microphone's callback. Each output has its own ring buffer and
//! resampler, so opening, closing or losing one never disturbs the other. A supervisor thread
//! opens the devices and brings them back when they were unplugged or the default changed.
//!
//! To take the speakers out of the microphone, it also listens to what Windows plays.

use crate::dsp::{BLOCK, Block, Chain, Meters, RATE, Value, amplitude, echo::Echo, resample::Resampler};
use crate::settings::{Mic, Routing, Settings};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, DeviceId, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use no_denormals::no_denormals;
use rtrb::{Consumer, Producer, RingBuffer};
use std::any::Any;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// What should stay in a ring buffer after each read, to absorb jitter: 12.5 ms to begin with. It's
/// more than one block, or there would be nothing left when the clocks of two devices slip past each
/// other. Each dropout adds 5 ms, so a busy computer settles while others keep the short delay.
const SPARE: f32 = 600.0;
const SPARE_STEP: f32 = 240.0;
const SPARE_MOST: f32 = 1920.0;

pub const INPUT: usize = 0;
pub const OUTPUT: usize = 1;
pub const MONITOR: usize = 2;
pub const SPEAKERS: usize = 3;

#[derive(Default)]
pub struct Shared {
    pub meters: Meters,
    pub status: Mutex<Status>,
    /// How often an output ran out of audio
    pub gaps: AtomicU32,
    /// The buffering of each output, in ms
    pub buffered: [Value; 2],
    settings: Mutex<(Mic, Settings)>,
    settings_changed: AtomicBool,
    routing: Mutex<Routing>,
    /// 1 for the output, the monitor volume for the monitor
    volume: [Value; 2],
    /// Where the finished audio goes: output and monitor
    sinks: Mutex<[Option<Producer<f32>>; 2]>,
    /// Only there while the speakers should be removed
    removal: Mutex<Option<Removal>>,
    quit: AtomicBool,
}

/// What the supervisor found, for the interface.
#[derive(Clone, Default)]
pub struct Status {
    /// The effects are loaded
    pub ready: bool,
    pub inputs: Vec<Endpoint>,
    pub outputs: Vec<Endpoint>,
    /// How many channels the open microphone has
    pub channels: usize,
    /// Which of `INPUT`, `OUTPUT`, `MONITOR` and `SPEAKERS` are running
    pub running: [bool; 4],
    pub problems: [Option<String>; 4],
}

#[derive(Clone, PartialEq)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub default: bool,
}

impl Endpoint {
    /// Whether what is played here comes out of a virtual microphone.
    pub fn is_virtual_cable(&self) -> bool {
        let name = self.name.to_lowercase();
        ["cable", "voicemeeter", "blackhole"].iter().any(|v| name.contains(v))
    }

    /// What the other end of the cable is called, where other apps look for a microphone.
    pub fn microphone_name(&self) -> String {
        if self.is_spare() { "CABLE Output".into() } else { self.name.split(" (").next().unwrap_or_default().replace("Input", "Output") }
    }

    /// Whether Windows plays all sound into this end of VB-CABLE. Then nobody at the computer hears it.
    pub fn swallows_sound(&self) -> bool {
        self.default && self.name.starts_with("CABLE ")
    }

    /// Whether it's the second entrance of VB-CABLE, which leads to the same microphone. Windows calls
    /// it "CABLE In 16ch", the driver's setup file "CABLE In 16 Ch".
    fn is_spare(&self) -> bool {
        self.name.starts_with("CABLE In ")
    }
}

/// The cable to send to. VB-CABLE has two entrances, "Input" is the usual one.
pub fn cable(outputs: &[Endpoint]) -> Option<&Endpoint> {
    outputs.iter().filter(|e| e.is_virtual_cable()).max_by_key(|e| e.name.contains("Input"))
}

/// Sends to the cable that was just set up. Gives the device to turn off then, so that Windows lists
/// only one speaker and one microphone more than before.
pub fn take_cable<'a>(routing: &mut Routing, outputs: &'a [Endpoint]) -> Option<&'a Endpoint> {
    if routing.take_cable
        && let Some(cable) = cable(outputs).filter(|e| !e.is_spare())
    {
        (routing.take_cable, routing.hide_spare) = (false, true);
        routing.output.get_or_insert_with(|| cable.id.clone());
    }
    let spare = outputs.iter().find(|e| routing.hide_spare && e.is_spare() && Some(&e.id) != routing.output.as_ref())?;
    routing.hide_spare = false;
    Some(spare)
}

/// The device and channel to open for each slot, or why there is none. Windows often makes a new
/// cable the default for everything. MicStrip would hear itself, and the monitor would go to others.
fn wanted(routing: &Routing, inputs: &[Endpoint], outputs: &[Endpoint]) -> [Result<Option<(String, usize)>, &'static str>; 3] {
    let default = |list: &[Endpoint]| list.iter().find(|e| e.default).cloned();
    let far_end = outputs.iter().find(|e| Some(&e.id) == routing.output.as_ref() && e.is_virtual_cable()).map(Endpoint::microphone_name);
    let far_end = far_end.as_deref();

    let input = match (&routing.input, default(inputs)) {
        (Some(id), _) => Ok(Some((id.clone(), routing.channel))),
        (None, None) => Err("No microphone found."),
        (None, Some(e)) if far_end.is_some_and(|name| e.name.starts_with(name)) => {
            Err("Choose your microphone. The system default is the virtual cable itself.")
        }
        (None, Some(e)) => Ok(Some((e.id, routing.channel))),
    };
    let monitor = match (&routing.monitor, default(outputs)) {
        _ if !routing.monitor_on => Ok(None),
        (Some(id), _) => Ok(Some((id.clone(), 0))),
        (None, Some(e)) if far_end == Some(&e.microphone_name()) => Err("Choose your headphones. The system default is the virtual cable."),
        (None, e) => Ok(e.map(|e| (e.id, 0))),
    };
    [input, Ok(routing.output.clone().map(|id| (id, 0))), monitor]
}

pub struct Engine {
    pub shared: Arc<Shared>,
    supervisor: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start(settings: &Settings, routing: &Routing) -> Self {
        let shared = Arc::new(Shared::default());
        shared.volume[0].set(1.0);
        let mut engine = Self { shared: shared.clone(), supervisor: None };
        engine.set_settings(settings);
        engine.set_routing(routing);
        engine.supervisor = Some(thread::spawn(move || supervise(&shared)));
        engine
    }

    pub fn set_settings(&self, settings: &Settings) {
        self.shared.settings.lock().unwrap().1 = *settings;
        self.shared.settings_changed.store(true, Relaxed);
    }

    pub fn set_routing(&self, routing: &Routing) {
        // Ears hear loudness in steps of dB, so the slider moves in dB: 50 % is -20 dB.
        let volume = routing.monitor_volume;
        self.shared.volume[1].set(if volume <= 0.0 { 0.0 } else { amplitude((volume - 100.0) * 0.4) });
        self.shared.settings.lock().unwrap().0 = Mic { auto: routing.auto_gain, gain: routing.gain.unwrap_or(0.0) };
        self.shared.settings_changed.store(true, Relaxed);
        let old = std::mem::replace(&mut *self.shared.routing.lock().unwrap(), routing.clone());
        // Levels need no device to be opened.
        let levels_of_old = Routing { auto_gain: old.auto_gain, gain: old.gain, monitor_volume: old.monitor_volume, ..routing.clone() };
        if old != levels_of_old
            && let Some(supervisor) = &self.supervisor
        {
            supervisor.thread().unpark();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.quit.store(true, Relaxed);
        if let Some(supervisor) = self.supervisor.take() {
            supervisor.thread().unpark();
            let _ = supervisor.join();
        }
    }
}

/// One device in use.
#[derive(Default)]
struct Slot {
    /// The device and channel that `stream` is for
    open: Option<(String, usize)>,
    /// Only kept, it runs until it's dropped
    stream: Option<Box<dyn Any>>,
    failed: Arc<AtomicBool>,
}

fn supervise(shared: &Arc<Shared>) {
    let host = cpal::default_host();
    let list = |devices: Option<Vec<Device>>, default: Option<Device>| -> Vec<Endpoint> {
        let default = default.and_then(|d| d.id().ok());
        devices
            .unwrap_or_default()
            .into_iter()
            .filter_map(|d| {
                let id = d.id().ok()?;
                Some(Endpoint { name: d.description().ok()?.name().to_owned(), default: Some(&id) == default.as_ref(), id: id.to_string() })
            })
            .collect()
    };
    let refresh = || {
        let inputs = list(host.input_devices().ok().map(Iterator::collect), host.default_input_device());
        let outputs = list(host.output_devices().ok().map(Iterator::collect), host.default_output_device());
        let mut status = shared.status.lock().unwrap();
        (status.inputs, status.outputs) = (inputs.clone(), outputs.clone());
        (inputs, outputs)
    };

    refresh(); // so the interface has something to show while the model loads
    let chain = Arc::new(Mutex::new(Chain::new()));
    shared.status.lock().unwrap().ready = true;
    let mut slots: [Slot; 3] = Default::default();
    let mut heard: Vec<(String, Slot)> = vec![];

    while !shared.quit.load(Relaxed) {
        let (inputs, outputs) = refresh();
        let routing = shared.routing.lock().unwrap().clone();
        for (which, (slot, wanted)) in slots.iter_mut().zip(wanted(&routing, &inputs, &outputs)).enumerate() {
            let (wanted, mut problem) = match wanted {
                Ok(wanted) => (wanted, None),
                Err(why) => (None, Some(why.to_owned())),
            };
            if slot.failed.swap(false, Relaxed) {
                slot.open = None;
            }
            if slot.open == wanted && slot.stream.is_some() == wanted.is_some() {
                if wanted.is_none() {
                    shared.status.lock().unwrap().problems[which] = problem;
                }
                continue;
            }
            // Dropped after the line, not while the audio thread may wait for the lock
            let _old = [OUTPUT, MONITOR].contains(&which).then(|| shared.sinks.lock().unwrap()[which - 1].take());
            *slot = Slot::default();
            if which == INPUT {
                shared.meters.silence();
            }
            if let Some((id, channel)) = &wanted {
                let device = id.parse::<DeviceId>().ok().and_then(|id| host.device_by_id(&id));
                let opened = match device {
                    None => Err("This device isn't connected.".to_owned()),
                    Some(device) if which == INPUT => {
                        chain.lock().unwrap().level.start(routing.gain);
                        open_input(&device, *channel, shared, &chain, &slot.failed)
                    }
                    Some(device) => open_output(&device, which - 1, shared, &slot.failed),
                };
                match opened {
                    Ok(stream) => (slot.stream, slot.open) = (Some(stream), wanted),
                    Err(e) => problem = Some(e),
                }
            }
            let mut status = shared.status.lock().unwrap();
            status.running[which] = slot.stream.is_some();
            status.problems[which] = problem;
        }
        hear_speakers(shared, &routing, &outputs, &mut heard, &host);
        // Wakes at once when the routing changes. The time is how fast a lost device comes back.
        thread::park_timeout(Duration::from_secs(1));
    }
}

fn explain(e: cpal::Error) -> String {
    match e.kind() {
        ErrorKind::PermissionDenied => "The system blocks access to the microphone. Allow it in the privacy settings.".to_owned(),
        ErrorKind::DeviceBusy => "Another app is using this device exclusively.".to_owned(),
        _ => format!("This device can't be opened: {e}"),
    }
}

/// Marks the stream for reopening, unless the error passes by itself.
fn on_error(failed: &Arc<AtomicBool>) -> impl FnMut(cpal::Error) + Send + 'static {
    let failed = failed.clone();
    move |e| {
        if !matches!(e.kind(), ErrorKind::Xrun | ErrorKind::RealtimeDenied) {
            failed.store(true, Relaxed);
        }
    }
}

fn open_input(
    device: &Device,
    channel: usize,
    shared: &Arc<Shared>,
    chain: &Arc<Mutex<Chain>>,
    failed: &Arc<AtomicBool>,
) -> Result<Box<dyn Any>, String> {
    shared.settings_changed.store(true, Relaxed);
    #[cfg(windows)]
    if let Ok(id) = device.id() {
        let effects = effects(shared, chain);
        let hear = move |channels, rate| listener::<f32>(channels, rate, channel, effects);
        if let Ok((stream, channels)) = crate::raw_input::open(&id.to_string(), hear, failed.clone()) {
            shared.status.lock().unwrap().channels = channels;
            return Ok(Box::new(stream));
        }
        // Not every driver can do that. The usual way also explains what is wrong.
    }
    let supported = device.default_input_config().map_err(explain)?;
    let config = supported.config();
    let build = match supported.sample_format() {
        SampleFormat::F32 => build_input::<f32>,
        SampleFormat::I32 => build_input::<i32>,
        SampleFormat::I16 => build_input::<i16>,
        other => return Err(format!("This device uses an unsupported format ({other}).")),
    };
    let stream = build(device, config, channel, shared, chain, failed).map_err(explain)?;
    stream.play().map_err(explain)?;
    shared.status.lock().unwrap().channels = config.channels as usize;
    Ok(Box::new(stream))
}

fn build_input<T: SizedSample>(
    device: &Device,
    config: StreamConfig,
    channel: usize,
    shared: &Arc<Shared>,
    chain: &Arc<Mutex<Chain>>,
    failed: &Arc<AtomicBool>,
) -> Result<Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let mut hear = listener(config.channels as usize, config.sample_rate as f64, channel, effects(shared, chain));
    device.build_input_stream(config, move |data: &[T], _: &cpal::InputCallbackInfo| hear(data), on_error(failed), None)
}

/// Cuts what a device sends into blocks. Channel 0 is the mix of all.
fn listener<T: SizedSample>(
    channels: usize,
    rate: f64,
    channel: usize,
    mut take: impl FnMut(&mut Block) + Send + 'static,
) -> impl FnMut(&[T]) + Send + 'static
where
    f32: FromSample<T>,
{
    let step = rate / RATE as f64;
    let mut resampler = (step != 1.0).then(|| Resampler::new(step));
    let mut block: Block = [0.0; BLOCK];
    let mut filled = 0;

    move |data| {
        let mut input = data.chunks_exact(channels).map(|frame| match frame.get(channel.wrapping_sub(1)) {
            Some(x) => f32::from_sample(*x),
            None => frame.iter().map(|x| f32::from_sample(*x)).sum::<f32>() / channels as f32,
        });
        // SAFETY: the effects don't depend on denormal numbers, they are only slow.
        unsafe {
            no_denormals(|| {
                while let Some(x) = match &mut resampler {
                    Some(r) => r.next(step, || input.next()),
                    None => input.next(),
                } {
                    block[filled] = x;
                    filled += 1;
                    if filled == BLOCK {
                        filled = 0;
                        take(&mut block);
                    }
                }
            })
        }
    }
}

fn effects(shared: &Arc<Shared>, chain: &Arc<Mutex<Chain>>) -> impl FnMut(&mut Block) + Send + 'static {
    let (shared, chain) = (shared.clone(), chain.clone());
    // Never contended: the last input stream is gone before the next one opens.
    move |block| process(block, &mut chain.lock().unwrap(), &shared)
}

fn process(block: &mut Block, chain: &mut Chain, shared: &Shared) {
    let start = Instant::now();
    // If the interface is writing right now, the change is picked up 10 ms later.
    if shared.settings_changed.load(Relaxed)
        && let Ok(settings) = shared.settings.try_lock()
    {
        shared.settings_changed.store(false, Relaxed);
        chain.configure(settings.0, &settings.1, &shared.meters);
    }
    if let Some(speakers) = shared.removal.lock().unwrap().as_mut() {
        speakers.remove(block); // first, because the automatic level would change what it learned
    }
    chain.process(block, &shared.meters);
    let load = start.elapsed().as_secs_f32() * RATE / BLOCK as f32;
    shared.meters.load.set(shared.meters.load.get() * 0.98 + load * 0.02);

    for sink in shared.sinks.lock().unwrap().iter_mut().flatten() {
        // A full buffer means its device stopped reading. The supervisor deals with that.
        if sink.slots() >= BLOCK {
            block.iter().for_each(|x| _ = sink.push(*x));
        }
    }
}

/// Reads what the microphone side wrote, at the pace of another device.
struct Playout {
    buffer: Consumer<f32>,
    resampler: Resampler,
    /// The rate of the effects over the rate of the device
    step: f64,
    flowing: bool,
    /// What stays in the buffer after each read, on average
    spare: f32,
    /// What should stay
    target: f32,
}

impl Playout {
    fn new(buffer: Consumer<f32>, rate: f64) -> Self {
        let step = RATE as f64 / rate;
        Self { buffer, resampler: Resampler::new(step), step, flowing: false, spare: SPARE, target: SPARE }
    }

    /// Prepares to read this many samples and gives the speed for it. `None` while there's too
    /// little to start with.
    fn begin(&mut self, frames: usize) -> Option<f64> {
        let needed = frames as f32 * self.step as f32;
        let mut ready = self.buffer.slots() as f32;
        if !self.flowing {
            if ready < needed + self.target {
                return None;
            }
            self.flowing = true;
            self.spare = self.target;
        }
        // After a stall of the output, skip what is too old instead of staying late.
        while ready > needed + self.target + 5.0 * SPARE {
            for _ in 0..BLOCK {
                let _ = self.buffer.pop();
            }
            ready -= BLOCK as f32;
        }
        // Read a little faster or slower (0.5 % at most) to keep the buffer level steady.
        self.spare += (ready - needed - self.spare) * 0.02;
        Some(self.step * (1.0 + ((self.spare / self.target - 1.0) * 0.01).clamp(-0.005, 0.005) as f64))
    }

    /// The next sample, or `None` if the buffer ran out.
    fn sample(&mut self, speed: f64) -> Option<f32> {
        let sample = self.resampler.next(speed, || self.buffer.pop().ok());
        self.flowing = sample.is_some();
        if !self.flowing {
            self.target = (self.target + SPARE_STEP).min(SPARE_MOST);
        }
        sample
    }
}

fn open_output(device: &Device, which: usize, shared: &Arc<Shared>, failed: &Arc<AtomicBool>) -> Result<Box<dyn Any>, String> {
    let config = device.default_output_config().map_err(explain)?.config();
    let channels = config.channels as usize;
    let (producer, consumer) = RingBuffer::new(BLOCK * 20);
    let mut playout = Playout::new(consumer, config.sample_rate as f64);
    let mut volume = 0.0;
    let state = shared.clone();

    let callback = move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
        data.fill(0.0);
        let frames = data.len() / channels;
        let Some(speed) = playout.begin(frames) else { return };
        state.buffered[which].set((playout.spare + frames as f32 * playout.step as f32) / RATE * 1000.0);

        let target = state.volume[which].get();
        let ramp = (target - volume) / frames as f32;
        for frame in data.chunks_exact_mut(channels) {
            let Some(x) = playout.sample(speed) else {
                state.gaps.fetch_add(1, Relaxed);
                break;
            };
            volume += ramp;
            // Only the front speakers: more channels can be surround, or a gamepad's rumble.
            frame.iter_mut().take(2).for_each(|out| *out = x * volume);
        }
        volume = target;
    };
    let stream = device.build_output_stream(config, callback, on_error(failed), None).map_err(explain)?;
    stream.play().map_err(explain)?;
    shared.sinks.lock().unwrap()[which] = Some(producer);
    Ok(Box::new(stream))
}

/// What a speaker plays, at the pace of the microphone. Its delay has to be steady, or what was learned
/// about the room is wrong. So unlike `Playout`, it follows the other clock very slowly.
struct Follower {
    buffer: Consumer<f32>,
    /// When the last block came in, in ns
    came: Arc<AtomicU64>,
    resampler: Resampler,
    /// How many blocks were read since it started, 0 if it didn't
    reads: u32,
    /// What stays in the buffer after each read, on average. It counts what is played but not here yet.
    spare: f32,
    /// What it was in the first seconds
    target: f32,
}

impl Follower {
    /// What has to be there to start with, on top of one block
    const SPARE: usize = 240;
    const LISTEN: u32 = 200;

    fn new(buffer: Consumer<f32>, came: Arc<AtomicU64>) -> Self {
        Self { buffer, came, resampler: Resampler::new(1.0), reads: 0, spare: 0.0, target: 0.0 }
    }

    /// `now` is on the same clock as `came`. Gives silence while there is too little, and starts again after that.
    fn read(&mut self, now: u64) -> Block {
        let came = self.came.load(Acquire);
        let ready = self.buffer.slots();
        if ready > 6 * BLOCK {
            // The microphone stalled. All of this is too old.
            (0..ready).for_each(|_| _ = self.buffer.pop());
            self.reads = 0;
        }
        if self.reads == 0 && self.buffer.slots() < BLOCK + Self::SPARE {
            return [0.0; BLOCK];
        }
        self.reads = self.reads.saturating_add(1);
        // Sound comes in blocks, so the count alone is too coarse. If one came in just now, both don't fit together.
        if came == self.came.load(Acquire) {
            let coming = now.saturating_sub(came) as f32 * 1e-9 * RATE;
            self.spare += (ready as f32 + coming.min(BLOCK as f32 * 2.0) - self.spare) / self.reads.min(1000) as f32;
        }
        if self.reads <= Self::LISTEN {
            self.target = self.spare;
        }
        let speed = 1.0 + ((self.spare - self.target) * 1e-6).clamp(-0.0005, 0.0005) as f64;
        let mut block = [0.0; BLOCK];
        for x in &mut block {
            let Some(sample) = self.resampler.next(speed, || self.buffer.pop().ok()) else {
                self.reads = 0;
                break;
            };
            *x = sample;
        }
        block
    }
}

struct Speakers {
    id: String,
    start: Instant,
    sound: [Follower; 2],
    echo: Echo,
}

struct Removal {
    /// The microphone waits for one block, so what the speakers played is always here first.
    waiting: Block,
    speakers: Vec<Speakers>,
}

impl Removal {
    fn remove(&mut self, block: &mut Block) {
        std::mem::swap(block, &mut self.waiting);
        for Speakers { start, sound: [left, right], echo, .. } in &mut self.speakers {
            let now = start.elapsed().as_nanos() as u64;
            echo.remove(block, &[left.read(now), right.read(now)]);
        }
    }
}

/// Listens to every device that an app plays on. Meetings and games often don't use the default one.
fn hear_speakers(shared: &Arc<Shared>, routing: &Routing, outputs: &[Endpoint], heard: &mut Vec<(String, Slot)>, host: &cpal::Host) {
    let forget = |id: Option<&str>| {
        let mut removal = shared.removal.lock().unwrap();
        let speakers = removal.as_mut().map(|r| &mut r.speakers);
        let old: Vec<_> = speakers.map(|s| s.extract_if(.., |s| id.is_none_or(|id| s.id == id)).collect()).unwrap_or_default();
        drop(removal);
        drop(old); // not while the audio thread may wait for the lock
    };
    let mut problem = None;
    if routing.remove_speakers {
        shared.removal.lock().unwrap().get_or_insert_with(|| Removal { waiting: [0.0; BLOCK], speakers: vec![] });
        // No microphone hears a virtual cable, and it may carry the voice itself.
        let is_own = |e: &Endpoint| e.is_virtual_cable() || Some(&e.id) == routing.output.as_ref();
        heard.retain(|(id, slot)| {
            let keep = !slot.failed.load(Relaxed) && outputs.iter().any(|e| e.id == *id && !is_own(e));
            if !keep {
                forget(Some(id));
            }
            keep
        });
        for e in outputs.iter().filter(|e| !is_own(e)) {
            if heard.iter().any(|(id, _)| *id == e.id) || !is_playing(&e.id) {
                continue;
            }
            let Some(device) = e.id.parse::<DeviceId>().ok().and_then(|id| host.device_by_id(&id)) else { continue };
            let mut slot = Slot::default();
            match open_speakers(&device, e.id.clone(), shared, &slot.failed) {
                Ok(stream) => {
                    slot.stream = Some(stream);
                    heard.push((e.id.clone(), slot));
                }
                Err(why) => problem = Some(format!("{}: {why}", e.name)),
            }
        }
    } else {
        forget(None);
        let old = shared.removal.lock().unwrap().take();
        drop(old);
        heard.clear();
    }
    let mut status = shared.status.lock().unwrap();
    status.running[SPEAKERS] = routing.remove_speakers;
    status.problems[SPEAKERS] = problem;
}

#[cfg(windows)]
fn is_playing(id: &str) -> bool {
    crate::raw_input::is_playing(id).unwrap_or(false)
}

#[cfg(not(windows))]
fn is_playing(_: &str) -> bool {
    false
}

/// Listens to everything that Windows plays on a device.
fn open_speakers(device: &Device, id: String, shared: &Arc<Shared>, failed: &Arc<AtomicBool>) -> Result<Box<dyn Any>, String> {
    let config = device.default_output_config().map_err(explain)?.config();
    let (channels, rate) = (config.channels as usize, config.sample_rate as f64);
    let start = Instant::now();
    let mut sound = vec![];
    let mut hear = [1, 2].map(|channel| {
        let (mut producer, consumer) = RingBuffer::new(BLOCK * 20);
        let came = Arc::new(AtomicU64::new(0));
        sound.push(Follower::new(consumer, came.clone()));
        let store = move |block: &mut Block| {
            block.iter().for_each(|x| _ = producer.push(*x));
            came.store(start.elapsed().as_nanos() as u64, Release);
        };
        listener::<f32>(channels, rate, channel, store)
    });
    // Without any sound, Windows would send nothing, and later the delay would be another one.
    let silence = move |data: &mut [f32], _: &cpal::OutputCallbackInfo| data.fill(0.0);
    let silence = device.build_output_stream(config, silence, on_error(failed), None).map_err(explain)?;
    let heard = move |data: &[f32], _: &cpal::InputCallbackInfo| hear.iter_mut().for_each(|hear| hear(data));
    let heard = device.build_input_stream(config, heard, on_error(failed), None).map_err(explain)?;
    silence.play().and_then(|()| heard.play()).map_err(explain)?;
    let speakers = Speakers { id, start, sound: sound.try_into().ok().unwrap(), echo: Echo::new() };
    if let Some(removal) = shared.removal.lock().unwrap().as_mut() {
        removal.speakers.push(speakers);
    }
    Ok(Box::new((silence, heard)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays for five minutes on a device whose clock is off by `ppm`, with callbacks that come up to
    /// `jitter` ms late. Gives the dropouts and the most that was ever buffered, in ms. Fails if the
    /// tone that is played has a click in it, other than at a dropout.
    fn play_long(rate: f64, frames: usize, ppm: f64, jitter: f64) -> (u32, f32) {
        let (mut producer, consumer) = RingBuffer::new(BLOCK * 20);
        let mut playout = Playout::new(consumer, rate);
        let mut random = crate::dsp::tests::noise(1.0 / 1.732);
        let mut late = || (random().abs() as f64) * jitter / 1000.0;
        let period = frames as f64 / (rate * (1.0 + ppm / 1e6));
        let (mut written, mut next_write) = (0u64, 0.0);
        let (mut gaps, mut most) = (0, 0f32);
        let mut tone = crate::dsp::tests::sine(1000.0, 1.0);
        // How sharply a clean 1 kHz tone can bend at most, from one sample to the next
        let bend = (std::f64::consts::TAU * 1000.0 / rate).powi(2) as f32 * 1.03;
        let mut last = [0f32; 2];
        let mut played = 0;
        for read in 0..(300.0 / period) as u64 {
            let now = read as f64 * period + late();
            while next_write <= now {
                (0..BLOCK).for_each(|_| _ = producer.push(tone()));
                written += 1;
                next_write = written as f64 * 0.01 + late();
            }
            if let Some(speed) = playout.begin(frames) {
                most = most.max(playout.spare);
                for _ in 0..frames {
                    let Some(x) = playout.sample(speed) else {
                        gaps += 1;
                        played = 0;
                        break;
                    };
                    let bent = (x - 2.0 * last[1] + last[0]).abs();
                    assert!(played < 200 || bent < bend, "a click: {bent}, clean is {bend}");
                    last = [last[1], x];
                    played += 1;
                }
            }
        }
        (gaps, most / RATE * 1000.0)
    }

    #[test]
    fn clocks_that_drift_apart_never_cause_dropouts() {
        for (rate, frames) in [(48_000.0, 480), (44_100.0, 441), (48_000.0, 1056), (96_000.0, 960)] {
            for ppm in [-300.0, 0.0, 300.0] {
                let (gaps, most) = play_long(rate, frames, ppm, 6.0);
                println!("{rate} Hz, {frames} frames, {ppm} ppm: {gaps} dropouts, at most {most:.1} ms spare");
                assert!(gaps == 0 && most < 25.0, "{rate} Hz, {frames} frames, {ppm} ppm: {gaps} dropouts, {most} ms");
            }
        }
    }

    /// The speakers and the microphone run for five minutes on clocks that are off by `ppm`. Gives by how
    /// many samples the delay changes in ten seconds, at most, and how often there was nothing to read.
    fn follow_long(ppm: f64, phase: f64, jitter: f64) -> (f32, u32) {
        let (mut producer, consumer) = RingBuffer::new(BLOCK * 20);
        let came = Arc::new(AtomicU64::new(0));
        let mut follower = Follower::new(consumer, came.clone());
        let mut random = crate::dsp::tests::noise(1.0 / 1.732);
        let mut late = || (random().abs() as f64) * jitter / 1000.0;
        let period = 0.01 * (1.0 + ppm / 1e6);
        let (mut written, mut next_write) = (0, 0.0);
        let (mut delays, mut gaps) = (vec![], 0);
        for read in 0..30_000 {
            let now = read as f64 * 0.01 + phase / 1000.0 + late();
            while next_write <= now {
                (0..BLOCK).for_each(|_| _ = producer.push(1.0));
                written += BLOCK;
                came.store((next_write * 1e9) as u64, Relaxed);
                next_write = (written / BLOCK) as f64 * period + late();
            }
            if follower.read((now * 1e9) as u64)[BLOCK - 1] > 0.0 {
                let taken = (written - follower.buffer.slots()) as f64;
                delays.push(((read * BLOCK) as f64 - taken * (1.0 + ppm / 1e6)) as f32);
            } else if read > 10 {
                gaps += 1;
            }
        }
        let steady = delays[6000..].windows(1000).map(|w| (w[0] - w[999]).abs()).fold(0.0, f32::max);
        (steady, gaps)
    }

    #[test]
    fn the_sound_of_the_speakers_keeps_its_delay() {
        for ppm in [0.0, 30.0, -100.0] {
            for (phase, jitter) in [(5.0, 0.5), (5.0, 3.0), (1.0, 0.5), (0.2, 1.0)] {
                let (moved, gaps) = follow_long(ppm, phase, jitter);
                println!("{ppm} ppm, phase {phase} ms, jitter {jitter} ms: moves {moved:.1} samples in 10 s, {gaps} gaps");
                assert!(moved < 6.0 && gaps == 0, "{ppm} ppm, phase {phase} ms, jitter {jitter} ms: {moved} samples, {gaps} gaps");
            }
        }
    }

    #[test]
    fn a_busy_computer_settles_after_a_few_dropouts() {
        let (gaps, most) = play_long(48_000.0, 480, 300.0, 12.0);
        println!("{gaps} dropouts, at most {most:.1} ms spare");
        assert!((1..=6).contains(&gaps) && most < 45.0, "{gaps} dropouts, {most} ms");
    }

    #[test]
    fn a_new_cable_as_the_default_causes_no_loop() {
        let device = |name: &str, default| Endpoint { id: name.into(), name: format!("{name} (VB-Audio Virtual Cable)"), default };
        let inputs = [device("Mic", false), device("CABLE Output", true)];
        let outputs = [device("CABLE Input", true), device("CABLE In 16ch", false), device("Headphones", false)];
        let cable = cable(&outputs).unwrap();
        assert_eq!((cable.id.as_str(), cable.microphone_name().as_str()), ("CABLE Input", "CABLE Output"));
        assert_eq!(outputs[1].microphone_name(), "CABLE Output");
        assert!(cable.swallows_sound());

        let mut routing = Routing { output: Some(cable.id.clone()), monitor_on: true, ..Routing::default() };
        let [input, output, monitor] = wanted(&routing, &inputs, &outputs);
        assert!(input.is_err() && monitor.is_err());
        assert_eq!(output, Ok(Some(("CABLE Input".into(), 0))));

        (routing.input, routing.monitor) = (Some("Mic".into()), Some("Headphones".into()));
        let [input, _, monitor] = wanted(&routing, &inputs, &outputs);
        assert_eq!((input, monitor), (Ok(Some(("Mic".into(), 0))), Ok(Some(("Headphones".into(), 0)))));
    }

    #[test]
    fn the_spare_device_of_a_new_cable_goes_once() {
        let device = |name: &str| Endpoint { id: name.into(), name: format!("{name} (VB-Audio Virtual Cable)"), default: false };
        let [input, spare] = [device("CABLE Input"), device("CABLE In 16ch")];
        let both = [spare.clone(), input.clone()];

        // It was there before MicStrip: not ours to change.
        assert!(take_cable(&mut Routing::default(), &both).is_none());

        // Windows may bring up the spare one first, or last.
        for first in [&spare, &input] {
            let mut routing = Routing { take_cable: true, ..Routing::default() };
            assert!(take_cable(&mut routing, std::slice::from_ref(first)).is_none());
            assert!(take_cable(&mut routing, &both) == Some(&spare));
            assert_eq!(routing, Routing { output: Some(input.id.clone()), ..Routing::default() });
            assert!(take_cable(&mut routing, &both).is_none());
        }

        // In use
        let mut routing = Routing { take_cable: true, output: Some(spare.id.clone()), ..Routing::default() };
        assert!(take_cable(&mut routing, &both).is_none());
    }

    /// Opens the real devices: `cargo test --release live -- --ignored --nocapture`
    /// `MICSTRIP_OUTPUT` and `MICSTRIP_MONITOR` pick devices by a part of their name. The monitor
    /// is muted, nothing is heard.
    #[test]
    #[ignore]
    fn live() {
        let engine = Engine::start(&Settings::default(), &Routing::default());
        while !engine.shared.status.lock().unwrap().running[INPUT] {
            thread::sleep(Duration::from_millis(100));
        }
        let status = engine.shared.status.lock().unwrap().clone();
        for (kind, list) in [("in ", &status.inputs), ("out", &status.outputs)] {
            list.iter().for_each(|e| println!("{kind} {} {}", if e.default { "*" } else { " " }, e.name));
        }
        let find = |var| {
            let part = std::env::var(var).ok()?;
            Some(status.outputs.iter().find(|e| e.name.contains(&part)).expect("no such output").id.clone())
        };
        let mut routing = Routing { output: find("MICSTRIP_OUTPUT"), monitor: find("MICSTRIP_MONITOR"), ..Routing::default() };
        (routing.monitor_on, routing.monitor_volume) = (routing.monitor.is_some(), 0.0);
        if routing.output.is_some() {
            engine.shared.volume[0].set(0.0);
        }
        engine.set_routing(&routing);
        for _ in 0..10 {
            thread::sleep(Duration::from_secs(1));
            let (s, m) = (&engine.shared, &engine.shared.meters);
            let status = s.status.lock().unwrap();
            println!(
                "in {:6.1} dB  out {:6.1} dB  load {:4.1} %  effects {:.0} ms  buffers {:.1} / {:.1} ms  gaps {}  running {:?} {:?}",
                m.input.get(),
                m.output.get(),
                m.load.get() * 100.0,
                m.latency.get(),
                s.buffered[0].get(),
                s.buffered[1].get(),
                s.gaps.load(Relaxed),
                status.running,
                status.problems,
            );
        }
        assert!(engine.shared.meters.load.get() < 0.5);
    }
}
