use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ef_core::{CloudAiMode, InboxStatus};
use ef_storage::{InboxRepository, UserProfileRepository};
use tokio::sync::{Notify, mpsc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueDrainOutcome {
    pub parked_for_consent: usize,
}

/// Evaluates `pending` inbox items once without invoking any network or LLM calls in Phase 03.
///
/// When `CloudAiMode::AskEachTime` is active and no local Tier-1 model is available,
/// parks `pending` items into `pending_consent` exclusively via `OpLog::apply` rather than
/// prompting from the background.
pub async fn drain_pending_once(
    inbox_repo: &InboxRepository,
    profile_repo: &UserProfileRepository,
    local_t1_available: bool,
) -> Result<QueueDrainOutcome, String> {
    let profile_record = profile_repo
        .get_or_init()
        .await
        .map_err(|e| e.to_string())?;
    if profile_record.profile.cloud_ai != CloudAiMode::AskEachTime || local_t1_available {
        return Ok(QueueDrainOutcome {
            parked_for_consent: 0,
        });
    }

    let pending_items = inbox_repo
        .list_active(Some(InboxStatus::Pending))
        .await
        .map_err(|e| e.to_string())?;

    let mut parked_for_consent = 0usize;
    for item in pending_items {
        inbox_repo
            .set_status(item.id, InboxStatus::PendingConsent, None)
            .await
            .map_err(|e| e.to_string())?;
        parked_for_consent = parked_for_consent.saturating_add(1);
    }

    Ok(QueueDrainOutcome { parked_for_consent })
}

/// Background worker that drains `pending` inbox items on startup and when notified.
pub struct StructuringQueueWorker {
    notify: Arc<Notify>,
    shutdown: Arc<AtomicBool>,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl StructuringQueueWorker {
    #[must_use]
    pub fn spawn(
        inbox_repo: InboxRepository,
        profile_repo: UserProfileRepository,
        updated_tx: mpsc::Sender<QueueDrainOutcome>,
    ) -> Self {
        let notify = Arc::new(Notify::new());
        let shutdown = Arc::new(AtomicBool::new(false));

        let notify_bg = Arc::clone(&notify);
        let shutdown_bg = Arc::clone(&shutdown);

        let handle = tokio::spawn(async move {
            Self::run_once(&inbox_repo, &profile_repo, &updated_tx).await;

            loop {
                if shutdown_bg.load(Ordering::Acquire) {
                    break;
                }
                notify_bg.notified().await;
                if shutdown_bg.load(Ordering::Acquire) {
                    break;
                }
                Self::run_once(&inbox_repo, &profile_repo, &updated_tx).await;
            }
        });

        Self {
            notify,
            shutdown,
            handle: Some(handle),
        }
    }

    async fn run_once(
        inbox_repo: &InboxRepository,
        profile_repo: &UserProfileRepository,
        updated_tx: &mpsc::Sender<QueueDrainOutcome>,
    ) {
        match drain_pending_once(inbox_repo, profile_repo, false).await {
            Ok(outcome) => {
                if outcome.parked_for_consent > 0 {
                    let _ = updated_tx.send(outcome).await;
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "Background structuring queue drain failed");
            }
        }
    }

    pub fn notify(&self) {
        self.notify.notify_one();
    }

    pub async fn shutdown(mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.notify.notify_one();
        if let Some(handle) = self.handle.take() {
            let _ = handle.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use ef_core::{CloudAiMode, InboxSource, InboxStatus, new_entity_id};
    use ef_oplog::EntityType;
    use ef_storage::{Database, InboxRepository, UserProfileRepository};

    use super::*;

    #[tokio::test]
    async fn ask_each_time_parks_pending_items_for_consent_via_oplog_without_prompting() {
        let db = Database::open_in_memory().expect("open in-memory db");
        let inbox_repo = InboxRepository::new(db.clone());
        let profile_repo = UserProfileRepository::new(db.clone());
        let profile = profile_repo.get_or_init().await.expect("init profile");
        assert_eq!(profile.profile.cloud_ai, CloudAiMode::AskEachTime);

        let id = new_entity_id();
        let verbatim = "Gửi báo cáo thuế cuối tuần".to_string();
        inbox_repo
            .create(id, verbatim.clone(), InboxSource::Hotkey)
            .await
            .expect("create inbox item");

        let outcome = drain_pending_once(&inbox_repo, &profile_repo, false)
            .await
            .expect("drain pending");
        assert_eq!(outcome.parked_for_consent, 1);

        let item = inbox_repo
            .get(id)
            .await
            .expect("get item")
            .expect("item exists");
        assert_eq!(item.status, InboxStatus::PendingConsent);
        assert_eq!(item.raw_text, verbatim);

        let ops = db.list_unsynced_ops().await.expect("list ops");
        assert!(
            ops.iter()
                .any(|op| op.entity_type == EntityType::InboxItem && op.entity_id == id),
            "status transition must go through op_log"
        );
    }

    #[tokio::test]
    async fn cloud_ai_never_leaves_pending_items_local() {
        let db = Database::open_in_memory().expect("open in-memory db");
        let inbox_repo = InboxRepository::new(db.clone());
        let profile_repo = UserProfileRepository::new(db.clone());
        let profile = profile_repo.get_or_init().await.expect("init profile");
        profile_repo
            .set_preference(
                profile.id,
                "cloud_ai",
                serde_json::json!(CloudAiMode::Never),
            )
            .await
            .expect("set cloud_ai never");

        let id = new_entity_id();
        inbox_repo
            .create(id, "Local note only".to_string(), InboxSource::Hotkey)
            .await
            .expect("create inbox item");

        let outcome = drain_pending_once(&inbox_repo, &profile_repo, false)
            .await
            .expect("drain pending");
        assert_eq!(outcome.parked_for_consent, 0);

        let item = inbox_repo
            .get(id)
            .await
            .expect("get item")
            .expect("item exists");
        assert_eq!(item.status, InboxStatus::Pending);
    }
}
