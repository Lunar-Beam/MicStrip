# MicStrip

A small, open-source microphone processor for Windows. It cleans up and shapes your voice in real
time and hands the result to Discord, OBS, games or anything else that uses a microphone.

One program file. No account, no telemetry, no background service, no network access.

![MicStrip](docs/screenshot.png)

## What it does

In the order the signal goes through:

| Effect | What it's for | Added delay |
| --- | --- | --- |
| **Automatic level** | Brings a quiet or loud microphone to the right level. Learns from your voice, never from noise | none |
| **AI noise cancellation** | Removes what isn't a voice. [DeepFilterNet3](https://github.com/Rikorose/DeepFilterNet) takes the noise out, [RNNoise](https://github.com/xiph/rnnoise) keeps held words whole, [Earshot](https://github.com/pykeio/earshot) checks that a voice is left | 30 ms |
| **Noise reduction** | Turns down steady noise (Background) and key presses (Impact), without AI | 10 ms |
| **Noise gate** | Silence between sentences, with a manual or automatic threshold | none |
| **Compressor** | Evens out loud and quiet speech | none |
| **Equalizer** | Ten bands: bell, shelves and cuts, with a live spectrum. Each can work **only when needed**, to tame a sharp “s” for example | none |
| **Warmth** | Adds soft overtones, as a tube does, without getting louder. The slider is under the equalizer | none |
| **Limiter** | Always on. Keeps boosts from clipping | none |

An effect that is off costs no delay and no CPU time.

**Mic monitoring** plays the result to your headphones. Settings can be saved as presets, the EQ also
on its own. Everything is restored on the next start, except that monitoring starts switched off.

**Set up my voice** listens to your room for 3 seconds and to your voice for about 10. Then it sets the
EQ, gate, compressor and warmth for you. Compare before and after, and keep the result as the preset
“My voice” or undo it. It measures averages and records nothing. While it listens, other apps hear you
without those effects.

## Setup

Only a signed driver can add a microphone to Windows. MicStrip brings one along, VB-CABLE by VB-Audio:

1. Open MicStrip and press **Set up VB-CABLE**. Allow it, press **Install Driver** in VB-Audio's
   window, and restart the computer.
2. Open MicStrip again. It now sends your voice to **CABLE Input** by itself.
3. In Discord, OBS or your game, choose **CABLE Output** as the microphone. For a game without that
   setting, make it the default microphone in the sound settings of Windows.
4. Turn off noise suppression there, so it isn't applied twice.

Windows may switch to the cable as its default for all sound. If you can't hear anything afterwards,
choose your headphones again in the sound settings. MicStrip tells you when that happened.

Windows then lists one more speaker, **CABLE Input**, and one more microphone, **CABLE Output**. Both
are needed. VB-CABLE adds a third device, **CABLE In 16ch**, which MicStrip turns off once. To get it
back, allow it under Settings > System > Sound > All sound devices.

Any other virtual cable works too. MicStrip has to keep running, but its window can hide in the
tray. To remove VB-CABLE, use the list of installed apps in Windows.

## Start with Windows, and the tray

Under **Settings**, at the top right. All of it is off at first.

- **Start with Windows** opens MicStrip when you sign in, and **Start in the tray** keeps its window
  hidden then. After moving `micstrip.exe` to another folder, switch it on again.
- **Close to the tray** and **Minimize to the tray** hide the window while MicStrip keeps processing
  your microphone. Click its icon next to the clock to open it, right-click it to quit. Windows 11
  puts new icons behind the **^** arrow.

## Good to know

- MicStrip takes the raw sound of the microphone, without the audio enhancements of Windows. Windows 11
  cleans some microphones with an AI of its own (Voice Clarity), and two of them in a row remove the
  voice. For the same reason, don't choose a microphone that another program already cleaned.
- Music, chimes and deep thumps can still get through right after you spoke. The noise gate, or
  Impact under *Noise reduction*, helps with those.
- The effects need about 3 % of one processor core and no graphics card. The window redraws five
  times per second while another app is in front, and not at all while minimized or in the tray.

## Build

With [Rust](https://rustup.rs) 1.96 or newer:

```
cargo build --release
```

The result is `target/release/micstrip.exe`. It needs no other files. For quick rebuilds while
working on it, use `cargo run`: the libraries are optimized there as well, so it runs in real time.

MicStrip should also build on Linux and macOS, but has only been tested on Windows 11.

## Presets

They are JSON files in `%APPDATA%\MicStrip`, in `presets` and `eq`. The ••• button next to a preset
opens the folder. Copy files in or out to share them. Set `MICSTRIP_DIR` to use another folder.

## How it's built

```
src/
  settings.rs       all settings, built-in presets, files
  cable.rs          the included setup of VB-CABLE
  tray.rs           the icon next to the clock
  autostart.rs      starting with Windows
  engine.rs         devices, streams, reconnecting, clock drift between devices
  raw_input.rs      the microphone without the effects of Windows
  dsp/mod.rs        the Effect trait and the chain
  dsp/level.rs      automatic level, with voice detection
  dsp/denoise.rs    AI noise cancellation
  dsp/reduction.rs  noise reduction
  dsp/gate.rs       noise gate
  dsp/eq.rs         equalizer, with bands that work only when needed
  dsp/warmth.rs     warmth
  dsp/compressor.rs compressor and limiter
  dsp/resample.rs   sample rate conversion
  ui/               the window
  ui/voice_setup.rs “Set up my voice”
```

Each effect is one file that implements `Effect`. To replace one, write another file with the same
trait and put it in `Chain::new`.

```
cargo test                                                    # effects, presets and interface
cargo test --release live -- --ignored --nocapture            # real devices, for ten seconds
```

`render` in `dsp/mod.rs` runs a recording through a preset, to listen to a change.

## License

[MIT](LICENSE). DeepFilterNet and its model are by Hendrik Schröter, used through
[deep-filter-rt](https://github.com/chpio/voice-filter). Voice detection is
[Earshot](https://github.com/pykeio/earshot) by pyke.io. Both are under MIT or Apache 2.0. RNNoise and
its model are by Xiph.Org and Mozilla, used through [nnnoiseless](https://github.com/jneem/nnnoiseless)
under its [BSD license](docs/nnnoiseless-license.txt).

`assets/VBCABLE_Driver_Pack46.zip` is the unmodified package of VB-CABLE by VB-Audio, from
[www.vb-cable.com](https://www.vb-cable.com). It isn't open source and not under the MIT license.
VB-CABLE is donationware, all participations are welcome. Companies and institutions that hand it out
need licenses from VB-Audio, see [their rules](https://vb-audio.com/Services/licensing.htm).

MicStrip isn't affiliated with SteelSeries or VB-Audio.
