use crate::audio::{AudioBlock, AudioFormat, Encoding};
use std::{
    error::Error,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    slice,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Media::{
            Audio::{
                AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
                AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_RESOURCES_INVALIDATED,
                AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, DEVICE_STATE_ACTIVE,
                IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
                MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture,
                eConsole,
            },
            KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE},
            Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT},
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
            Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject},
        },
    },
    core::{Error as WindowsError, PCWSTR},
};

struct Event(OwnedHandle);

impl Event {
    fn new() -> windows::core::Result<Self> {
        // The event is unnamed and automatically resets when one waiter is released.
        let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null())? };
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
}

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct MixFormat(*mut WAVEFORMATEX);

impl Drop for MixFormat {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

pub struct Capture {
    stop: StopCapture,
    thread: Option<JoinHandle<Result<(), String>>>,
}

#[derive(Clone)]
pub struct StopCapture(Arc<Event>);

impl StopCapture {
    pub fn new() -> windows::core::Result<Self> {
        Event::new().map(|event| Self(Arc::new(event)))
    }

    pub fn signal(&self) -> windows::core::Result<()> {
        unsafe { SetEvent(self.0.handle()) }
    }
}

impl Capture {
    pub fn start(
        callback: impl FnMut(AudioBlock) -> Result<(), String> + Send + 'static,
        on_failure: impl FnOnce() + Send + 'static,
        failed: Arc<AtomicBool>,
    ) -> Result<(Self, AudioFormat), String> {
        Self::start_with_stop(
            StopCapture::new().map_err(|error| error.to_string())?,
            callback,
            on_failure,
            failed,
        )
    }

    pub fn start_with_stop(
        stop: StopCapture,
        callback: impl FnMut(AudioBlock) -> Result<(), String> + Send + 'static,
        on_failure: impl FnOnce() + Send + 'static,
        failed: Arc<AtomicBool>,
    ) -> Result<(Self, AudioFormat), String> {
        let stop_event = stop.clone();
        let (ready, format) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("wasapi-capture".into())
            .spawn(move || {
                // Keep the callback's audio sender alive until failure is published.
                let mut callback = callback;
                let result = run_device(&stop_event.0, ready, &mut callback)
                    .map_err(|error| failure_message(error.as_ref()));
                if result.is_err() {
                    failed.store(true, Ordering::Release);
                    on_failure();
                }
                result
            })
            .map_err(|error| error.to_string())?;
        let mut capture = Self {
            stop,
            thread: Some(thread),
        };
        match format.recv() {
            Ok(format) => Ok((capture, format)),
            Err(_) => {
                capture.stop()?;
                Err("WASAPI closed before reporting the input format".into())
            }
        }
    }

    pub fn stop(&mut self) -> Result<(), String> {
        if let Some(thread) = self.thread.take() {
            // The Arc keeps the event open until the WASAPI thread exits.
            self.stop.signal().map_err(|error| error.to_string())?;
            return thread
                .join()
                .map_err(|_| "WASAPI capture thread panicked")?;
        }
        Ok(())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn failure_message(error: &(dyn Error + 'static)) -> String {
    match error.downcast_ref::<WindowsError>().map(WindowsError::code) {
        Some(AUDCLNT_E_DEVICE_INVALIDATED) => format!("default microphone was lost: {error}"),
        Some(AUDCLNT_E_RESOURCES_INVALIDATED) => {
            format!("WASAPI input stream was invalidated: {error}")
        }
        _ => error.to_string(),
    }
}

fn run_device(
    stop: &Event,
    ready: SyncSender<AudioFormat>,
    callback: &mut impl FnMut(AudioBlock) -> Result<(), String>,
) -> Result<(), Box<dyn Error>> {
    // All COM interfaces, including the audio buffers, stay on this thread.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let _apartment = ComApartment;
    let data = Event::new()?;
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let endpoint = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) }
        .map_err(|error| format!("opening the default Windows microphone: {error}"))?;
    let client: IAudioClient = unsafe { endpoint.Activate(CLSCTX_ALL, None)? };
    let mix = MixFormat(unsafe { client.GetMixFormat()? });
    let format = parse_format(&mix)?;
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            0,
            0,
            mix.0,
            None,
        )?;
        client.SetEventHandle(data.handle())?;
    }
    let input: IAudioCaptureClient = unsafe { client.GetService()? };
    // A quick release can arrive before the endpoint finishes opening.
    if unsafe { WaitForSingleObject(stop.handle(), 0) } == WAIT_OBJECT_0 {
        ready.send(format)?;
        return Ok(());
    }
    unsafe { client.Start()? };
    let result = ready
        .send(format)
        .map_err(Box::<dyn Error>::from)
        .and_then(|()| read_packets(&endpoint, &input, stop, &data, format, callback));
    let stopped = unsafe { client.Stop() };
    result?;
    stopped?;
    Ok(())
}

fn parse_format(mix: &MixFormat) -> Result<AudioFormat, Box<dyn Error>> {
    // GetMixFormat allocates a WAVEFORMATEX with cbSize extra bytes.
    let header = unsafe { mix.0.read_unaligned() };
    let tag = u32::from(header.wFormatTag);
    let encoding = match tag {
        WAVE_FORMAT_PCM => Encoding::Pcm,
        WAVE_FORMAT_IEEE_FLOAT => Encoding::Float,
        WAVE_FORMAT_EXTENSIBLE
            if usize::from(header.cbSize)
                >= size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>() =>
        {
            let extended = unsafe { mix.0.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
            match extended.SubFormat {
                KSDATAFORMAT_SUBTYPE_PCM => Encoding::Pcm,
                KSDATAFORMAT_SUBTYPE_IEEE_FLOAT => Encoding::Float,
                _ => return Err("unsupported WASAPI mix subformat".into()),
            }
        }
        _ => return Err(format!("unsupported WASAPI mix format tag {tag}").into()),
    };
    let format = AudioFormat {
        rate: header.nSamplesPerSec,
        channels: usize::from(header.nChannels),
        bits: header.wBitsPerSample,
        encoding,
    };
    let supported_bits = match encoding {
        Encoding::Pcm => matches!(format.bits, 8 | 16 | 24 | 32),
        Encoding::Float => matches!(format.bits, 32 | 64),
    };
    if !supported_bits
        || format.rate == 0
        || format.channels == 0
        || format.frame_bytes() != usize::from(header.nBlockAlign)
    {
        return Err(format!("unsupported WASAPI input format: {format:?}").into());
    }
    Ok(format)
}

fn read_packets(
    endpoint: &IMMDevice,
    input: &IAudioCaptureClient,
    stop: &Event,
    data: &Event,
    format: AudioFormat,
    callback: &mut impl FnMut(AudioBlock) -> Result<(), String>,
) -> Result<(), Box<dyn Error>> {
    let events = [stop.handle(), data.handle()];
    loop {
        match unsafe { WaitForMultipleObjects(&events, false, 1000) } {
            WAIT_OBJECT_0 => return Ok(()),
            WAIT_TIMEOUT => {
                // Check the selected endpoint if unplugging it stopped data events.
                if unsafe { endpoint.GetState()? } != DEVICE_STATE_ACTIVE {
                    return Err("default microphone was disconnected or disabled".into());
                }
            }
            WAIT_EVENT(1) => {}
            _ => return Err(WindowsError::from_thread().into()),
        }
        loop {
            match unsafe { WaitForSingleObject(stop.handle(), 0) } {
                WAIT_OBJECT_0 => return Ok(()),
                WAIT_TIMEOUT => {}
                _ => return Err(WindowsError::from_thread().into()),
            }
            if unsafe { input.GetNextPacketSize()? } == 0 {
                break;
            }
            let mut buffer = std::ptr::null_mut();
            let mut frames = 0;
            let mut flags = 0;
            unsafe { input.GetBuffer(&mut buffer, &mut frames, &mut flags, None, None)? };
            if frames == 0 {
                break;
            }
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            let discontinuity = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
            let data = if silent || buffer.is_null() {
                None
            } else {
                // WASAPI owns this buffer until ReleaseBuffer. Queue only our copy.
                Some(
                    unsafe {
                        slice::from_raw_parts(buffer, frames as usize * format.frame_bytes())
                    }
                    .to_vec(),
                )
            };
            unsafe { input.ReleaseBuffer(frames)? };
            if data.is_none() && !silent {
                return Err("WASAPI returned an empty audio packet".into());
            }
            callback(AudioBlock {
                frames: frames as usize,
                discontinuity,
                data,
            })?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn invalidated_endpoint_has_a_specific_error_message() {
        let error = WindowsError::from_hresult(AUDCLNT_E_DEVICE_INVALIDATED);
        assert!(failure_message(&error).starts_with("default microphone was lost:"));
    }

    #[test]
    #[ignore = "opens the default Windows microphone twice"]
    fn an_external_stop_releases_the_microphone_for_the_next_recording() {
        for _ in 0..2 {
            let stop = StopCapture::new().unwrap();
            let (audio, blocks) = mpsc::channel();
            let (mut capture, _) = Capture::start_with_stop(
                stop.clone(),
                move |block| audio.send(block.frames).map_err(|error| error.to_string()),
                || {},
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
            assert!(blocks.recv_timeout(Duration::from_secs(3)).unwrap() > 0);
            stop.signal().unwrap();
            // The producer exits without the caller having to join it first.
            loop {
                match blocks.recv_timeout(Duration::from_secs(3)) {
                    Ok(_) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(error) => panic!("capture did not stop: {error}"),
                }
            }
            capture.stop().unwrap();
        }
    }
}
