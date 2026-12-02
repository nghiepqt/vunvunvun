use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ef_core::{InboxSource, MotionLevel, UserProfile, new_entity_id};
use ef_sidecar::{WhisperConfig, transcribe_wav};
use ef_storage::{InboxAttachmentRepository, InboxAudioRepository, InboxRepository};
use ef_win32::{CaptureFeedbackStyle, CapturedImage};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceCaptureOutcome {
    pub inbox_id: Uuid,
    pub raw_text: String,
    pub transcribed: bool,
    pub audio_retained: bool,
}

/// Resolves the F1 capture confirmation feedback style from user preferences and OS reduced-motion.
#[must_use]
pub fn resolve_capture_feedback(
    profile: &UserProfile,
    os_reduced_motion: bool,
) -> CaptureFeedbackStyle {
    if os_reduced_motion || profile.motion == MotionLevel::None {
        CaptureFeedbackStyle::Instant
    } else {
        CaptureFeedbackStyle::BorderPulse
    }
}

/// Builds the immutable `inbox_item.raw_text` value for an image capture.
#[must_use]
pub fn image_placeholder_text(
    caption: Option<&str>,
    original_name: Option<&str>,
    stored_filename: &str,
) -> String {
    if let Some(cap) = caption
        && !cap.trim().is_empty()
    {
        return cap.to_string();
    }
    if let Some(name) = original_name
        && !name.trim().is_empty()
    {
        return format!("[image: {name}]");
    }
    format!("[image: {stored_filename}]")
}

fn sanitize_extension(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "png" => "png",
        "jpg" | "jpeg" => "jpg",
        "webp" => "webp",
        "gif" => "gif",
        "bmp" => "bmp",
        _ => "bin",
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Persists a plain-text F1 capture into `inbox_item` exclusively via `OpLog::apply`.
pub async fn persist_text_capture(
    inbox_repo: &InboxRepository,
    raw_text: String,
) -> Result<Uuid, String> {
    if raw_text.trim().is_empty() {
        return Err("cannot persist empty capture".to_string());
    }
    let id = new_entity_id();
    inbox_repo
        .create(id, raw_text, InboxSource::Hotkey)
        .await
        .map_err(|e| format!("failed to persist text capture: {e}"))?;
    Ok(id)
}

/// Persists captured clipboard/dropped images to `attachments_dir`, creates `inbox_item` rows
/// via `OpLog::apply`, and records device-local metadata in `inbox_attachment`.
pub async fn persist_image_capture(
    inbox_repo: &InboxRepository,
    attachment_repo: &InboxAttachmentRepository,
    attachments_dir: &Path,
    caption: Option<String>,
    images: Vec<CapturedImage>,
) -> Result<Vec<(Uuid, PathBuf)>, String> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    tokio::fs::create_dir_all(attachments_dir)
        .await
        .map_err(|e| format!("failed to create attachments_dir: {e}"))?;

    let mut saved = Vec::with_capacity(images.len());
    for img in images {
        let inbox_id = new_entity_id();
        let attachment_id = new_entity_id();
        let ext = sanitize_extension(&img.extension);
        let filename = format!("{attachment_id}.{ext}");
        let dest_path = attachments_dir.join(&filename);
        let byte_size = i64::try_from(img.bytes.len())
            .map_err(|_| "image payload exceeds i64 byte limit".to_string())?;
        let digest = sha256_hex(&img.bytes);

        tokio::fs::write(&dest_path, &img.bytes)
            .await
            .map_err(|e| format!("failed to write image attachment: {e}"))?;

        let raw_text =
            image_placeholder_text(caption.as_deref(), img.original_name.as_deref(), &filename);

        if let Err(err) = inbox_repo
            .create(inbox_id, raw_text, InboxSource::Image)
            .await
        {
            let _ = tokio::fs::remove_file(&dest_path).await;
            return Err(format!("failed to create image inbox_item: {err}"));
        }

        if let Err(err) = attachment_repo
            .insert(
                attachment_id,
                inbox_id,
                dest_path.to_string_lossy().into_owned(),
                img.mime_type,
                byte_size,
                digest,
            )
            .await
        {
            let _ = inbox_repo.delete(inbox_id).await;
            let _ = tokio::fs::remove_file(&dest_path).await;
            return Err(format!("failed to record inbox_attachment: {err}"));
        }

        saved.push((inbox_id, dest_path));
    }

    Ok(saved)
}

/// Transcribes a recorded WAV file locally when a `whisper.cpp` model is configured,
/// writes the `inbox_item` through `OpLog::apply`, records device-local `inbox_audio`,
/// and deletes the temporary WAV after transcription unless `retain_audio` is `true`.
pub async fn persist_voice_capture(
    inbox_repo: &InboxRepository,
    audio_repo: &InboxAudioRepository,
    whisper_config: Option<WhisperConfig>,
    wav_path: PathBuf,
    duration_ms: i64,
    retain_audio: bool,
    fallback_label: String,
) -> Result<VoiceCaptureOutcome, String> {
    let inbox_id = new_entity_id();
    let audio_id = new_entity_id();
    let safe_duration = Some(duration_ms.max(0));

    if let Some(cfg) = whisper_config {
        let effective_cfg = cfg.for_audio_duration(duration_ms);
        match transcribe_wav(&effective_cfg, &wav_path).await {
            Ok(out) => {
                inbox_repo
                    .create(inbox_id, out.text.clone(), InboxSource::Voice)
                    .await
                    .map_err(|e| format!("failed to persist voice inbox_item: {e}"))?;

                let path_str = wav_path.to_string_lossy().into_owned();
                audio_repo
                    .insert(audio_id, inbox_id, path_str, safe_duration, retain_audio)
                    .await
                    .map_err(|e| format!("failed to record inbox_audio: {e}"))?;

                if !retain_audio {
                    if let Err(err) = tokio::fs::remove_file(&wav_path).await {
                        tracing::warn!(
                            error = %err,
                            path = %wav_path.display(),
                            "Failed to delete temporary voice WAV after transcription"
                        );
                    }
                    let _ = audio_repo.delete(audio_id).await;
                }

                return Ok(VoiceCaptureOutcome {
                    inbox_id,
                    raw_text: out.text,
                    transcribed: true,
                    audio_retained: retain_audio,
                });
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "Local whisper transcription unavailable or failed; preserving audio locally"
                );
            }
        }
    }

    // No speech model installed or transcription failed: preserve recorded audio and store fallback entry.
    inbox_repo
        .create(inbox_id, fallback_label.clone(), InboxSource::Voice)
        .await
        .map_err(|e| format!("failed to persist fallback voice inbox_item: {e}"))?;
    audio_repo
        .insert(
            audio_id,
            inbox_id,
            wav_path.to_string_lossy().into_owned(),
            safe_duration,
            true,
        )
        .await
        .map_err(|e| format!("failed to preserve fallback inbox_audio: {e}"))?;

    Ok(VoiceCaptureOutcome {
        inbox_id,
        raw_text: fallback_label,
        transcribed: false,
        audio_retained: true,
    })
}

#[cfg(test)]
mod tests {
    use ef_storage::Database;
    use tempfile::TempDir;

    use super::*;

    #[tokio::test]
    async fn voice_capture_degrades_gracefully_with_no_model_and_preserves_audio() {
        let dir = TempDir::new().expect("tempdir");
        let wav_path = dir.path().join("voice-1.wav");
        std::fs::write(&wav_path, b"RIFF0000WAVE").expect("write wav");

        let db = Database::open_in_memory().expect("open in-memory db");
        let inbox_repo = InboxRepository::new(db.clone());
        let audio_repo = InboxAudioRepository::new(db);

        let outcome = persist_voice_capture(
            &inbox_repo,
            &audio_repo,
            None,
            wav_path.clone(),
            2_400,
            false,
            "[voice note saved]".to_string(),
        )
        .await
        .expect("persist degraded voice");

        assert!(!outcome.transcribed);
        assert!(outcome.audio_retained);
        assert_eq!(outcome.raw_text, "[voice note saved]");
        assert!(
            wav_path.is_file(),
            "audio must remain on disk when not transcribed"
        );

        let items = inbox_repo.list_active(None).await.expect("list inbox");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source, InboxSource::Voice);
        let audio_rows = audio_repo
            .list_for_inbox_item(outcome.inbox_id)
            .await
            .expect("list audio");
        assert_eq!(audio_rows.len(), 1);
        assert!(audio_rows[0].retained);
    }

    #[cfg(unix)]
    fn make_mock_whisper_cfg(dir: &Path) -> WhisperConfig {
        use std::os::unix::fs::PermissionsExt as _;
        use std::time::Duration;

        let script = dir.join("whisper-cli");
        let model = dir.join("ggml-phowhisper-medium.bin");
        std::fs::write(&model, b"stub").expect("write model");
        std::fs::write(&script, "#!/bin/sh\nprintf 'Mua sữa và bánh mì\\n'\n")
            .expect("write script");
        let mut perms = std::fs::metadata(&script).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).expect("chmod");

        WhisperConfig {
            executable_path: script,
            model_path: model,
            language: "vi".to_string(),
            threads: 4,
            audio_ctx: None,
            dynamic_audio_ctx: true,
            greedy: true,
            timeout: Duration::from_secs(5),
            memory_hard_limit_mb: 512,
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn voice_capture_transcribes_via_sidecar_and_deletes_temp_wav_when_not_retained() {
        let dir = TempDir::new().expect("tempdir");
        let wav_path = dir.path().join("voice-temp.wav");
        std::fs::write(&wav_path, b"RIFF0000WAVE").expect("write wav");
        let cfg = make_mock_whisper_cfg(dir.path());

        let db = Database::open_in_memory().expect("open in-memory db");
        let inbox_repo = InboxRepository::new(db.clone());
        let audio_repo = InboxAudioRepository::new(db);

        let outcome = persist_voice_capture(
            &inbox_repo,
            &audio_repo,
            Some(cfg),
            wav_path.clone(),
            1_800,
            false,
            "[voice]".to_string(),
        )
        .await
        .expect("persist transcribed voice");

        assert!(outcome.transcribed);
        assert!(!outcome.audio_retained);
        assert_eq!(outcome.raw_text, "Mua sữa và bánh mì");
        assert!(
            !wav_path.exists(),
            "temp WAV must be deleted after transcription by default"
        );
        assert!(
            audio_repo
                .list_for_inbox_item(outcome.inbox_id)
                .await
                .expect("list audio")
                .is_empty()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn voice_capture_retains_temp_wav_and_inbox_audio_row_when_opted_in() {
        let dir = TempDir::new().expect("tempdir");
        let wav_path = dir.path().join("voice-keep.wav");
        std::fs::write(&wav_path, b"RIFF0000WAVE").expect("write wav");
        let cfg = make_mock_whisper_cfg(dir.path());

        let db = Database::open_in_memory().expect("open in-memory db");
        let inbox_repo = InboxRepository::new(db.clone());
        let audio_repo = InboxAudioRepository::new(db);

        let outcome = persist_voice_capture(
            &inbox_repo,
            &audio_repo,
            Some(cfg),
            wav_path.clone(),
            1_800,
            true,
            "[voice]".to_string(),
        )
        .await
        .expect("persist retained voice");

        assert!(outcome.transcribed);
        assert!(outcome.audio_retained);
        assert!(wav_path.is_file());
        let rows = audio_repo
            .list_for_inbox_item(outcome.inbox_id)
            .await
            .expect("list audio");
        assert_eq!(rows.len(), 1);
        assert!(rows[0].retained);
    }
}
