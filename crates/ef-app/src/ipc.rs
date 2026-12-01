use ef_core::{InboxSource, InboxStatus};
use ef_win32::{HotkeyKind, LaunchAtLoginState, ThemeId};
use serde::{Deserialize, Serialize};

use crate::i18n::{I18nStrings, Locale};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItemView {
    pub id: String,
    pub raw_text: String,
    pub source: InboxSource,
    pub status: InboxStatus,
    pub created_at: i64,
    pub deleted_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceRoute {
    Workspace,
    Settings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyConflictNotice {
    pub kind: HotkeyKind,
    pub binding: String,
    pub os_error: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivitySampleSummary {
    pub sampled_at: i64,
    pub process_name: String,
    pub idle_sec: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellStateSnapshot {
    pub route: WorkspaceRoute,
    pub locale: Locale,
    pub theme: ThemeId,
    pub is_packaged: bool,
    pub activity_paused: bool,
    pub session_locked: bool,
    pub launch_at_login: LaunchAtLoginState,
    pub retain_voice_audio: bool,
    pub voice_model_ready: bool,
    pub capture_hotkey: String,
    pub voice_hotkey: String,
    pub nudge_hotkey: String,
    pub hotkey_conflicts: Vec<HotkeyConflictNotice>,
    pub inbox_count: u64,
    pub pending_consent_count: u64,
    pub inbox_items: Vec<InboxItemView>,
    pub deleted_inbox_items: Vec<InboxItemView>,
    pub last_capture_preview: Option<String>,
    pub last_wake_latency_ms: Option<u64>,
    pub recent_samples: Vec<ActivitySampleSummary>,
    pub working_set_mb_tenths: u64,
    pub status_message: Option<String>,
    pub strings: I18nStrings,
}

/// Typed IPC requests sent from `ui/workspace` inside WebView2 to Rust Core (`ef-app`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcRequest {
    GetShellState,
    TriggerCapture,
    TriggerVoiceCapture,
    ShowTestNudge,
    ToggleActivityMonitoring,
    SetLaunchAtLogin { enabled: bool },
    SetRetainVoiceAudio { retain: bool },
    RebindHotkey { kind: HotkeyKind, binding: String },
    SetTheme { theme: ThemeId },
    SetLocale { locale: Locale },
    Navigate { route: WorkspaceRoute },
    DeleteInboxItem { id: String },
    RestoreInboxItem { id: String },
}

/// Typed IPC response pushed to `ui/workspace`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcResponse {
    State { snapshot: Box<ShellStateSnapshot> },
    Error { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_requests_roundtrip_json() {
        let req = IpcRequest::RebindHotkey {
            kind: HotkeyKind::Capture,
            binding: "Ctrl+Alt+Space".to_string(),
        };
        let raw = serde_json::to_string(&req).expect("serialize");
        let parsed: IpcRequest = serde_json::from_str(&raw).expect("deserialize");
        assert_eq!(parsed, req);

        for req in [
            IpcRequest::DeleteInboxItem {
                id: "01950000-0000-7000-8000-000000000001".to_string(),
            },
            IpcRequest::RestoreInboxItem {
                id: "01950000-0000-7000-8000-000000000001".to_string(),
            },
        ] {
            let encoded = serde_json::to_string(&req).expect("serialize inbox ipc");
            let decoded: IpcRequest =
                serde_json::from_str(&encoded).expect("deserialize inbox ipc");
            assert_eq!(decoded, req);
        }
    }
}
