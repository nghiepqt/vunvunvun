use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use ef_win32::JobObject;
use thiserror::Error;
use tokio::process::Command;

pub const DEFAULT_WHISPER_TIMEOUT: Duration = Duration::from_secs(45);
pub const DEFAULT_WHISPER_MEMORY_LIMIT_MB: u64 = 1536;

const PREFERRED_MODEL_FILENAMES: &[&str] = &[
    "ggml-large-v3-turbo-q4_0.bin",
    "ggml-large-v3-turbo.bin",
    "ggml-phowhisper-medium.bin",
    "ggml-phowhisper-base.bin",
];

#[must_use]
pub fn default_whisper_threads() -> u32 {
    if let Ok(raw) = std::env::var("VUN_WHISPER_THREADS")
        && let Ok(parsed) = raw.trim().parse::<u32>()
    {
        return parsed.clamp(1, 16);
    }
    let cores = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(4);
    u32::try_from(cores).unwrap_or(4).clamp(4, 8)
}

#[must_use]
pub fn default_whisper_audio_ctx() -> Option<u32> {
    parse_whisper_audio_ctx_env().0
}

#[must_use]
pub fn default_whisper_greedy() -> bool {
    let Ok(raw) = std::env::var("VUN_WHISPER_GREEDY") else {
        return true;
    };
    !matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

fn parse_whisper_audio_ctx_env() -> (Option<u32>, bool) {
    let Ok(raw) = std::env::var("VUN_WHISPER_AUDIO_CTX") else {
        return (None, true);
    };
    let trimmed = raw.trim().to_ascii_lowercase();
    if matches!(trimmed.as_str(), "0" | "off" | "false" | "no") {
        return (None, false);
    }
    if let Ok(parsed) = trimmed.parse::<u32>() {
        return (Some(parsed.clamp(64, 1500)), false);
    }
    (None, true)
}

/// Computes an encoder `--audio-ctx` sized to short WAV durations (< 20s) with 2.5 s headroom
/// rounded up to a 64-frame multiple, avoiding empty-padding encoder work on quick voice notes.
#[must_use]
pub fn compute_dynamic_audio_ctx(duration_ms: i64) -> Option<u32> {
    if duration_ms <= 0 || duration_ms >= 20_000 {
        return None;
    }
    let total_ms = u64::try_from(duration_ms).ok()?.saturating_add(2_500);
    let frames = total_ms.div_ceil(20);
    let rounded = frames.div_ceil(64).saturating_mul(64);
    let ctx = u32::try_from(rounded).ok()?.max(384);
    if ctx >= 1500 { None } else { Some(ctx) }
}

/// Resolves the Whisper `--language` argument, honoring a non-empty `VUN_WHISPER_LANG` override.
#[must_use]
pub fn resolve_whisper_language(env_override: Option<&str>, fallback: &str) -> String {
    if let Some(raw) = env_override {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    fallback.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperConfig {
    pub executable_path: PathBuf,
    pub model_path: PathBuf,
    pub language: String,
    pub threads: u32,
    pub audio_ctx: Option<u32>,
    pub dynamic_audio_ctx: bool,
    pub greedy: bool,
    pub timeout: Duration,
    pub memory_hard_limit_mb: u64,
}

impl WhisperConfig {
    /// Discovers a bundled or user-installed `whisper-cli` sidecar and Vietnamese-capable model.
    #[must_use]
    pub fn discover(models_dir: &Path, exe_dir: Option<&Path>, language: &str) -> Option<Self> {
        let executable_path = find_whisper_executable(models_dir, exe_dir)?;
        let model_path = find_whisper_model(models_dir)?;
        let (audio_ctx, dynamic_audio_ctx) = parse_whisper_audio_ctx_env();
        let env_lang = std::env::var("VUN_WHISPER_LANG").ok();
        let resolved_language = resolve_whisper_language(env_lang.as_deref(), language);
        Some(Self {
            executable_path,
            model_path,
            language: resolved_language,
            threads: default_whisper_threads(),
            audio_ctx,
            dynamic_audio_ctx,
            greedy: default_whisper_greedy(),
            timeout: DEFAULT_WHISPER_TIMEOUT,
            memory_hard_limit_mb: DEFAULT_WHISPER_MEMORY_LIMIT_MB,
        })
    }

    /// Returns a copy with `audio_ctx` dynamically sized for `duration_ms` when enabled and unset.
    #[must_use]
    pub fn for_audio_duration(&self, duration_ms: i64) -> Self {
        let mut cfg = self.clone();
        if cfg.audio_ctx.is_none() && cfg.dynamic_audio_ctx {
            cfg.audio_ctx = compute_dynamic_audio_ctx(duration_ms);
        }
        cfg
    }

    /// CLI arguments passed to `whisper.cpp` `whisper-cli`.
    #[must_use]
    pub fn cli_args(&self, wav_path: &Path) -> Vec<String> {
        let mut args = vec![
            "--model".to_string(),
            self.model_path.display().to_string(),
            "--file".to_string(),
            wav_path.display().to_string(),
            "--language".to_string(),
            self.language.clone(),
            "--threads".to_string(),
            self.threads.to_string(),
            "--no-timestamps".to_string(),
            "--no-prints".to_string(),
        ];
        if self.greedy {
            args.push("--beam-size".to_string());
            args.push("1".to_string());
            args.push("--best-of".to_string());
            args.push("1".to_string());
        }
        if let Some(ctx) = self.audio_ctx {
            args.push("--audio-ctx".to_string());
            args.push(ctx.to_string());
        }
        args
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperOutput {
    pub text: String,
    pub latency_ms: u64,
    pub model_name: String,
}

#[derive(Debug, Error)]
pub enum WhisperError {
    #[error("audio input file missing: {0}")]
    MissingInput(PathBuf),
    #[error("failed to spawn whisper sidecar: {0}")]
    Spawn(String),
    #[error("whisper sidecar timed out after {0:?}")]
    Timeout(Duration),
    #[error("whisper sidecar exited with status {code:?}: {stderr}")]
    NonZeroExit { code: Option<i32>, stderr: String },
    #[error("whisper sidecar produced an empty transcript")]
    EmptyTranscript,
}

fn find_whisper_executable(models_dir: &Path, exe_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(env_bin) = std::env::var_os("VUN_WHISPER_BIN") {
        let candidate = PathBuf::from(env_bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let bin_names: &[&str] = if cfg!(windows) {
        &["whisper-cli.exe", "whisper-cli"]
    } else {
        &["whisper-cli", "whisper-cli.exe"]
    };

    if let Some(dir) = exe_dir {
        for name in bin_names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let whisper_dir = models_dir.join("whisper");
    for name in bin_names {
        let candidate = whisper_dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn find_whisper_model(models_dir: &Path) -> Option<PathBuf> {
    if let Some(env_model) = std::env::var_os("VUN_WHISPER_MODEL") {
        let candidate = PathBuf::from(env_model);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let whisper_dir = models_dir.join("whisper");
    if !whisper_dir.is_dir() {
        return None;
    }

    for name in PREFERRED_MODEL_FILENAMES {
        let candidate = whisper_dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let mut fallback: Vec<PathBuf> = std::fs::read_dir(&whisper_dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("bin") || ext.eq_ignore_ascii_case("gguf")
                    })
        })
        .collect();
    fallback.sort();
    fallback.into_iter().next()
}

/// Normalizes `whisper-cli` stdout by removing blank-audio markers and collapsing whitespace.
#[must_use]
pub fn clean_whisper_transcript(raw: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for line in raw.lines() {
        let cleaned = line
            .replace("[BLANK_AUDIO]", "")
            .replace("[blank_audio]", "")
            .replace("(blank audio)", "")
            .replace("(BLANK AUDIO)", "");
        for word in cleaned.split_whitespace() {
            parts.push(word.to_string());
        }
    }
    parts.join(" ")
}

/// Runs `whisper.cpp` sidecar transcription on `wav_path` under a Win32 `JobObject` and timeout.
pub async fn transcribe_wav(
    config: &WhisperConfig,
    wav_path: &Path,
) -> Result<WhisperOutput, WhisperError> {
    if !wav_path.is_file() {
        return Err(WhisperError::MissingInput(wav_path.to_path_buf()));
    }

    let started = Instant::now();
    let args = config.cli_args(wav_path);
    let mut cmd = Command::new(&config.executable_path);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = cmd
        .spawn()
        .map_err(|e| WhisperError::Spawn(e.to_string()))?;
    let limit_bytes = usize::try_from(config.memory_hard_limit_mb.saturating_mul(1024 * 1024)).ok();
    let output = {
        let _job_guard = match (child.id(), limit_bytes) {
            (Some(pid), limit) => match JobObject::new(limit) {
                Ok(job) => {
                    if let Err(err) = job.assign_process_id(pid) {
                        tracing::warn!(%err, pid, "Failed to assign whisper sidecar to JobObject");
                    }
                    Some(job)
                }
                Err(err) => {
                    tracing::warn!(%err, "Failed to create JobObject for whisper sidecar");
                    None
                }
            },
            _ => None,
        };

        tokio::time::timeout(config.timeout, child.wait_with_output())
            .await
            .map_err(|_| WhisperError::Timeout(config.timeout))?
            .map_err(|e| WhisperError::Spawn(e.to_string()))?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(WhisperError::NonZeroExit {
            code: output.status.code(),
            stderr,
        });
    }

    let raw_stdout = String::from_utf8_lossy(&output.stdout);
    let text = clean_whisper_transcript(&raw_stdout);
    if text.is_empty() {
        return Err(WhisperError::EmptyTranscript);
    }

    let model_name = config
        .model_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("whisper")
        .to_string();
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    Ok(WhisperOutput {
        text,
        latency_ms,
        model_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_whisper_language_prefers_non_empty_override_and_falls_back() {
        assert_eq!(resolve_whisper_language(None, "auto"), "auto");
        assert_eq!(resolve_whisper_language(Some(""), "auto"), "auto");
        assert_eq!(resolve_whisper_language(Some("   "), "auto"), "auto");
        assert_eq!(resolve_whisper_language(Some(" vi "), "auto"), "vi");
    }

    #[test]
    fn clean_whisper_transcript_strips_blank_audio_and_normalizes_whitespace() {
        assert_eq!(
            clean_whisper_transcript(
                "  [BLANK_AUDIO]\n  Gọi nha sĩ   chiều thứ năm  \n(blank audio) "
            ),
            "Gọi nha sĩ chiều thứ năm"
        );
        assert_eq!(clean_whisper_transcript("[BLANK_AUDIO] (blank audio)"), "");
    }

    #[test]
    fn discover_prioritizes_vietnamese_capable_models_and_returns_none_when_missing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let whisper_dir = models_dir.join("whisper");
        std::fs::create_dir_all(&whisper_dir).expect("mkdir");

        assert!(WhisperConfig::discover(&models_dir, None, "vi").is_none());

        let bin_name = if cfg!(windows) {
            "whisper-cli.exe"
        } else {
            "whisper-cli"
        };
        let bin_path = whisper_dir.join(bin_name);
        std::fs::write(&bin_path, b"stub").expect("write bin");
        assert!(WhisperConfig::discover(&models_dir, None, "vi").is_none());

        let fallback_model = whisper_dir.join("ggml-small.bin");
        let phowhisper_model = whisper_dir.join("ggml-phowhisper-medium.bin");
        let turbo_model = whisper_dir.join("ggml-large-v3-turbo-q4_0.bin");

        std::fs::write(&fallback_model, b"m").expect("write small");
        let cfg1 = WhisperConfig::discover(&models_dir, None, "vi").expect("discover fallback");
        assert_eq!(cfg1.model_path, fallback_model);

        std::fs::write(&phowhisper_model, b"m").expect("write phowhisper");
        let cfg2 = WhisperConfig::discover(&models_dir, None, "vi").expect("discover phowhisper");
        assert_eq!(cfg2.model_path, phowhisper_model);

        std::fs::write(&turbo_model, b"m").expect("write turbo");
        let cfg3 = WhisperConfig::discover(&models_dir, None, "vi").expect("discover turbo");
        assert_eq!(cfg3.model_path, turbo_model);
    }

    #[test]
    fn cli_args_include_threads_greedy_and_optional_audio_ctx() {
        let cfg = WhisperConfig {
            executable_path: PathBuf::from("whisper-cli.exe"),
            model_path: PathBuf::from("ggml-large-v3-turbo-q4_0.bin"),
            language: "vi".to_string(),
            threads: 6,
            audio_ctx: Some(512),
            dynamic_audio_ctx: true,
            greedy: true,
            timeout: Duration::from_secs(10),
            memory_hard_limit_mb: 1536,
        };
        let args = cfg.cli_args(Path::new("voice.wav"));
        assert!(args.windows(2).any(|w| w == ["--threads", "6"]));
        assert!(args.windows(2).any(|w| w == ["--beam-size", "1"]));
        assert!(args.windows(2).any(|w| w == ["--best-of", "1"]));
        assert!(args.windows(2).any(|w| w == ["--audio-ctx", "512"]));
    }

    #[test]
    fn compute_dynamic_audio_ctx_scales_short_clips_and_disables_for_long_or_empty() {
        assert_eq!(compute_dynamic_audio_ctx(0), None);
        assert_eq!(compute_dynamic_audio_ctx(-500), None);
        assert_eq!(compute_dynamic_audio_ctx(3_000), Some(384));
        assert_eq!(compute_dynamic_audio_ctx(8_000), Some(576));
        assert_eq!(compute_dynamic_audio_ctx(12_000), Some(768));
        assert_eq!(compute_dynamic_audio_ctx(20_000), None);

        let base = WhisperConfig {
            executable_path: PathBuf::from("whisper-cli.exe"),
            model_path: PathBuf::from("ggml-large-v3-turbo-q4_0.bin"),
            language: "vi".to_string(),
            threads: 4,
            audio_ctx: None,
            dynamic_audio_ctx: true,
            greedy: true,
            timeout: Duration::from_secs(10),
            memory_hard_limit_mb: 1536,
        };
        assert_eq!(base.for_audio_duration(3_000).audio_ctx, Some(384));

        let fixed = WhisperConfig {
            audio_ctx: Some(640),
            ..base.clone()
        };
        assert_eq!(fixed.for_audio_duration(3_000).audio_ctx, Some(640));

        let disabled = WhisperConfig {
            dynamic_audio_ctx: false,
            ..base
        };
        assert_eq!(disabled.for_audio_duration(3_000).audio_ctx, None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn transcribe_wav_executes_sidecar_and_returns_vietnamese_text() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("whisper-cli");
        let model = dir.path().join("ggml-phowhisper-medium.bin");
        let wav = dir.path().join("sample.wav");

        std::fs::write(&model, b"model").expect("write model");
        std::fs::write(&wav, b"RIFF0000WAVE").expect("write wav");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '  [BLANK_AUDIO]\\nGọi nha sĩ chiều thứ năm\\n'\n",
        )
        .expect("write script");
        let mut perms = std::fs::metadata(&script).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).expect("chmod");

        let cfg = WhisperConfig {
            executable_path: script,
            model_path: model,
            language: "vi".to_string(),
            threads: 4,
            audio_ctx: None,
            dynamic_audio_ctx: true,
            greedy: true,
            timeout: Duration::from_secs(5),
            memory_hard_limit_mb: 512,
        };

        let out = transcribe_wav(&cfg, &wav).await.expect("transcribe");
        assert_eq!(out.text, "Gọi nha sĩ chiều thứ năm");
        assert_eq!(out.model_name, "ggml-phowhisper-medium.bin");
    }
}
