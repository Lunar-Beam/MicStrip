# MicStrip

[![Downloads](https://img.shields.io/github/downloads/christian45410/MicStrip/total)](https://github.com/christian45410/MicStrip/releases)
[![Latest release](https://img.shields.io/github/v/release/christian45410/MicStrip)](https://github.com/christian45410/MicStrip/releases/latest)

Free, open-source microphone software for Windows. It cleans up your mic before it reaches Discord, OBS or your game.

![MicStrip](docs/screenshot.png)

## Features

- AI noise cancellation
- Echo cancellation, so your mic doesn't pick up your speakers
- Automatic mic level
- Noise gate, noise reduction and compressor
- 10-band EQ with dynamic bands
- Warmth (tube-style saturation)
- Voice setup that picks settings for you
- Mic monitoring
- Presets
- Starts with Windows and runs in the tray
- Updates from the settings

Everything runs on your PC and uses about 3% of one CPU core. No account, no telemetry. It only goes online when you set up VB-CABLE or check for updates.

## Setup

1. Open MicStrip and click **Set up VB-CABLE**. Install the driver and restart.
2. Open MicStrip again and pick your microphone.
3. In Discord, OBS or your game, select **CABLE Output** as the microphone.
4. Turn off noise suppression in those apps.

No sound after installing the driver? Set your headphones as the default output in Windows again.

## Build

Requires [Rust](https://rustup.rs) 1.96 or newer.

```
cargo build --release
```

The app is `target/release/micstrip.exe`. Run the tests with `cargo test`. Only tested on Windows 11.

## Presets

Presets are JSON files in `%APPDATA%\MicStrip`. To share one, send the file.

## Credits

- [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) by Hendrik Schröter, through [deep-filter-rt](https://github.com/chpio/voice-filter) (MIT/Apache 2.0)
- [RNNoise](https://github.com/xiph/rnnoise) by Xiph.Org and Mozilla, through [nnnoiseless](https://github.com/jneem/nnnoiseless) ([BSD](docs/nnnoiseless-license.txt))
- [Earshot](https://github.com/pykeio/earshot) by pyke.io (MIT/Apache 2.0)
- [VB-CABLE](https://www.vb-cable.com) by VB-Audio. Donationware, not open source. MicStrip downloads it from VB-Audio's website.

## License

[MIT](LICENSE). Not affiliated with SteelSeries or VB-Audio.
