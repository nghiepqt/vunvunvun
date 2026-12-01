use std::path::PathBuf;
use std::thread::JoinHandle;

use tokio::sync::mpsc;

use crate::Win32Error;
use crate::hotkey::{HotkeyBinding, HotkeyKind, HotkeyRegistrationResult};
use crate::image_capture::CapturedImage;
use crate::palette::ThemeId;
use crate::tray::ShellCopy;

pub const SHELL_EVENT_CHANNEL_CAPACITY: usize = 128;

/// Visual confirmation feedback style for F1 capture (`UserProfile.affect` + OS reduced-motion).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureFeedbackStyle {
    BorderPulse,
    Instant,
}

/// Commands sent from the `ef-app` Tokio coordinator to the dedicated `ef-win32-shell` thread.
#[derive(Debug, Clone)]
pub enum ShellCommand {
    ShowCapture,
    ShowVoiceCapture,
    ShowNudge {
        message: Option<String>,
    },
    UnlockNudgeFocus,
    SetActivityPaused(bool),
    SetLaunchAtLogin(bool),
    SetTheme(ThemeId),
    SetCaptureFeedback(CaptureFeedbackStyle),
    UpdateCopy(Box<ShellCopy>),
    RebindHotkey {
        kind: HotkeyKind,
        binding: HotkeyBinding,
    },
    Shutdown,
}

/// Events emitted from `ef-win32-shell` (tray, hotkeys, native overlays, wakeup signal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    WakeupFromSecondInstance,
    TrayOpenWorkspace,
    TrayOpenSettings,
    TrayQuickCapture,
    TrayVoiceCapture,
    TrayToggleActivityMonitoring,
    TrayToggleLaunchAtLogin,
    TrayExit,
    HotkeyPressed(HotkeyKind),
    HotkeyRegistration {
        kind: HotkeyKind,
        result: HotkeyRegistrationResult,
    },
    CaptureShown {
        wake_latency_ms: u64,
    },
    CaptureSubmitted {
        text: String,
    },
    CaptureImageSubmitted {
        caption: Option<String>,
        images: Vec<CapturedImage>,
    },
    CaptureVoiceSubmitted {
        audio_path: PathBuf,
        duration_ms: i64,
    },
    VoiceDegradedToText {
        reason: String,
    },
    CaptureDismissed,
    NudgeShown,
    NudgeFocusUnlocked,
    NudgeDismissed {
        action: String,
    },
}

/// Configuration for starting the resident Win32 shell thread.
#[derive(Debug, Clone)]
pub struct NativeShellConfig {
    pub theme: ThemeId,
    pub copy: ShellCopy,
    pub capture_feedback: CaptureFeedbackStyle,
    pub temp_dir: PathBuf,
    pub capture_hotkey: HotkeyBinding,
    pub voice_hotkey: HotkeyBinding,
    pub nudge_hotkey: HotkeyBinding,
    pub activity_paused: bool,
    pub launch_at_login: bool,
    pub wakeup_window_class: String,
    pub wakeup_message_name: String,
}

/// Handle to the resident Win32 shell thread (`tray` + `hotkeys` + pre-created F1/F7 overlays).
pub struct NativeShell {
    #[cfg(windows)]
    cmd_tx: std::sync::mpsc::Sender<ShellCommand>,
    #[cfg(windows)]
    hwnd_raw: isize,
    #[cfg(not(windows))]
    stub_tx: mpsc::Sender<ShellEvent>,
    thread: Option<JoinHandle<()>>,
}

impl NativeShell {
    pub fn start(
        config: NativeShellConfig,
        event_tx: mpsc::Sender<ShellEvent>,
    ) -> Result<Self, Win32Error> {
        #[cfg(windows)]
        {
            windows_impl::start(config, event_tx)
        }
        #[cfg(not(windows))]
        {
            let _ = config;
            Ok(Self {
                stub_tx: event_tx,
                thread: None,
            })
        }
    }

    pub fn send(&self, cmd: ShellCommand) -> Result<(), Win32Error> {
        #[cfg(windows)]
        {
            self.cmd_tx
                .send(cmd)
                .map_err(|_| Win32Error::ChannelClosed)?;
            windows_impl::wake_pump(self.hwnd_raw);
            Ok(())
        }
        #[cfg(not(windows))]
        {
            match cmd {
                ShellCommand::ShowCapture => {
                    let _ = self
                        .stub_tx
                        .try_send(ShellEvent::CaptureShown { wake_latency_ms: 0 });
                }
                ShellCommand::ShowVoiceCapture => {
                    let _ = self
                        .stub_tx
                        .try_send(ShellEvent::CaptureShown { wake_latency_ms: 0 });
                    let _ = self.stub_tx.try_send(ShellEvent::VoiceDegradedToText {
                        reason: "no_microphone".to_string(),
                    });
                }
                ShellCommand::ShowNudge { .. } => {
                    let _ = self.stub_tx.try_send(ShellEvent::NudgeShown);
                }
                ShellCommand::UnlockNudgeFocus => {
                    let _ = self.stub_tx.try_send(ShellEvent::NudgeFocusUnlocked);
                }
                ShellCommand::Shutdown => {
                    let _ = self.stub_tx.try_send(ShellEvent::TrayExit);
                }
                _ => {}
            }
            Ok(())
        }
    }

    pub fn shutdown(mut self) {
        let _ = self.send(ShellCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for NativeShell {
    fn drop(&mut self) {
        if self.thread.is_some() {
            let _ = self.send(ShellCommand::Shutdown);
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;

    use tokio::sync::mpsc;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::NIN_SELECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
        PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, TranslateMessage,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY,
        WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW,
    };
    use windows::core::PCWSTR;

    use super::{NativeShell, NativeShellConfig, ShellCommand, ShellEvent};
    use crate::Win32Error;
    use crate::hotkey::{HotkeyBinding, HotkeyKind, HotkeyRegistrationResult, windows_hotkey};
    use crate::overlays::windows_overlays::OverlayHost;
    use crate::tray::windows_tray::{self, TrayIconHandle, WM_TRAY_CALLBACK};
    use crate::tray::{ShellCopy, menu_ids};

    const WM_SHELL_WAKE: u32 = WM_APP + 20;
    const NIN_KEYSELECT: u32 = 0x0401;

    struct ShellThreadState {
        hwnd: HWND,
        cmd_rx: std::sync::mpsc::Receiver<ShellCommand>,
        event_tx: mpsc::Sender<ShellEvent>,
        copy: ShellCopy,
        activity_paused: bool,
        launch_at_login: bool,
        capture_hotkey: HotkeyBinding,
        voice_hotkey: HotkeyBinding,
        nudge_hotkey: HotkeyBinding,
        tray: Option<TrayIconHandle>,
        overlays: OverlayHost,
        menu_open: bool,
    }

    thread_local! {
        static SHELL_STATE: RefCell<Option<ShellThreadState>> = const { RefCell::new(None) };
        static WAKEUP_MSG: Cell<u32> = const { Cell::new(0) };
        static TASKBAR_CREATED_MSG: Cell<u32> = const { Cell::new(0) };
    }

    struct MenuOpenGuard;

    impl Drop for MenuOpenGuard {
        fn drop(&mut self) {
            SHELL_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.menu_open = false;
                }
            });
        }
    }

    pub(super) fn wake_pump(hwnd_raw: isize) {
        if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            // SAFETY: Waking the `GetMessageW` loop on `VunShellMessageWindow` to drain `cmd_rx`.
            let _ = unsafe { PostMessageW(hwnd, WM_SHELL_WAKE, WPARAM(0), LPARAM(0)) };
        }
    }

    pub(super) fn start(
        config: NativeShellConfig,
        event_tx: mpsc::Sender<ShellEvent>,
    ) -> Result<NativeShell, Win32Error> {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<ShellCommand>();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<isize, Win32Error>>(1);

        let thread = std::thread::Builder::new()
            .name("ef-win32-shell".to_string())
            .spawn(move || {
                run_shell_thread(config, cmd_rx, event_tx, ready_tx);
            })
            .map_err(Win32Error::Io)?;

        let hwnd_raw = ready_rx.recv().map_err(|_| Win32Error::ChannelClosed)??;
        Ok(NativeShell {
            cmd_tx,
            hwnd_raw,
            thread: Some(thread),
        })
    }

    fn drain_commands() {
        let mut commands = Vec::new();
        let mut target_hwnd = HWND::default();
        let mut overlays = None;

        SHELL_STATE.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let Some(state) = borrow.as_mut() else {
                return;
            };
            target_hwnd = state.hwnd;
            overlays = Some(state.overlays);
            while let Ok(cmd) = state.cmd_rx.try_recv() {
                commands.push(cmd);
            }
        });

        let Some(overlays) = overlays else {
            return;
        };
        let mut should_close = false;

        // Process drained commands with zero `SHELL_STATE` borrow held so synchronous
        // Win32 messages (e.g. `WM_ACTIVATEAPP`) cannot panic on re-entrant `borrow_mut()`.
        for cmd in commands {
            match cmd {
                ShellCommand::ShowCapture => overlays.show_capture(),
                ShellCommand::ShowVoiceCapture => overlays.show_capture_voice(),
                ShellCommand::ShowNudge { message } => overlays.show_nudge(message.as_deref()),
                ShellCommand::UnlockNudgeFocus => overlays.unlock_nudge_focus(),
                ShellCommand::SetActivityPaused(paused) => {
                    SHELL_STATE.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            state.activity_paused = paused;
                        }
                    });
                }
                ShellCommand::SetLaunchAtLogin(enabled) => {
                    SHELL_STATE.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            state.launch_at_login = enabled;
                        }
                    });
                }
                ShellCommand::SetTheme(theme) => overlays.apply_theme(theme),
                ShellCommand::SetCaptureFeedback(style) => overlays.set_capture_feedback(style),
                ShellCommand::UpdateCopy(copy) => {
                    let tray_ids = SHELL_STATE.with(|slot| {
                        let mut borrow = slot.borrow_mut();
                        let state = borrow.as_mut()?;
                        state.copy = (*copy).clone();
                        state.tray.as_ref().map(|t| (t.hwnd(), t.icon()))
                    });
                    overlays.update_copy(&copy);
                    if let Some((tray_hwnd, tray_icon)) = tray_ids {
                        windows_tray::update_tooltip_for(tray_hwnd, tray_icon, &copy);
                    }
                }
                ShellCommand::RebindHotkey { kind, binding } => {
                    let rebind_ctx = SHELL_STATE.with(|slot| {
                        let borrow = slot.borrow();
                        let state = borrow.as_ref()?;
                        let prev = match kind {
                            HotkeyKind::Capture => state.capture_hotkey.clone(),
                            HotkeyKind::FocusNudge => state.nudge_hotkey.clone(),
                            HotkeyKind::VoiceCapture => state.voice_hotkey.clone(),
                        };
                        Some((prev, state.event_tx.clone()))
                    });
                    if let Some((prev, event_tx)) = rebind_ctx {
                        windows_hotkey::unregister(target_hwnd, kind);
                        let res = windows_hotkey::register(target_hwnd, kind, &binding);
                        match &res {
                            HotkeyRegistrationResult::Registered(accepted) => {
                                SHELL_STATE.with(|slot| {
                                    if let Some(state) = slot.borrow_mut().as_mut() {
                                        match kind {
                                            HotkeyKind::Capture => {
                                                state.capture_hotkey = accepted.clone();
                                            }
                                            HotkeyKind::FocusNudge => {
                                                state.nudge_hotkey = accepted.clone();
                                            }
                                            HotkeyKind::VoiceCapture => {
                                                state.voice_hotkey = accepted.clone();
                                            }
                                        }
                                    }
                                });
                            }
                            _ => {
                                // Restore previous binding if rebind failed or conflicted.
                                let _ = windows_hotkey::register(target_hwnd, kind, &prev);
                            }
                        }
                        let ev = ShellEvent::HotkeyRegistration { kind, result: res };
                        let _ = event_tx.try_send(ev);
                    }
                }
                ShellCommand::Shutdown => {
                    should_close = true;
                }
            }
        }

        if should_close && !target_hwnd.is_invalid() {
            // SAFETY: Trigger clean shutdown of `VunShellMessageWindow` and overlays.
            let _ = unsafe { PostMessageW(target_hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }

    unsafe extern "system" fn shell_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_SHELL_WAKE {
            drain_commands();
            return LRESULT(0);
        }

        if msg == WM_HOTKEY {
            let id = i32::try_from(wparam.0).unwrap_or(0);
            if let Some(kind) = HotkeyKind::from_win32_id(id) {
                let ctx = SHELL_STATE.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .map(|state| (state.overlays, state.event_tx.clone()))
                });
                if let Some((overlays, event_tx)) = ctx {
                    match kind {
                        HotkeyKind::Capture => overlays.show_capture(),
                        HotkeyKind::FocusNudge => overlays.unlock_nudge_focus(),
                        HotkeyKind::VoiceCapture => overlays.show_capture_voice(),
                    }
                    let _ = event_tx.try_send(ShellEvent::HotkeyPressed(kind));
                }
            }
            return LRESULT(0);
        }

        if msg == WM_TRAY_CALLBACK {
            let event_code = u32::try_from(lparam.0 & 0xFFFF).unwrap_or(0);
            let is_left_click = [NIN_SELECT, NIN_KEYSELECT, WM_LBUTTONUP].contains(&event_code);
            if is_left_click {
                let open_tx = SHELL_STATE.with(|slot| {
                    let borrow = slot.borrow();
                    let state = borrow.as_ref()?;
                    let is_v4 = state.tray.as_ref().is_some_and(TrayIconHandle::version4);
                    let should_open = if is_v4 {
                        event_code == NIN_SELECT || event_code == NIN_KEYSELECT
                    } else {
                        event_code == WM_LBUTTONUP
                    };
                    should_open.then(|| state.event_tx.clone())
                });
                if let Some(tx) = open_tx {
                    let _ = tx.try_send(ShellEvent::TrayOpenWorkspace);
                }
                return LRESULT(0);
            }

            if event_code == WM_CONTEXTMENU || event_code == WM_RBUTTONUP {
                let menu_ctx = SHELL_STATE.with(|slot| {
                    let mut borrow = slot.borrow_mut();
                    let state = borrow.as_mut()?;
                    let tray = state.tray.as_ref()?;
                    let should_open = if tray.version4() {
                        event_code == WM_CONTEXTMENU
                    } else {
                        event_code == WM_RBUTTONUP
                    };
                    if !should_open || state.menu_open {
                        return None;
                    }
                    state.menu_open = true;
                    Some((
                        tray.hwnd(),
                        state.copy.clone(),
                        state.activity_paused,
                        state.launch_at_login,
                        state.capture_hotkey.clone(),
                        state.voice_hotkey.clone(),
                        state.overlays,
                        state.event_tx.clone(),
                    ))
                });
                if let Some((
                    tray_hwnd,
                    copy,
                    activity_paused,
                    launch_at_login,
                    capture_hotkey,
                    voice_hotkey,
                    overlays,
                    tx,
                )) = menu_ctx
                {
                    let _menu_guard = MenuOpenGuard;
                    let chosen = windows_tray::show_context_menu_for(
                        tray_hwnd,
                        &copy,
                        activity_paused,
                        launch_at_login,
                        &capture_hotkey,
                        &voice_hotkey,
                    );
                    drop(_menu_guard);
                    if let Some(cmd_id) = chosen {
                        match cmd_id {
                            menu_ids::OPEN_WORKSPACE => {
                                let _ = tx.try_send(ShellEvent::TrayOpenWorkspace);
                            }
                            menu_ids::QUICK_CAPTURE => {
                                overlays.show_capture();
                                let _ = tx.try_send(ShellEvent::TrayQuickCapture);
                            }
                            menu_ids::QUICK_VOICE_CAPTURE => {
                                overlays.show_capture_voice();
                                let _ = tx.try_send(ShellEvent::TrayVoiceCapture);
                            }
                            menu_ids::TOGGLE_ACTIVITY => {
                                let _ = tx.try_send(ShellEvent::TrayToggleActivityMonitoring);
                            }
                            menu_ids::TOGGLE_LAUNCH_AT_LOGIN => {
                                let _ = tx.try_send(ShellEvent::TrayToggleLaunchAtLogin);
                            }
                            menu_ids::OPEN_SETTINGS => {
                                let _ = tx.try_send(ShellEvent::TrayOpenSettings);
                            }
                            menu_ids::EXIT_APP => {
                                let _ = tx.try_send(ShellEvent::TrayExit);
                            }
                            _ => {}
                        }
                    }
                }
                return LRESULT(0);
            }
            return LRESULT(0);
        }

        let wakeup_msg = WAKEUP_MSG.with(Cell::get);
        if wakeup_msg != 0 && msg == wakeup_msg {
            let tx = SHELL_STATE.with(|slot| slot.borrow().as_ref().map(|s| s.event_tx.clone()));
            if let Some(tx) = tx {
                let _ = tx.try_send(ShellEvent::WakeupFromSecondInstance);
            }
            return LRESULT(0);
        }

        let taskbar_msg = TASKBAR_CREATED_MSG.with(Cell::get);
        if taskbar_msg != 0 && msg == taskbar_msg {
            let tray_ctx = SHELL_STATE.with(|slot| {
                let borrow = slot.borrow();
                let state = borrow.as_ref()?;
                let tray = state.tray.as_ref()?;
                Some((tray.hwnd(), tray.icon(), state.copy.clone()))
            });
            if let Some((tray_hwnd, tray_icon, copy)) = tray_ctx {
                let v4 = windows_tray::add_or_reinstall_for(tray_hwnd, tray_icon, &copy);
                SHELL_STATE.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut()
                        && let Some(tray) = state.tray.as_mut()
                    {
                        tray.set_version4(v4);
                    }
                });
            }
            return LRESULT(0);
        }

        match msg {
            WM_CLOSE => {
                WAKEUP_MSG.with(|c| c.set(0));
                TASKBAR_CREATED_MSG.with(|c| c.set(0));
                let taken = SHELL_STATE.with(|slot| slot.borrow_mut().take());
                if let Some(mut state) = taken {
                    windows_hotkey::unregister(state.hwnd, HotkeyKind::Capture);
                    windows_hotkey::unregister(state.hwnd, HotkeyKind::VoiceCapture);
                    windows_hotkey::unregister(state.hwnd, HotkeyKind::FocusNudge);
                    state.tray.take();
                    state.overlays.destroy();
                }
                // SAFETY: Destroy `VunShellMessageWindow`.
                let _ = unsafe { DestroyWindow(hwnd) };
                LRESULT(0)
            }
            WM_DESTROY => {
                // SAFETY: Terminate `ef-win32-shell` pump loop.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: Default message processing.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn run_shell_thread(
        config: NativeShellConfig,
        cmd_rx: std::sync::mpsc::Receiver<ShellCommand>,
        event_tx: mpsc::Sender<ShellEvent>,
        ready_tx: std::sync::mpsc::SyncSender<Result<isize, Win32Error>>,
    ) {
        // SAFETY: STA COM apartment for Shell_NotifyIconW, RichEdit, and IAccPropServices.
        let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();

        let hmod = match unsafe { GetModuleHandleW(PCWSTR::null()) } {
            Ok(h) => h,
            Err(err) => {
                let _ = ready_tx.send(Err(Win32Error::api("GetModuleHandleW", err.to_string())));
                return;
            }
        };
        let hinstance = HINSTANCE(hmod.0);

        let class_w: Vec<u16> = config
            .wakeup_window_class
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let wc = WNDCLASSEXW {
            cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(80),
            lpfnWndProc: Some(shell_wnd_proc),
            hInstance: hinstance,
            lpszClassName: PCWSTR::from_raw(class_w.as_ptr()),
            ..Default::default()
        };
        // SAFETY: Register top-level hidden shell window class (must be findable via `FindWindowW`).
        let _ = unsafe { RegisterClassExW(&wc) };

        let hwnd = match unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR::from_raw(class_w.as_ptr()),
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                hinstance,
                None,
            )
        } {
            Ok(h) => h,
            Err(err) => {
                let _ = ready_tx.send(Err(Win32Error::api(
                    "CreateWindowExW(Shell)",
                    err.to_string(),
                )));
                if com_ok {
                    unsafe { CoUninitialize() };
                }
                return;
            }
        };

        let overlays = match OverlayHost::create(
            config.theme,
            &config.copy,
            config.capture_feedback,
            config.temp_dir,
            event_tx.clone(),
        ) {
            Ok(o) => o,
            Err(err) => {
                let _ = unsafe { DestroyWindow(hwnd) };
                let _ = ready_tx.send(Err(err));
                if com_ok {
                    unsafe { CoUninitialize() };
                }
                return;
            }
        };

        let tray = TrayIconHandle::install(hwnd, &config.copy);

        let cap_reg = windows_hotkey::register(hwnd, HotkeyKind::Capture, &config.capture_hotkey);
        let _ = event_tx.try_send(ShellEvent::HotkeyRegistration {
            kind: HotkeyKind::Capture,
            result: cap_reg,
        });
        let nudge_reg =
            windows_hotkey::register(hwnd, HotkeyKind::FocusNudge, &config.nudge_hotkey);
        let _ = event_tx.try_send(ShellEvent::HotkeyRegistration {
            kind: HotkeyKind::FocusNudge,
            result: nudge_reg,
        });
        let voice_reg =
            windows_hotkey::register(hwnd, HotkeyKind::VoiceCapture, &config.voice_hotkey);
        let _ = event_tx.try_send(ShellEvent::HotkeyRegistration {
            kind: HotkeyKind::VoiceCapture,
            result: voice_reg,
        });

        let wakeup_w: Vec<u16> = config
            .wakeup_message_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let taskbar_w: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
        // SAFETY: Register global custom window messages.
        let wakeup_msg = unsafe { RegisterWindowMessageW(PCWSTR::from_raw(wakeup_w.as_ptr())) };
        let taskbar_created_msg =
            unsafe { RegisterWindowMessageW(PCWSTR::from_raw(taskbar_w.as_ptr())) };

        WAKEUP_MSG.with(|c| c.set(wakeup_msg));
        TASKBAR_CREATED_MSG.with(|c| c.set(taskbar_created_msg));
        SHELL_STATE.with(|slot| {
            *slot.borrow_mut() = Some(ShellThreadState {
                hwnd,
                cmd_rx,
                event_tx,
                copy: config.copy,
                activity_paused: config.activity_paused,
                launch_at_login: config.launch_at_login,
                capture_hotkey: config.capture_hotkey,
                voice_hotkey: config.voice_hotkey,
                nudge_hotkey: config.nudge_hotkey,
                tray: Some(tray),
                overlays,
                menu_open: false,
            });
        });

        let _ = ready_tx.send(Ok(hwnd.0 as isize));

        let mut msg = MSG::default();
        loop {
            // SAFETY: Synchronous Win32 `GetMessageW` pump for tray, hotkeys, F1 & F7 overlays.
            let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if ret.0 <= 0 {
                break;
            }
            // SAFETY: Standard Win32 message translation and dispatch.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        WAKEUP_MSG.with(|c| c.set(0));
        TASKBAR_CREATED_MSG.with(|c| c.set(0));
        SHELL_STATE.with(|slot| {
            *slot.borrow_mut() = None;
        });
        if com_ok {
            // SAFETY: Balanced `CoUninitialize`.
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::ffi::c_void;

    use tokio::sync::mpsc;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_ACTIVATEAPP, WM_HOTKEY};

    use super::*;

    #[tokio::test]
    async fn shell_handles_hotkey_and_synchronous_activateapp_without_reentrancy_panic() {
        let (tx, mut rx) = mpsc::channel(SHELL_EVENT_CHANNEL_CAPACITY);
        let shell = NativeShell::start(
            NativeShellConfig {
                theme: ThemeId::StandardLight,
                copy: ShellCopy::default(),
                capture_feedback: CaptureFeedbackStyle::BorderPulse,
                temp_dir: std::env::temp_dir(),
                capture_hotkey: HotkeyBinding::default_capture(),
                voice_hotkey: HotkeyBinding::default_voice_capture(),
                nudge_hotkey: HotkeyBinding::default_focus_nudge(),
                activity_paused: false,
                launch_at_login: false,
                wakeup_window_class: "VunTestShellReentrancy".to_string(),
                wakeup_message_name: "VunTestWakeupReentrancy".to_string(),
            },
            tx,
        )
        .expect("start native shell");

        let hwnd = HWND(shell.hwnd_raw as *mut c_void);
        // SAFETY: Dispatching `WM_HOTKEY` and `WM_ACTIVATEAPP` to our owned test shell window.
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_HOTKEY,
                WPARAM(HotkeyKind::Capture.win32_id() as usize),
                LPARAM(0),
            );
            let _ = SendMessageW(hwnd, WM_ACTIVATEAPP, WPARAM(1), LPARAM(0));
        }

        let mut saw_capture_shown = false;
        while let Ok(Some(ev)) =
            tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await
        {
            if matches!(ev, ShellEvent::CaptureShown { .. }) {
                saw_capture_shown = true;
                break;
            }
        }
        assert!(saw_capture_shown, "expected CaptureShown from WM_HOTKEY");

        shell
            .send(ShellCommand::ShowNudge { message: None })
            .expect("show nudge");
        shell
            .send(ShellCommand::UnlockNudgeFocus)
            .expect("unlock nudge");
        shell.shutdown();
    }
}
