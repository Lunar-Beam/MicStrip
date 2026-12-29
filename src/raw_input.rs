//! Opens a microphone past the effects of Windows. Windows 11 cleans some microphones with an AI of its
//! own ("Voice Clarity"). What that leaves of a voice is noise to our models, and they remove it all.
//! cpal can't ask for the raw sound.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use windows::Win32::{
    Foundation::{CloseHandle, E_NOTIMPL, HANDLE},
    Media::Audio::*,
    System::{
        Com::{CLSCTX_ALL, CoCreateInstance, CoIncrementMTAUsage, CoTaskMemFree},
        Threading::{AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject},
    },
};
use windows::core::{HSTRING, Result, w};

/// Listens until it's dropped.
pub struct Stream {
    quit: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.quit.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Gives the stream and its number of channels. `hear` gets the channels and the sample rate, and makes
/// what takes the samples. `failed` is set when the microphone is lost.
pub fn open<F: FnMut(&[f32])>(
    id: &str,
    hear: impl FnOnce(usize, f64) -> F + Send + 'static,
    failed: Arc<AtomicBool>,
) -> Result<(Stream, usize)> {
    let id = HSTRING::from(id.trim_start_matches("wasapi:"));
    let quit = Arc::new(AtomicBool::new(false));
    let (tell, told) = mpsc::channel();
    let stop = quit.clone();
    let thread = thread::spawn(move || match unsafe { Microphone::open(&id) } {
        Err(e) => _ = tell.send(Err(e)),
        Ok(microphone) => {
            let _ = tell.send(Ok(microphone.channels));
            let hear = hear(microphone.channels, microphone.rate);
            if unsafe { microphone.listen(hear, &stop) }.is_err() {
                failed.store(true, Relaxed);
            }
        }
    });
    let stream = Stream { quit, thread: Some(thread) };
    let channels = told.recv().unwrap_or(Err(E_NOTIMPL.into()))?;
    Ok((stream, channels))
}

/// Whether an app plays on this device, even if it's quiet right now.
pub fn is_playing(id: &str) -> Result<bool> {
    unsafe {
        CoIncrementMTAUsage()?;
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDevice(&HSTRING::from(id.trim_start_matches("wasapi:")))?;
        let sessions = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
        for i in 0..sessions.GetCount()? {
            if sessions.GetSession(i)?.GetState()? == AudioSessionStateActive {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

struct Microphone {
    client: IAudioClient2,
    capture: IAudioCaptureClient,
    /// Windows sets it when there is new sound
    ready: HANDLE,
    channels: usize,
    rate: f64,
}

impl Drop for Microphone {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.ready);
        }
    }
}

impl Microphone {
    unsafe fn open(id: &HSTRING) -> Result<Self> {
        unsafe {
            CoIncrementMTAUsage()?; // COM works on every thread from here on
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let client: IAudioClient2 = devices.GetDevice(id)?.Activate(CLSCTX_ALL, None)?;
            client.SetClientProperties(&AudioClientProperties {
                cbSize: size_of::<AudioClientProperties>() as u32,
                bIsOffload: false.into(),
                eCategory: AudioCategory_Other,
                Options: AUDCLNT_STREAMOPTIONS_RAW,
            })?;

            let format = client.GetMixFormat()?;
            let (tag, channels, rate) = ((*format).wFormatTag, (*format).nChannels as usize, (*format).nSamplesPerSec as f64);
            // 3 is floating point, also at the start of the longer kind of format.
            let is_float = tag == 3 || (tag == 0xFFFE && (*format.cast::<WAVEFORMATEXTENSIBLE>()).SubFormat.data1 == 3);
            let is_float = is_float && (*format).wBitsPerSample == 32;
            // 100 ms of room for when the computer is busy. The sound still arrives every 10 ms.
            let started = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 1_000_000, 0, format, None);
            CoTaskMemFree(Some(format.cast()));
            started?;
            if !is_float {
                return Err(E_NOTIMPL.into());
            }
            let capture = client.GetService()?;
            let microphone = Self { client, capture, ready: CreateEventW(None, false, false, None)?, channels, rate };
            microphone.client.SetEventHandle(microphone.ready)?;
            microphone.client.Start()?;
            Ok(microphone)
        }
    }

    unsafe fn listen(&self, mut hear: impl FnMut(&[f32]), stop: &AtomicBool) -> Result<()> {
        unsafe {
            // Before other programs, as games need a lot of time. Without it, it works most of the time.
            let _ = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut 0);
            let mut silence = Vec::new();
            while !stop.load(Relaxed) {
                WaitForSingleObject(self.ready, 100);
                while self.capture.GetNextPacketSize()? > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                    self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    let count = frames as usize * self.channels;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                        silence.resize(count, 0.0); // the data means nothing then
                        hear(&silence);
                    } else {
                        hear(std::slice::from_raw_parts(data.cast(), count));
                    }
                    self.capture.ReleaseBuffer(frames)?;
                }
            }
            Ok(())
        }
    }
}
