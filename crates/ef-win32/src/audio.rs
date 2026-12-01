use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

pub const VOICE_SAMPLE_RATE: u32 = 16_000;
pub const VOICE_CHANNELS: u16 = 1;
pub const VOICE_BITS_PER_SAMPLE: u16 = 16;
pub const MAX_VOICE_DURATION_SECS: usize = 600;
pub const SILENCE_TRIM_FRAME_MS: usize = 20;
pub const SILENCE_TRIM_PAD_MS: usize = 200;
pub const SILENCE_TRIM_RMS_THRESHOLD: u32 = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceCaptureStartError {
    PermissionDenied,
    NoMicrophone,
    DeviceUnavailable(String),
}

impl fmt::Display for VoiceCaptureStartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PermissionDenied => f.write_str("microphone permission denied"),
            Self::NoMicrophone => f.write_str("no microphone capture endpoint available"),
            Self::DeviceUnavailable(msg) => write!(f, "microphone unavailable: {msg}"),
        }
    }
}

impl std::error::Error for VoiceCaptureStartError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedAudio {
    pub file_path: PathBuf,
    pub duration_ms: i64,
    pub sample_count: usize,
}

/// Computes integer millisecond duration from mono PCM sample count and sample rate.
#[must_use]
pub fn wav_duration_ms(sample_count: usize, sample_rate: u32) -> i64 {
    if sample_rate == 0 || sample_count == 0 {
        return 0;
    }
    let ms = (u128::try_from(sample_count).unwrap_or(0) * 1_000) / u128::from(sample_rate);
    i64::try_from(ms).unwrap_or(i64::MAX)
}

/// Trims leading and trailing low-energy frames using conservative RMS VAD while preserving
/// padding on both ends (200 ms) so speech onset and Vietnamese tone tails stay intact.
///
/// If no frame exceeds the energy threshold (e.g. very quiet recording or silence), returns
/// `samples` unchanged rather than discarding audio.
#[must_use]
pub fn trim_silence_pcm16(samples: &[i16], sample_rate: u32) -> &[i16] {
    if samples.is_empty() || sample_rate == 0 {
        return samples;
    }
    let frame_len = ((sample_rate as usize).saturating_mul(SILENCE_TRIM_FRAME_MS) / 1_000).max(1);
    let threshold_sq =
        u64::from(SILENCE_TRIM_RMS_THRESHOLD) * u64::from(SILENCE_TRIM_RMS_THRESHOLD);

    let mut first_active: Option<usize> = None;
    let mut last_active: Option<usize> = None;

    for (idx, chunk) in samples.chunks(frame_len).enumerate() {
        let mut sum_sq: u64 = 0;
        for &sample in chunk {
            let mag = u64::from(sample.unsigned_abs());
            sum_sq = sum_sq.saturating_add(mag * mag);
        }
        let chunk_len = u64::try_from(chunk.len()).unwrap_or(1);
        if sum_sq >= threshold_sq.saturating_mul(chunk_len) {
            if first_active.is_none() {
                first_active = Some(idx);
            }
            last_active = Some(idx);
        }
    }

    let (Some(first), Some(last)) = (first_active, last_active) else {
        return samples;
    };

    let pad_samples = (sample_rate as usize).saturating_mul(SILENCE_TRIM_PAD_MS) / 1_000;
    let start = first.saturating_mul(frame_len).saturating_sub(pad_samples);
    let end = last
        .saturating_add(1)
        .saturating_mul(frame_len)
        .saturating_add(pad_samples)
        .min(samples.len());
    &samples[start..end]
}

/// Encodes mono 16-bit PCM samples as a standard 44-byte-header RIFF/WAVE file.
#[must_use]
pub fn encode_wav_pcm16_mono(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    let data_bytes_len = samples.len().saturating_mul(2);
    let data_size = u32::try_from(data_bytes_len).unwrap_or(u32::MAX);
    let riff_size = 36u32.saturating_add(data_size);
    let byte_rate = sample_rate
        .saturating_mul(u32::from(VOICE_CHANNELS))
        .saturating_mul(u32::from(VOICE_BITS_PER_SAMPLE) / 8);
    let block_align = VOICE_CHANNELS.saturating_mul(VOICE_BITS_PER_SAMPLE / 8);

    let mut out = Vec::with_capacity(44 + data_bytes_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM audio format
    out.extend_from_slice(&VOICE_CHANNELS.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&VOICE_BITS_PER_SAMPLE.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Writes mono 16-bit PCM samples as a WAV file and returns its duration in milliseconds.
pub fn write_wav_pcm16_mono(path: &Path, sample_rate: u32, samples: &[i16]) -> Result<i64, String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create temp audio dir: {e}"))?;
    }
    let wav = encode_wav_pcm16_mono(sample_rate, samples);
    std::fs::write(path, wav).map_err(|e| format!("failed to write WAV file: {e}"))?;
    Ok(wav_duration_ms(samples.len(), sample_rate))
}

/// Active native WASAPI voice capture session recording 16 kHz mono PCM into `temp_dir`.
pub struct VoiceRecorder {
    stop_flag: Arc<AtomicBool>,
    discard_flag: Arc<AtomicBool>,
    result_rx: Option<std::sync::mpsc::Receiver<Result<RecordedAudio, String>>>,
    thread: Option<JoinHandle<()>>,
}

impl VoiceRecorder {
    pub fn start(output_path: PathBuf) -> Result<Self, VoiceCaptureStartError> {
        #[cfg(windows)]
        {
            windows_audio::start_capture(output_path)
        }
        #[cfg(not(windows))]
        {
            let _ = output_path;
            Err(VoiceCaptureStartError::NoMicrophone)
        }
    }

    /// Stops recording, writes the WAV file to disk, and returns its metadata.
    pub fn stop_and_save(mut self) -> Result<RecordedAudio, String> {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        if let Some(rx) = self.result_rx.take() {
            rx.recv()
                .map_err(|_| "voice capture thread exited without result".to_string())?
        } else {
            Err("voice capture already finished".to_string())
        }
    }

    /// Stops recording and discards buffered audio without writing a file.
    pub fn cancel(mut self) {
        self.discard_flag.store(true, Ordering::Release);
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.result_rx.take();
    }
}

impl Drop for VoiceRecorder {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.discard_flag.store(true, Ordering::Release);
            self.stop_flag.store(true, Ordering::Release);
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(windows)]
mod windows_audio {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_NOT_FOUND};
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
        IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };

    use super::{
        MAX_VOICE_DURATION_SECS, RecordedAudio, VOICE_BITS_PER_SAMPLE, VOICE_CHANNELS,
        VOICE_SAMPLE_RATE, VoiceCaptureStartError, VoiceRecorder, trim_silence_pcm16,
        write_wav_pcm16_mono,
    };

    struct ComInitGuard(bool);

    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Balanced `CoUninitialize` for `CoInitializeEx` on this worker thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    fn classify_hresult(err: &windows::core::Error, fallback: &str) -> VoiceCaptureStartError {
        let code = err.code();
        if code == E_ACCESSDENIED {
            VoiceCaptureStartError::PermissionDenied
        } else if code == ERROR_NOT_FOUND.to_hresult() {
            VoiceCaptureStartError::NoMicrophone
        } else {
            VoiceCaptureStartError::DeviceUnavailable(format!("{fallback}: {err}"))
        }
    }

    pub(super) fn start_capture(
        output_path: PathBuf,
    ) -> Result<VoiceRecorder, VoiceCaptureStartError> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let discard_flag = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) =
            std::sync::mpsc::sync_channel::<Result<(), VoiceCaptureStartError>>(1);
        let (result_tx, result_rx) =
            std::sync::mpsc::sync_channel::<Result<RecordedAudio, String>>(1);

        let stop_bg = Arc::clone(&stop_flag);
        let discard_bg = Arc::clone(&discard_flag);

        let thread = std::thread::Builder::new()
            .name("ef-win32-wasapi".to_string())
            .spawn(move || {
                // SAFETY: Dedicated MTA COM apartment for WASAPI shared-mode audio capture.
                let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                let _com_guard = ComInitGuard(com_ok);

                // SAFETY: Create default Windows multimedia device enumerator.
                let enumerator: IMMDeviceEnumerator =
                    match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                        Ok(e) => e,
                        Err(err) => {
                            let _ = ready_tx.send(Err(classify_hresult(
                                &err,
                                "CoCreateInstance(MMDeviceEnumerator)",
                            )));
                            return;
                        }
                    };

                // SAFETY: Query default console capture endpoint (microphone).
                let device = match unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) }
                {
                    Ok(d) => d,
                    Err(err) => {
                        let _ =
                            ready_tx.send(Err(classify_hresult(&err, "GetDefaultAudioEndpoint")));
                        return;
                    }
                };

                // SAFETY: Activate `IAudioClient` on default capture endpoint.
                let audio_client: IAudioClient = match unsafe { device.Activate(CLSCTX_ALL, None) }
                {
                    Ok(c) => c,
                    Err(err) => {
                        let _ = ready_tx.send(Err(classify_hresult(&err, "IMMDevice::Activate")));
                        return;
                    }
                };

                let wf = WAVEFORMATEX {
                    wFormatTag: u16::try_from(WAVE_FORMAT_PCM).unwrap_or(1),
                    nChannels: VOICE_CHANNELS,
                    nSamplesPerSec: VOICE_SAMPLE_RATE,
                    nAvgBytesPerSec: VOICE_SAMPLE_RATE
                        * u32::from(VOICE_CHANNELS)
                        * (u32::from(VOICE_BITS_PER_SAMPLE) / 8),
                    nBlockAlign: VOICE_CHANNELS * (VOICE_BITS_PER_SAMPLE / 8),
                    wBitsPerSample: VOICE_BITS_PER_SAMPLE,
                    cbSize: 0,
                };

                // 1 second shared buffer with Windows WASAPI automatic sample-rate conversion to 16 kHz mono PCM16.
                let stream_flags =
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                // SAFETY: `wf` is valid for the duration of `Initialize`.
                if let Err(err) = unsafe {
                    audio_client.Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        stream_flags,
                        10_000_000,
                        0,
                        &raw const wf,
                        None,
                    )
                } {
                    let _ = ready_tx.send(Err(classify_hresult(&err, "IAudioClient::Initialize")));
                    return;
                }

                // SAFETY: Acquire `IAudioCaptureClient` service from initialized `IAudioClient`.
                let capture_client: IAudioCaptureClient = match unsafe { audio_client.GetService() }
                {
                    Ok(c) => c,
                    Err(err) => {
                        let _ =
                            ready_tx.send(Err(classify_hresult(&err, "IAudioClient::GetService")));
                        return;
                    }
                };

                // SAFETY: Start shared-mode audio capture stream.
                if let Err(err) = unsafe { audio_client.Start() } {
                    let _ = ready_tx.send(Err(classify_hresult(&err, "IAudioClient::Start")));
                    return;
                }

                if ready_tx.send(Ok(())).is_err() {
                    let _ = unsafe { audio_client.Stop() };
                    return;
                }

                let max_samples =
                    (VOICE_SAMPLE_RATE as usize).saturating_mul(MAX_VOICE_DURATION_SECS);
                let mut samples: Vec<i16> = Vec::with_capacity((VOICE_SAMPLE_RATE as usize) * 8);

                while !stop_bg.load(Ordering::Acquire) && samples.len() < max_samples {
                    loop {
                        // SAFETY: Query frames in next available WASAPI capture packet.
                        let packet_frames = match unsafe { capture_client.GetNextPacketSize() } {
                            Ok(n) => n,
                            Err(_) => break,
                        };
                        if packet_frames == 0 {
                            break;
                        }

                        let mut data_ptr: *mut u8 = std::ptr::null_mut();
                        let mut num_frames: u32 = 0;
                        let mut flags: u32 = 0;
                        // SAFETY: Read captured PCM16 mono frames from WASAPI buffer and release promptly.
                        if unsafe {
                            capture_client.GetBuffer(
                                &mut data_ptr,
                                &mut num_frames,
                                &mut flags,
                                None,
                                None,
                            )
                        }
                        .is_err()
                        {
                            break;
                        }

                        let frames = num_frames as usize;
                        let remaining = max_samples.saturating_sub(samples.len());
                        let take_frames = frames.min(remaining);
                        let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;

                        if is_silent || data_ptr.is_null() {
                            samples.resize(samples.len() + take_frames, 0);
                        } else {
                            let byte_len = take_frames.saturating_mul(2);
                            // SAFETY: `data_ptr` points to `num_frames * 2` bytes of 16-bit mono PCM.
                            let raw = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                            for pair in raw.chunks_exact(2) {
                                samples.push(i16::from_le_bytes([pair[0], pair[1]]));
                            }
                        }

                        // SAFETY: Balance `GetBuffer` with `ReleaseBuffer(num_frames)`.
                        let _ = unsafe { capture_client.ReleaseBuffer(num_frames) };

                        if samples.len() >= max_samples {
                            break;
                        }
                    }

                    std::thread::sleep(Duration::from_millis(15));
                }

                // SAFETY: Stop WASAPI capture stream cleanly before writing WAV.
                let _ = unsafe { audio_client.Stop() };

                if discard_bg.load(Ordering::Acquire) {
                    return;
                }

                let trimmed = trim_silence_pcm16(&samples, VOICE_SAMPLE_RATE);
                let sample_count = trimmed.len();
                let res = write_wav_pcm16_mono(&output_path, VOICE_SAMPLE_RATE, trimmed).map(
                    |duration_ms| RecordedAudio {
                        file_path: output_path,
                        duration_ms,
                        sample_count,
                    },
                );
                let _ = result_tx.send(res);
            })
            .map_err(|e| VoiceCaptureStartError::DeviceUnavailable(e.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(VoiceRecorder {
                stop_flag,
                discard_flag,
                result_rx: Some(result_rx),
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(VoiceCaptureStartError::DeviceUnavailable(
                    "audio capture thread exited during initialization".to_string(),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_wav_pcm16_mono_writes_valid_riff_wave_header_and_samples() {
        let samples = [0i16, 1024, -1024, i16::MAX];
        let wav = encode_wav_pcm16_mono(VOICE_SAMPLE_RATE, &samples);
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes([wav[16], wav[17], wav[18], wav[19]]), 16);
        assert_eq!(u16::from_le_bytes([wav[20], wav[21]]), 1);
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1);
        assert_eq!(
            u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]),
            16_000
        );
        assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]), 8);
        assert_eq!(i16::from_le_bytes([wav[46], wav[47]]), 1024);
        assert_eq!(i16::from_le_bytes([wav[48], wav[49]]), -1024);
    }

    #[test]
    fn write_wav_pcm16_mono_persists_file_and_computes_duration() {
        let dir = tempfile::tempdir().expect("tempdir");
        let wav_path = dir.path().join("nested").join("voice-test.wav");
        let samples = vec![120i16; 8_000]; // 500 ms at 16 kHz
        let dur = write_wav_pcm16_mono(&wav_path, VOICE_SAMPLE_RATE, &samples).expect("write wav");
        assert_eq!(dur, 500);
        let bytes = std::fs::read(&wav_path).expect("read wav");
        assert_eq!(bytes.len(), 44 + 16_000);
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_voice_recorder_degrades_gracefully_with_no_microphone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let err = match VoiceRecorder::start(dir.path().join("voice.wav")) {
            Ok(_) => panic!("expected NoMicrophone on non-Windows"),
            Err(err) => err,
        };
        assert_eq!(err, VoiceCaptureStartError::NoMicrophone);
    }

    #[test]
    fn trim_silence_pcm16_trims_outer_silence_while_preserving_padding_and_mid_pauses() {
        // 2 s lead silence + 500 ms speech + 400 ms mid pause + 500 ms speech + 2 s tail silence
        let lead = 32_000usize;
        let tail = 32_000usize;
        let speech_a = 8_000usize;
        let mid_pause = 6_400usize;
        let speech_b = 8_000usize;

        let mut samples = Vec::with_capacity(lead + speech_a + mid_pause + speech_b + tail);
        samples.extend(std::iter::repeat_n(0i16, lead));
        samples.extend(std::iter::repeat_n(1_500i16, speech_a));
        samples.extend(std::iter::repeat_n(0i16, mid_pause));
        samples.extend(std::iter::repeat_n(-1_500i16, speech_b));
        samples.extend(std::iter::repeat_n(0i16, tail));

        let trimmed = trim_silence_pcm16(&samples, VOICE_SAMPLE_RATE);
        let pad_samples = (VOICE_SAMPLE_RATE as usize) * SILENCE_TRIM_PAD_MS / 1_000; // 3_200
        let expected_len = pad_samples + speech_a + mid_pause + speech_b + pad_samples;
        assert_eq!(trimmed.len(), expected_len);
        // Leading & trailing padding preserved around the speech + mid pause.
        assert_eq!(&trimmed[..pad_samples], &vec![0i16; pad_samples][..]);
        assert_eq!(
            &trimmed[pad_samples..pad_samples + speech_a + mid_pause + speech_b],
            &samples[lead..lead + speech_a + mid_pause + speech_b]
        );
        assert_eq!(
            &trimmed[trimmed.len() - pad_samples..],
            &vec![0i16; pad_samples][..]
        );
    }

    #[test]
    fn trim_silence_pcm16_keeps_all_quiet_recordings_intact() {
        let quiet = vec![40i16; 16_000];
        let trimmed = trim_silence_pcm16(&quiet, VOICE_SAMPLE_RATE);
        assert_eq!(trimmed.len(), quiet.len());
    }
}
