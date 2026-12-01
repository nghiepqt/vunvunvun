use ef_core::{Affect, InboxItem, InboxStatus, UserProfileRecord};
use ef_sidecar::WhisperConfig;
use ef_storage::{
    ActivitySampleRepository, Database, InboxAttachmentRepository, InboxAudioRepository,
    InboxRepository, UserProfileRepository, current_unix_ms,
};
use ef_win32::{
    ActivityEvent, ActivityMonitor, AppPaths, HotkeyBinding, HotkeyKind, HotkeyRegistrationResult,
    LaunchAtLoginState, NativeShell, SamplingPolicy, ShellCommand, ShellEvent, ThemeId,
    ToastResult, current_foreground_process_name, current_idle_seconds, get_launch_at_login,
    process_diagnostics, set_launch_at_login, show_toast_best_effort,
};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::capture;
use crate::i18n::{I18nCatalog, Locale};
use crate::ipc::{
    ActivitySampleSummary, HotkeyConflictNotice, InboxItemView, IpcRequest, IpcResponse,
    ShellStateSnapshot, WorkspaceRoute,
};
use crate::queue::{QueueDrainOutcome, StructuringQueueWorker};
use crate::workspace_host::{WorkspaceEvent, WorkspaceHost};

pub struct VoiceJobDone {
    pub result: Result<capture::VoiceCaptureOutcome, String>,
}

pub struct ShellController {
    db: Database,
    activity_repo: ActivitySampleRepository,
    inbox_repo: InboxRepository,
    attachment_repo: InboxAttachmentRepository,
    audio_repo: InboxAudioRepository,
    profile_record: UserProfileRecord,
    paths: AppPaths,
    catalog: I18nCatalog,
    shell: NativeShell,
    workspace: WorkspaceHost,
    activity: ActivityMonitor,
    structuring_queue: StructuringQueueWorker,
    voice_done_tx: mpsc::Sender<VoiceJobDone>,
    route: WorkspaceRoute,
    locale: Locale,
    theme: ThemeId,
    activity_paused: bool,
    session_locked: bool,
    launch_at_login: LaunchAtLoginState,
    retain_voice_audio: bool,
    capture_hotkey: HotkeyBinding,
    voice_hotkey: HotkeyBinding,
    nudge_hotkey: HotkeyBinding,
    hotkey_conflicts: Vec<HotkeyConflictNotice>,
    last_capture_preview: Option<String>,
    last_wake_latency_ms: Option<u64>,
    last_foreground_process: String,
    status_message: Option<String>,
    workspace_open: bool,
    spike_w2_probe: bool,
}

impl ShellController {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Database,
        paths: AppPaths,
        catalog: I18nCatalog,
        shell: NativeShell,
        workspace: WorkspaceHost,
        activity: ActivityMonitor,
        voice_done_tx: mpsc::Sender<VoiceJobDone>,
        queue_updated_tx: mpsc::Sender<QueueDrainOutcome>,
        profile_record: UserProfileRecord,
        locale: Locale,
        theme: ThemeId,
        spike_w2_probe: bool,
    ) -> Self {
        let activity_repo = ActivitySampleRepository::new(db.clone());
        let inbox_repo = InboxRepository::new(db.clone());
        let attachment_repo = InboxAttachmentRepository::new(db.clone());
        let audio_repo = InboxAudioRepository::new(db.clone());
        let profile_repo = UserProfileRepository::new(db.clone());
        let structuring_queue = StructuringQueueWorker::spawn(
            inbox_repo.clone(),
            profile_repo.clone(),
            queue_updated_tx,
        );
        let launch_at_login = get_launch_at_login(paths.is_packaged);
        let initial_proc = current_foreground_process_name()
            .map(|(_, _, name)| name)
            .unwrap_or_else(|| "unknown".to_string());

        Self {
            db,
            activity_repo,
            inbox_repo,
            attachment_repo,
            audio_repo,
            profile_record,
            paths,
            catalog,
            shell,
            workspace,
            activity,
            structuring_queue,
            voice_done_tx,
            route: WorkspaceRoute::Workspace,
            locale,
            theme,
            activity_paused: false,
            session_locked: false,
            launch_at_login,
            retain_voice_audio: false,
            capture_hotkey: HotkeyBinding::default_capture(),
            voice_hotkey: HotkeyBinding::default_voice_capture(),
            nudge_hotkey: HotkeyBinding::default_focus_nudge(),
            hotkey_conflicts: Vec::new(),
            last_capture_preview: None,
            last_wake_latency_ms: None,
            last_foreground_process: initial_proc,
            status_message: None,
            workspace_open: false,
            spike_w2_probe,
        }
    }

    #[must_use]
    pub const fn sampling_policy(&self) -> SamplingPolicy {
        SamplingPolicy {
            paused: self.activity_paused,
            session_locked: self.session_locked,
        }
    }

    pub fn open_workspace(&mut self, route: WorkspaceRoute) {
        self.route = route;
        self.workspace_open = true;
        if self.spike_w2_probe {
            let diag = process_diagnostics();
            tracing::info!(
                handles = diag.handle_count,
                working_set_mb = format!("{:.2}", diag.working_set_mb()),
                "Spike W2 probe: before opening ephemeral WebView2"
            );
        }
        self.workspace.open(route);
    }

    pub async fn handle_shell_event(&mut self, ev: ShellEvent) -> bool {
        match ev {
            ShellEvent::WakeupFromSecondInstance | ShellEvent::TrayOpenWorkspace => {
                self.open_workspace(WorkspaceRoute::Workspace);
                self.push_state().await;
            }
            ShellEvent::TrayOpenSettings => {
                self.open_workspace(WorkspaceRoute::Settings);
                self.push_state().await;
            }
            ShellEvent::TrayQuickCapture | ShellEvent::TrayVoiceCapture => {
                self.status_message = None;
            }
            ShellEvent::TrayToggleActivityMonitoring => {
                self.toggle_activity_monitoring();
                self.push_state().await;
            }
            ShellEvent::TrayToggleLaunchAtLogin => {
                let target = !self.launch_at_login.is_enabled();
                self.apply_launch_at_login(target);
                self.push_state().await;
            }
            ShellEvent::TrayExit => {
                return true;
            }
            ShellEvent::HotkeyPressed(kind) => {
                tracing::debug!(?kind, "Global hotkey pressed");
            }
            ShellEvent::HotkeyRegistration { kind, result } => {
                self.handle_hotkey_registration(kind, result);
                self.push_state().await;
            }
            ShellEvent::CaptureShown { wake_latency_ms } => {
                self.last_wake_latency_ms = Some(wake_latency_ms);
                if self.spike_w2_probe {
                    tracing::info!(
                        wake_latency_ms,
                        within_budget = wake_latency_ms < 150,
                        "Spike W2 probe: F1 capture wake latency"
                    );
                }
            }
            ShellEvent::CaptureSubmitted { text } => {
                match capture::persist_text_capture(&self.inbox_repo, text.clone()).await {
                    Ok(inbox_id) => {
                        let preview: String = text.chars().take(120).collect();
                        tracing::info!(
                            %inbox_id,
                            char_len = text.chars().count(),
                            "F1 text capture persisted to inbox via OpLog"
                        );
                        self.last_capture_preview = Some(preview);
                        self.status_message =
                            if self.profile_record.profile.affect == Affect::Minimal {
                                None
                            } else {
                                Some(
                                    self.catalog
                                        .for_locale(self.locale)
                                        .capture
                                        .saved_minimal
                                        .clone(),
                                )
                            };
                        self.structuring_queue.notify();
                    }
                    Err(err) => {
                        tracing::error!(error = %err, "Failed to persist F1 text capture");
                        self.status_message = Some(err);
                    }
                }
                self.push_state().await;
            }
            ShellEvent::CaptureImageSubmitted { caption, images } => {
                match capture::persist_image_capture(
                    &self.inbox_repo,
                    &self.attachment_repo,
                    self.paths.attachments_dir(),
                    caption.clone(),
                    images,
                )
                .await
                {
                    Ok(saved) => {
                        let first_id = saved.first().map(|(id, _)| id.to_string());
                        tracing::info!(
                            count = saved.len(),
                            first_inbox_id = ?first_id,
                            "F1 image capture persisted to inbox via OpLog"
                        );
                        let fallback_label = self
                            .catalog
                            .for_locale(self.locale)
                            .capture
                            .image_saved_minimal
                            .clone();
                        let preview = caption
                            .filter(|c| !c.trim().is_empty())
                            .unwrap_or_else(|| fallback_label.clone());
                        self.last_capture_preview = Some(preview.chars().take(120).collect());
                        self.status_message =
                            if self.profile_record.profile.affect == Affect::Minimal {
                                None
                            } else {
                                Some(fallback_label)
                            };
                        self.structuring_queue.notify();
                    }
                    Err(err) => {
                        tracing::error!(error = %err, "Failed to persist F1 image capture");
                        self.status_message = Some(err);
                    }
                }
                self.push_state().await;
            }
            ShellEvent::CaptureVoiceSubmitted {
                audio_path,
                duration_ms,
            } => {
                let whisper_cfg = self.discover_whisper_config();
                let has_model = whisper_cfg.is_some();
                let inbox_repo = self.inbox_repo.clone();
                let audio_repo = self.audio_repo.clone();
                let retain_audio = self.retain_voice_audio;
                let fallback_label = self
                    .catalog
                    .for_locale(self.locale)
                    .capture
                    .voice_saved_minimal
                    .clone();
                let tx = self.voice_done_tx.clone();

                tokio::spawn(async move {
                    let result = capture::persist_voice_capture(
                        &inbox_repo,
                        &audio_repo,
                        whisper_cfg,
                        audio_path,
                        duration_ms,
                        retain_audio,
                        fallback_label,
                    )
                    .await;
                    let _ = tx.send(VoiceJobDone { result }).await;
                });

                self.status_message =
                    if has_model && self.profile_record.profile.affect != Affect::Minimal {
                        Some(
                            self.catalog
                                .for_locale(self.locale)
                                .capture
                                .voice_transcribing
                                .clone(),
                        )
                    } else {
                        None
                    };
                self.push_state().await;
            }
            ShellEvent::VoiceDegradedToText { reason } => {
                tracing::info!(%reason, "Voice capture degraded silently to text input");
            }
            ShellEvent::CaptureDismissed => {}
            ShellEvent::NudgeShown => {
                if self.spike_w2_probe {
                    tracing::info!(
                        active_process = %self.last_foreground_process,
                        "Spike W2 probe: F7 nudge shown without stealing focus"
                    );
                }
            }
            ShellEvent::NudgeFocusUnlocked => {
                tracing::debug!("F7 nudge focus unlocked via accessibility shortcut");
            }
            ShellEvent::NudgeDismissed { action } => {
                tracing::debug!(%action, "F7 nudge dismissed");
            }
        }
        false
    }

    pub async fn handle_activity_event(&mut self, ev: ActivityEvent) {
        match ev {
            ActivityEvent::ForegroundChanged {
                hwnd_raw,
                pid: _,
                process_name,
                timestamp_ms: _,
            } => {
                let resolved = self
                    .activity
                    .resolve_process_with_uia_fallback(hwnd_raw, process_name)
                    .await;
                self.last_foreground_process = resolved;
            }
            ActivityEvent::SessionLockChanged {
                locked,
                timestamp_ms: _,
            } => {
                self.session_locked = locked;
                tracing::info!(locked, "Session lock state changed");
                self.push_state().await;
            }
        }
    }

    pub async fn handle_workspace_event(&mut self, ev: WorkspaceEvent) {
        match ev {
            WorkspaceEvent::Opened => {
                self.workspace_open = true;
                self.push_state().await;
                if self.spike_w2_probe {
                    let diag = process_diagnostics();
                    tracing::info!(
                        handles = diag.handle_count,
                        working_set_mb = format!("{:.2}", diag.working_set_mb()),
                        "Spike W2 probe: WebView2 opened"
                    );
                }
            }
            WorkspaceEvent::Closed => {
                self.workspace_open = false;
                if self.spike_w2_probe {
                    let diag = process_diagnostics();
                    tracing::info!(
                        handles = diag.handle_count,
                        working_set_mb = format!("{:.2}", diag.working_set_mb()),
                        "Spike W2 probe: WebView2 closed & destroyed"
                    );
                }
            }
            WorkspaceEvent::Ipc(req) => {
                self.handle_ipc_request(req).await;
            }
            WorkspaceEvent::IpcParseError(msg) => {
                self.workspace
                    .push_response(IpcResponse::Error { message: msg });
            }
            WorkspaceEvent::HostError(msg) => {
                tracing::error!(error = %msg, "Workspace host error");
                self.status_message = Some(msg);
            }
        }
    }

    pub async fn handle_ipc_request(&mut self, req: IpcRequest) {
        match req {
            IpcRequest::GetShellState => {
                self.push_state().await;
            }
            IpcRequest::TriggerCapture => {
                let _ = self.shell.send(ShellCommand::ShowCapture);
            }
            IpcRequest::TriggerVoiceCapture => {
                let _ = self.shell.send(ShellCommand::ShowVoiceCapture);
            }
            IpcRequest::ShowTestNudge => {
                let msg = self
                    .catalog
                    .for_locale(self.locale)
                    .nudge
                    .short_break
                    .clone();
                let _ = self
                    .shell
                    .send(ShellCommand::ShowNudge { message: Some(msg) });
            }
            IpcRequest::ToggleActivityMonitoring => {
                self.toggle_activity_monitoring();
                self.push_state().await;
            }
            IpcRequest::SetLaunchAtLogin { enabled } => {
                self.apply_launch_at_login(enabled);
                self.push_state().await;
            }
            IpcRequest::SetRetainVoiceAudio { retain } => {
                self.retain_voice_audio = retain;
                self.push_state().await;
            }
            IpcRequest::RebindHotkey { kind, binding } => match binding.parse::<HotkeyBinding>() {
                Ok(parsed) => {
                    let _ = self.shell.send(ShellCommand::RebindHotkey {
                        kind,
                        binding: parsed,
                    });
                }
                Err(err) => {
                    self.workspace.push_response(IpcResponse::Error {
                        message: err.to_string(),
                    });
                }
            },
            IpcRequest::SetTheme { theme } => {
                self.theme = theme;
                let _ = self.shell.send(ShellCommand::SetTheme(theme));
                self.push_state().await;
            }
            IpcRequest::SetLocale { locale } => {
                self.locale = locale;
                let copy = self.catalog.for_locale(locale).to_shell_copy();
                let _ = self.shell.send(ShellCommand::UpdateCopy(Box::new(copy)));
                self.push_state().await;
            }
            IpcRequest::Navigate { route } => {
                self.route = route;
                self.push_state().await;
            }
            IpcRequest::DeleteInboxItem { id } => {
                if let Some(uuid) = self.parse_inbox_uuid(&id) {
                    match self.inbox_repo.delete(uuid).await {
                        Ok(()) => {
                            self.status_message = Some(
                                self.catalog
                                    .for_locale(self.locale)
                                    .inbox
                                    .deleted_notice
                                    .clone(),
                            );
                            self.push_state().await;
                        }
                        Err(err) => {
                            self.workspace.push_response(IpcResponse::Error {
                                message: err.to_string(),
                            });
                        }
                    }
                }
            }
            IpcRequest::RestoreInboxItem { id } => {
                if let Some(uuid) = self.parse_inbox_uuid(&id) {
                    match self.inbox_repo.restore(uuid).await {
                        Ok(()) => {
                            self.structuring_queue.notify();
                            self.status_message = Some(
                                self.catalog
                                    .for_locale(self.locale)
                                    .inbox
                                    .restored_notice
                                    .clone(),
                            );
                            self.push_state().await;
                        }
                        Err(err) => {
                            self.workspace.push_response(IpcResponse::Error {
                                message: err.to_string(),
                            });
                        }
                    }
                }
            }
        }
    }

    fn parse_inbox_uuid(&self, raw: &str) -> Option<Uuid> {
        match Uuid::parse_str(raw) {
            Ok(uuid) => Some(uuid),
            Err(err) => {
                self.workspace.push_response(IpcResponse::Error {
                    message: format!("invalid inbox item id: {err}"),
                });
                None
            }
        }
    }

    /// Samples foreground activity every 15 seconds into `activity_sample`,
    /// suppressing writes immediately when paused or session-locked (`PHASE-02` §8).
    pub async fn record_activity_tick(&self) {
        if !self.sampling_policy().should_record() {
            return;
        }
        let idle_sec = current_idle_seconds().max(0);
        let now_ms = current_unix_ms();
        let proc_name = self.last_foreground_process.clone();
        if let Err(err) = self
            .activity_repo
            .record(now_ms, proc_name, idle_sec, false)
            .await
        {
            tracing::warn!(error = %err, "Failed to record activity sample");
        }
    }

    pub async fn build_snapshot(&self) -> ShellStateSnapshot {
        let recent_samples = self
            .activity_repo
            .list_recent(5)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|s| ActivitySampleSummary {
                sampled_at: s.sampled_at,
                process_name: s.process_name,
                idle_sec: s.idle_sec,
            })
            .collect();
        let active_items = self.inbox_repo.list_active(None).await.unwrap_or_default();
        let inbox_count = u64::try_from(active_items.len()).unwrap_or(0);
        let pending_consent_count = u64::try_from(
            active_items
                .iter()
                .filter(|item| item.status == InboxStatus::PendingConsent)
                .count(),
        )
        .unwrap_or(0);
        let inbox_items = active_items.into_iter().map(map_inbox_item_view).collect();
        let deleted_inbox_items = self
            .inbox_repo
            .list_deleted(20)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(map_inbox_item_view)
            .collect();
        let voice_model_ready = self.discover_whisper_config().is_some();
        let diag = process_diagnostics();
        let working_set_mb_tenths = (diag.working_set_mb() * 10.0).round().max(0.0) as u64;

        ShellStateSnapshot {
            route: self.route,
            locale: self.locale,
            theme: self.theme,
            is_packaged: self.paths.is_packaged,
            activity_paused: self.activity_paused,
            session_locked: self.session_locked,
            launch_at_login: self.launch_at_login,
            retain_voice_audio: self.retain_voice_audio,
            voice_model_ready,
            capture_hotkey: self.capture_hotkey.to_string(),
            voice_hotkey: self.voice_hotkey.to_string(),
            nudge_hotkey: self.nudge_hotkey.to_string(),
            hotkey_conflicts: self.hotkey_conflicts.clone(),
            inbox_count,
            pending_consent_count,
            inbox_items,
            deleted_inbox_items,
            last_capture_preview: self.last_capture_preview.clone(),
            last_wake_latency_ms: self.last_wake_latency_ms,
            recent_samples,
            working_set_mb_tenths,
            status_message: self.status_message.clone(),
            strings: self.catalog.for_locale(self.locale).clone(),
        }
    }

    pub async fn handle_voice_job_done(&mut self, done: VoiceJobDone) {
        match done.result {
            Ok(outcome) => {
                tracing::info!(
                    inbox_id = %outcome.inbox_id,
                    transcribed = outcome.transcribed,
                    audio_retained = outcome.audio_retained,
                    "F1 voice capture persisted to inbox via OpLog"
                );
                self.last_capture_preview = Some(outcome.raw_text.chars().take(120).collect());
                self.status_message = if self.profile_record.profile.affect == Affect::Minimal {
                    None
                } else if outcome.transcribed {
                    Some(
                        self.catalog
                            .for_locale(self.locale)
                            .capture
                            .voice_saved_minimal
                            .clone(),
                    )
                } else {
                    Some(
                        self.catalog
                            .for_locale(self.locale)
                            .capture
                            .voice_model_missing
                            .clone(),
                    )
                };
                self.structuring_queue.notify();
            }
            Err(err) => {
                tracing::error!(error = %err, "Failed to persist voice capture");
                self.status_message = Some(err);
            }
        }
        self.push_state().await;
    }

    pub async fn handle_queue_updated(&mut self, outcome: QueueDrainOutcome) {
        tracing::debug!(
            parked_for_consent = outcome.parked_for_consent,
            "Background structuring queue updated inbox items"
        );
        self.push_state().await;
    }

    fn discover_whisper_config(&self) -> Option<WhisperConfig> {
        let lang = match self.locale {
            Locale::En => "en",
            Locale::Vi => "vi",
        };
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
        WhisperConfig::discover(&self.paths.models_dir, exe_dir.as_deref(), lang)
    }

    pub async fn shutdown(self) {
        self.workspace.shutdown();
        self.shell.shutdown();
        self.activity.shutdown();
        self.structuring_queue.shutdown().await;
        drop(self.db);
    }

    fn toggle_activity_monitoring(&mut self) {
        self.activity_paused = !self.activity_paused;
        let _ = self
            .shell
            .send(ShellCommand::SetActivityPaused(self.activity_paused));
        tracing::info!(paused = self.activity_paused, "Activity monitoring toggled");
    }

    fn apply_launch_at_login(&mut self, enabled: bool) {
        match set_launch_at_login(self.paths.is_packaged, enabled) {
            Ok(state) => {
                self.launch_at_login = state;
                let _ = self
                    .shell
                    .send(ShellCommand::SetLaunchAtLogin(state.is_enabled()));
            }
            Err(err) => {
                self.status_message = Some(err.to_string());
            }
        }
    }

    fn handle_hotkey_registration(&mut self, kind: HotkeyKind, result: HotkeyRegistrationResult) {
        self.hotkey_conflicts.retain(|c| c.kind != kind);
        match result {
            HotkeyRegistrationResult::Registered(binding) => {
                match kind {
                    HotkeyKind::Capture => self.capture_hotkey = binding,
                    HotkeyKind::VoiceCapture => self.voice_hotkey = binding,
                    HotkeyKind::FocusNudge => self.nudge_hotkey = binding,
                }
                self.status_message = Some(
                    self.catalog
                        .for_locale(self.locale)
                        .hotkey
                        .rebind_success
                        .clone(),
                );
            }
            HotkeyRegistrationResult::Conflict { binding, os_error } => {
                let binding_str = binding.to_string();
                tracing::warn!(
                    ?kind,
                    binding = %binding_str,
                    %os_error,
                    "Global hotkey already owned by another application"
                );
                let strings = self.catalog.for_locale(self.locale);
                let toast_body = strings
                    .toast
                    .hotkey_conflict_body
                    .replace("{binding}", &binding_str);
                let toast_res = show_toast_best_effort(
                    &strings.toast.hotkey_conflict_title,
                    &toast_body,
                    self.paths.is_packaged,
                );
                if let ToastResult::Unavailable(reason) = toast_res {
                    tracing::debug!(%reason, "Toast notification skipped; surfacing in-app banner");
                }
                self.hotkey_conflicts.push(HotkeyConflictNotice {
                    kind,
                    binding: binding_str,
                    os_error,
                });
            }
            HotkeyRegistrationResult::Failed { binding, error } => {
                self.hotkey_conflicts.push(HotkeyConflictNotice {
                    kind,
                    binding: binding.to_string(),
                    os_error: error,
                });
            }
        }
    }

    async fn push_state(&self) {
        if !self.workspace_open {
            return;
        }
        let snapshot = self.build_snapshot().await;
        self.workspace.push_response(IpcResponse::State {
            snapshot: Box::new(snapshot),
        });
    }
}

fn map_inbox_item_view(item: InboxItem) -> InboxItemView {
    InboxItemView {
        id: item.id.to_string(),
        raw_text: item.raw_text,
        source: item.source,
        status: item.status,
        created_at: item.created_at,
        deleted_at: item.sync.deleted_at,
    }
}

#[cfg(test)]
mod tests {
    use ef_core::{InboxSource, MotionLevel, UserProfile};
    use ef_oplog::{EntityType, OpLogError, SyncMutation};
    use ef_win32::{
        ACTIVITY_EVENT_CHANNEL_CAPACITY, CaptureFeedbackStyle, CapturedImage, NativeShellConfig,
        SHELL_EVENT_CHANNEL_CAPACITY, image_capture::encode_png_rgba, resolve_app_paths,
    };
    use tempfile::TempDir;
    use tokio::sync::mpsc;

    use super::*;
    use crate::workspace_host::WORKSPACE_EVENT_CHANNEL_CAPACITY;

    async fn make_test_controller_full(
        temp_root: Option<&std::path::Path>,
    ) -> (ShellController, mpsc::Receiver<VoiceJobDone>) {
        let db = Database::open_in_memory().expect("open in-memory db");
        let profile_record = UserProfileRepository::new(db.clone())
            .get_or_init()
            .await
            .expect("init profile");
        let mut paths = resolve_app_paths();
        if let Some(root) = temp_root {
            paths.local_data_dir = root.to_path_buf();
            paths.attachments_dir = root.join("attachments");
            paths.temp_dir = root.join("temp");
            paths.models_dir = root.join("models");
            paths.logs_dir = root.join("logs");
        }
        let catalog = I18nCatalog::load_embedded().expect("load embedded i18n");
        let copy = catalog.en.to_shell_copy();
        let (shell_tx, _shell_rx) = mpsc::channel(SHELL_EVENT_CHANNEL_CAPACITY);
        let shell = NativeShell::start(
            NativeShellConfig {
                theme: ThemeId::StandardLight,
                copy,
                capture_feedback: CaptureFeedbackStyle::BorderPulse,
                temp_dir: paths.temp_dir.clone(),
                capture_hotkey: HotkeyBinding::default_capture(),
                voice_hotkey: HotkeyBinding::default_voice_capture(),
                nudge_hotkey: HotkeyBinding::default_focus_nudge(),
                activity_paused: false,
                launch_at_login: false,
                wakeup_window_class: "VunTestShell".to_string(),
                wakeup_message_name: "VunTestWakeup".to_string(),
            },
            shell_tx,
        )
        .expect("start shell");
        let (ws_tx, _ws_rx) = mpsc::channel(WORKSPACE_EVENT_CHANNEL_CAPACITY);
        let workspace = WorkspaceHost::new(paths.local_data_dir.join("webview2-test"), ws_tx);
        let (act_tx, _act_rx) = mpsc::channel(ACTIVITY_EVENT_CHANNEL_CAPACITY);
        let activity = ActivityMonitor::start(act_tx).expect("start activity");
        let (voice_done_tx, voice_done_rx) = mpsc::channel(16);
        let (queue_tx, _queue_rx) = mpsc::channel(16);

        let ctrl = ShellController::new(
            db,
            paths,
            catalog,
            shell,
            workspace,
            activity,
            voice_done_tx,
            queue_tx,
            profile_record,
            Locale::En,
            ThemeId::StandardLight,
            false,
        );
        (ctrl, voice_done_rx)
    }

    async fn make_test_controller_with_dir(temp_root: Option<&std::path::Path>) -> ShellController {
        let (ctrl, _voice_rx) = make_test_controller_full(temp_root).await;
        ctrl
    }

    async fn make_test_controller() -> ShellController {
        make_test_controller_with_dir(None).await
    }

    #[tokio::test]
    async fn activity_tick_respects_pause_and_session_lock_and_records_non_negative_idle() {
        let mut ctrl = make_test_controller().await;
        ctrl.handle_activity_event(ActivityEvent::ForegroundChanged {
            hwnd_raw: 0,
            pid: 42,
            process_name: "code.exe".to_string(),
            timestamp_ms: 1000,
        })
        .await;

        ctrl.record_activity_tick().await;
        let first = ctrl.activity_repo.list_recent(10).await.expect("list");
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].process_name, "code.exe");
        assert!(first[0].idle_sec >= 0);
        assert!(!first[0].session_locked);

        // Pause from tray halts sampling immediately.
        ctrl.handle_shell_event(ShellEvent::TrayToggleActivityMonitoring)
            .await;
        ctrl.record_activity_tick().await;
        assert_eq!(
            ctrl.activity_repo
                .list_recent(10)
                .await
                .expect("list")
                .len(),
            1
        );

        // Resume, then lock session -> still suppressed while locked.
        ctrl.handle_shell_event(ShellEvent::TrayToggleActivityMonitoring)
            .await;
        ctrl.handle_activity_event(ActivityEvent::SessionLockChanged {
            locked: true,
            timestamp_ms: 2000,
        })
        .await;
        ctrl.record_activity_tick().await;
        assert_eq!(
            ctrl.activity_repo
                .list_recent(10)
                .await
                .expect("list")
                .len(),
            1
        );

        ctrl.shutdown().await;
    }

    #[tokio::test]
    async fn hotkey_conflict_surfaces_in_state_snapshot_without_failing_silently() {
        let mut ctrl = make_test_controller().await;
        ctrl.handle_shell_event(ShellEvent::HotkeyRegistration {
            kind: HotkeyKind::Capture,
            result: HotkeyRegistrationResult::Conflict {
                binding: HotkeyBinding::default_capture(),
                os_error: "0x80070581".to_string(),
            },
        })
        .await;

        let snap = ctrl.build_snapshot().await;
        assert_eq!(snap.hotkey_conflicts.len(), 1);
        assert_eq!(snap.hotkey_conflicts[0].binding, "Ctrl+Shift+Space");

        ctrl.handle_shell_event(ShellEvent::CaptureSubmitted {
            text: "buy milk".to_string(),
        })
        .await;
        let snap2 = ctrl.build_snapshot().await;
        assert_eq!(snap2.inbox_count, 1);
        assert_eq!(snap2.last_capture_preview.as_deref(), Some("buy milk"));

        ctrl.shutdown().await;
    }

    #[tokio::test]
    async fn text_capture_persists_via_oplog_and_enforces_raw_text_immutability() {
        let mut ctrl = make_test_controller().await;
        let verbatim = "  Gọi nha sĩ lúc 3h chiều\nnhớ mang sổ  ".to_string();

        ctrl.handle_shell_event(ShellEvent::CaptureSubmitted {
            text: verbatim.clone(),
        })
        .await;

        let items = ctrl
            .inbox_repo
            .list_active(None)
            .await
            .expect("list active inbox");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].raw_text, verbatim);
        assert_eq!(items[0].source, InboxSource::Hotkey);

        let unsynced = ctrl.db.list_unsynced_ops().await.expect("list ops");
        assert!(
            unsynced
                .iter()
                .any(|op| op.entity_type == EntityType::InboxItem && op.entity_id == items[0].id),
            "inbox write must be recorded in op_log"
        );

        let mutate_err = ctrl
            .db
            .apply_sync(SyncMutation::SetField {
                entity_type: EntityType::InboxItem,
                entity_id: items[0].id,
                field: "raw_text".to_string(),
                value_json: serde_json::json!("tampered"),
            })
            .await
            .expect_err("raw_text must remain immutable");
        assert!(matches!(
            mutate_err,
            ef_storage::StorageError::OpLog(OpLogError::ImmutableRawText)
        ));

        ctrl.shutdown().await;
    }

    #[tokio::test]
    async fn image_capture_saves_to_attachments_dir_and_creates_image_inbox_item_offline() {
        let dir = TempDir::new().expect("tempdir");
        let mut ctrl = make_test_controller_with_dir(Some(dir.path())).await;
        let png_bytes = encode_png_rgba(1, 1, &[255, 0, 0, 255]).expect("encode png");

        ctrl.handle_shell_event(ShellEvent::CaptureImageSubmitted {
            caption: None,
            images: vec![CapturedImage {
                bytes: png_bytes.clone(),
                mime_type: "image/png".to_string(),
                extension: "png".to_string(),
                original_name: Some("whiteboard.png".to_string()),
            }],
        })
        .await;

        let items = ctrl
            .inbox_repo
            .list_active(None)
            .await
            .expect("list inbox items");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source, InboxSource::Image);
        assert_eq!(items[0].raw_text, "[image: whiteboard.png]");

        let attachments = ctrl
            .attachment_repo
            .list_for_inbox_item(items[0].id)
            .await
            .expect("list attachments");
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].mime_type, "image/png");
        assert_eq!(
            attachments[0].byte_size,
            i64::try_from(png_bytes.len()).expect("len fits i64")
        );

        let saved_path = std::path::Path::new(&attachments[0].file_path);
        assert!(saved_path.starts_with(ctrl.paths.attachments_dir()));
        assert_eq!(
            std::fs::read(saved_path).expect("read saved attachment"),
            png_bytes
        );

        let unsynced = ctrl.db.list_unsynced_ops().await.expect("list ops");
        assert!(
            unsynced
                .iter()
                .any(|op| op.entity_type == EntityType::InboxItem && op.entity_id == items[0].id),
            "image inbox item must go through OpLog"
        );

        ctrl.shutdown().await;
    }

    #[test]
    fn capture_feedback_honors_user_profile_and_os_reduced_motion() {
        let mut profile = UserProfile::default();
        assert_eq!(
            capture::resolve_capture_feedback(&profile, false),
            CaptureFeedbackStyle::BorderPulse
        );
        assert_eq!(
            capture::resolve_capture_feedback(&profile, true),
            CaptureFeedbackStyle::Instant
        );
        profile.motion = MotionLevel::None;
        assert_eq!(
            capture::resolve_capture_feedback(&profile, false),
            CaptureFeedbackStyle::Instant
        );
    }

    #[tokio::test]
    async fn workspace_ipc_events_update_theme_locale_and_close_cleanly() {
        let mut ctrl = make_test_controller().await;
        ctrl.handle_workspace_event(WorkspaceEvent::Opened).await;
        ctrl.handle_workspace_event(WorkspaceEvent::Ipc(IpcRequest::SetTheme {
            theme: ThemeId::MutedDark,
        }))
        .await;
        ctrl.handle_workspace_event(WorkspaceEvent::Ipc(IpcRequest::SetLocale {
            locale: Locale::Vi,
        }))
        .await;
        ctrl.handle_workspace_event(WorkspaceEvent::IpcParseError("bad json".to_string()))
            .await;
        ctrl.handle_workspace_event(WorkspaceEvent::HostError("transient".to_string()))
            .await;
        ctrl.handle_workspace_event(WorkspaceEvent::Closed).await;

        let snap = ctrl.build_snapshot().await;
        assert_eq!(snap.theme, ThemeId::MutedDark);
        assert_eq!(snap.locale, Locale::Vi);
        assert_eq!(snap.status_message.as_deref(), Some("transient"));

        ctrl.shutdown().await;
    }

    #[tokio::test]
    async fn voice_degraded_to_text_event_does_not_raise_error_status() {
        let (mut ctrl, _voice_rx) = make_test_controller_full(None).await;
        ctrl.handle_shell_event(ShellEvent::VoiceDegradedToText {
            reason: "microphone permission denied".to_string(),
        })
        .await;
        let snap = ctrl.build_snapshot().await;
        assert_eq!(snap.status_message, None);
        ctrl.shutdown().await;
    }

    #[tokio::test]
    async fn voice_capture_submitted_persists_offline_and_updates_inbox_count() {
        let dir = TempDir::new().expect("tempdir");
        let (mut ctrl, mut voice_rx) = make_test_controller_full(Some(dir.path())).await;
        let wav_path = dir.path().join("temp").join("voice-1.wav");
        std::fs::create_dir_all(wav_path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&wav_path, b"RIFF0000WAVE").expect("write wav");

        ctrl.handle_shell_event(ShellEvent::CaptureVoiceSubmitted {
            audio_path: wav_path.clone(),
            duration_ms: 1_500,
        })
        .await;

        let done = tokio::time::timeout(std::time::Duration::from_secs(5), voice_rx.recv())
            .await
            .expect("voice job timeout")
            .expect("voice job channel open");
        ctrl.handle_voice_job_done(done).await;

        let snap = ctrl.build_snapshot().await;
        assert_eq!(snap.inbox_count, 1);
        assert!(wav_path.is_file());
        ctrl.shutdown().await;
    }

    #[tokio::test]
    async fn delete_and_restore_inbox_item_ipc_roundtrip_via_oplog() {
        let mut ctrl = make_test_controller().await;
        ctrl.handle_shell_event(ShellEvent::CaptureSubmitted {
            text: "First thought".to_string(),
        })
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        ctrl.handle_shell_event(ShellEvent::CaptureSubmitted {
            text: "Second thought".to_string(),
        })
        .await;

        let snap_initial = ctrl.build_snapshot().await;
        assert_eq!(snap_initial.inbox_count, 2);
        assert_eq!(snap_initial.inbox_items.len(), 2);
        assert_eq!(snap_initial.inbox_items[0].raw_text, "Second thought");
        assert_eq!(snap_initial.inbox_items[1].raw_text, "First thought");
        assert!(snap_initial.deleted_inbox_items.is_empty());

        let second_id = snap_initial.inbox_items[0].id.clone();
        ctrl.handle_ipc_request(IpcRequest::DeleteInboxItem {
            id: second_id.clone(),
        })
        .await;

        let snap_deleted = ctrl.build_snapshot().await;
        assert_eq!(snap_deleted.inbox_count, 1);
        assert_eq!(snap_deleted.inbox_items[0].raw_text, "First thought");
        assert_eq!(snap_deleted.deleted_inbox_items.len(), 1);
        assert_eq!(snap_deleted.deleted_inbox_items[0].id, second_id);
        assert!(snap_deleted.deleted_inbox_items[0].deleted_at.is_some());

        ctrl.handle_ipc_request(IpcRequest::RestoreInboxItem {
            id: second_id.clone(),
        })
        .await;

        let snap_restored = ctrl.build_snapshot().await;
        assert_eq!(snap_restored.inbox_count, 2);
        assert_eq!(snap_restored.inbox_items[0].raw_text, "Second thought");
        assert!(snap_restored.deleted_inbox_items.is_empty());

        let uuid = Uuid::parse_str(&second_id).expect("valid uuid");
        let ops = ctrl.db.list_unsynced_ops().await.expect("list ops");
        assert!(
            ops.iter().filter(|op| op.entity_id == uuid).count() >= 3,
            "create, delete, and restore must all record into op_log"
        );

        ctrl.shutdown().await;
    }
}
