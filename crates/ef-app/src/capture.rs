use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ef_core::{InboxSource, MotionLevel, UserProfile, new_entity_id};
use ef_storage::{InboxAttachmentRepository, InboxRepository};
use ef_win32::{CaptureFeedbackStyle, CapturedImage};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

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
