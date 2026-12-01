(() => {
  let consentBannerDismissed = false;
  let lastConsentCount = 0;
  let autoOpenDeletedOnce = false;

  function sendIpc(payload) {
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify(payload));
    }
  }

  function el(id) {
    return document.getElementById(id);
  }

  function sourceLabel(inboxCopy, source) {
    switch (source) {
      case "voice":
        return inboxCopy.source_voice;
      case "image":
        return inboxCopy.source_image;
      case "mobile":
        return inboxCopy.source_mobile;
      case "import":
        return inboxCopy.source_import;
      case "hotkey":
      default:
        return inboxCopy.source_hotkey;
    }
  }

  function statusLabel(inboxCopy, status) {
    switch (status) {
      case "pending_consent":
        return inboxCopy.status_pending_consent;
      case "structured":
        return inboxCopy.status_structured;
      case "discarded":
        return inboxCopy.status_discarded;
      case "pending":
      default:
        return inboxCopy.status_pending;
    }
  }

  function formatTimestamp(ms, locale) {
    if (typeof ms !== "number" || !Number.isFinite(ms)) {
      return "";
    }
    try {
      const tag = locale === "vi" ? "vi-VN" : "en-US";
      return new Date(ms).toLocaleString(tag, {
        dateStyle: "short",
        timeStyle: "short",
      });
    } catch (_err) {
      return new Date(ms).toISOString();
    }
  }

  function createInboxRow(item, inboxCopy, locale, isDeleted) {
    const li = document.createElement("li");
    li.className = isDeleted ? "inbox-item inbox-item-deleted" : "inbox-item";

    const main = document.createElement("div");
    main.className = "inbox-item-main";

    const body = document.createElement("p");
    body.className = "inbox-item-text";
    body.textContent = item.raw_text;
    main.appendChild(body);

    const meta = document.createElement("div");
    meta.className = "inbox-item-meta";

    const tsMs = isDeleted && item.deleted_at ? item.deleted_at : item.created_at;
    const timeEl = document.createElement("time");
    timeEl.className = "muted-text";
    if (typeof tsMs === "number" && Number.isFinite(tsMs)) {
      timeEl.dateTime = new Date(tsMs).toISOString();
      timeEl.textContent = formatTimestamp(tsMs, locale);
    }
    meta.appendChild(timeEl);

    const srcBadge = document.createElement("span");
    srcBadge.className = "inbox-badge";
    srcBadge.textContent = sourceLabel(inboxCopy, item.source);
    meta.appendChild(srcBadge);

    if (!isDeleted) {
      const statusBadge = document.createElement("span");
      statusBadge.className = "inbox-badge";
      statusBadge.textContent = statusLabel(inboxCopy, item.status);
      meta.appendChild(statusBadge);
    }

    main.appendChild(meta);
    li.appendChild(main);

    const actionBtn = document.createElement("button");
    actionBtn.type = "button";
    actionBtn.className = "btn btn-secondary btn-compact";
    const preview = (item.raw_text || "").trim().slice(0, 40);
    if (isDeleted) {
      actionBtn.textContent = inboxCopy.restore_action;
      actionBtn.setAttribute(
        "aria-label",
        preview ? `${inboxCopy.restore_action}: ${preview}` : inboxCopy.restore_action
      );
      actionBtn.addEventListener("click", () => {
        sendIpc({ type: "restore_inbox_item", id: item.id });
      });
    } else {
      actionBtn.textContent = inboxCopy.delete_action;
      actionBtn.setAttribute(
        "aria-label",
        preview ? `${inboxCopy.delete_action}: ${preview}` : inboxCopy.delete_action
      );
      actionBtn.addEventListener("click", () => {
        autoOpenDeletedOnce = true;
        sendIpc({ type: "delete_inbox_item", id: item.id });
      });
    }
    li.appendChild(actionBtn);

    return li;
  }

  function renderInbox(snapshot) {
    const s = snapshot.strings;
    const inboxCopy = s.inbox;
    const items = Array.isArray(snapshot.inbox_items) ? snapshot.inbox_items : [];
    const deletedItems = Array.isArray(snapshot.deleted_inbox_items)
      ? snapshot.deleted_inbox_items
      : [];
    const consentCount = Number(snapshot.pending_consent_count || 0);

    el("inbox-count-badge").textContent = inboxCopy.count_label.replace(
      "{count}",
      String(snapshot.inbox_count)
    );

    if (consentCount > lastConsentCount) {
      consentBannerDismissed = false;
    }
    lastConsentCount = consentCount;

    const consentBanner = el("inbox-consent-banner");
    if (consentCount > 0 && !consentBannerDismissed) {
      el("inbox-consent-text").textContent = inboxCopy.pending_consent_banner.replace(
        "{count}",
        String(consentCount)
      );
      el("btn-dismiss-consent-banner").textContent = inboxCopy.dismiss_consent_banner;
      consentBanner.hidden = false;
    } else {
      consentBanner.hidden = true;
    }

    const emptyNote = el("inbox-empty-note");
    const listEl = el("inbox-list");
    listEl.innerHTML = "";
    if (items.length === 0) {
      emptyNote.textContent = inboxCopy.empty;
      emptyNote.hidden = false;
    } else {
      emptyNote.hidden = true;
      for (const item of items) {
        listEl.appendChild(createInboxRow(item, inboxCopy, snapshot.locale, false));
      }
    }

    const deletedSection = el("inbox-deleted-section");
    const deletedListEl = el("inbox-deleted-list");
    deletedListEl.innerHTML = "";
    el("inbox-deleted-heading").textContent = `${inboxCopy.deleted_heading} (${deletedItems.length})`;
    if (deletedItems.length > 0) {
      for (const item of deletedItems) {
        deletedListEl.appendChild(createInboxRow(item, inboxCopy, snapshot.locale, true));
      }
      deletedSection.hidden = false;
      if (autoOpenDeletedOnce) {
        deletedSection.open = true;
        autoOpenDeletedOnce = false;
      }
    } else {
      deletedSection.open = false;
      deletedSection.hidden = true;
      autoOpenDeletedOnce = false;
    }
  }

  function renderState(snapshot) {
    if (!snapshot || !snapshot.strings) {
      return;
    }

    const s = snapshot.strings;
    document.documentElement.lang = snapshot.locale === "vi" ? "vi" : "en";
    document.body.setAttribute("data-theme", snapshot.theme);

    el("app-title").textContent = s.app.name;
    el("app-greeting").textContent = s.workspace.greeting;
    el("status-line").textContent = s.workspace.greeting;
    el("btn-quick-capture").textContent = s.workspace.trigger_capture;
    el("btn-voice-capture").textContent = s.workspace.trigger_voice_capture;
    el("btn-test-nudge").textContent = s.workspace.test_nudge;

    el("heading-now").textContent = s.workspace.blocks.now;
    el("heading-today").textContent = s.workspace.blocks.today;
    el("heading-inbox").textContent = s.workspace.blocks.inbox;
    el("heading-parked").textContent = s.workspace.blocks.parked;

    el("degraded-note").textContent = s.workspace.degraded_local_only;
    el("disclaimer-note").textContent = s.workspace.disclaimer;

    const wakeText =
      snapshot.last_wake_latency_ms !== null && snapshot.last_wake_latency_ms !== undefined
        ? ` (${snapshot.last_wake_latency_ms} ms)`
        : "";
    el("capture-summary").textContent =
      snapshot.last_capture_preview
        ? `${s.capture.saved_minimal} #${snapshot.inbox_count}${wakeText}: ${snapshot.last_capture_preview}`
        : `${snapshot.inbox_count}${wakeText}`;
    renderInbox(snapshot);

    const banner = el("hotkey-conflict-banner");
    if (snapshot.hotkey_conflicts && snapshot.hotkey_conflicts.length > 0) {
      const messages = snapshot.hotkey_conflicts.map((c) =>
        s.hotkey.conflict_banner.replace("{binding}", c.binding)
      );
      banner.textContent = messages.join(" ");
      banner.hidden = false;
    } else {
      banner.textContent = "";
      banner.hidden = true;
    }

    const statusBanner = el("status-announcement");
    if (snapshot.status_message) {
      statusBanner.textContent = snapshot.status_message;
      statusBanner.hidden = false;
    } else {
      statusBanner.textContent = "";
      statusBanner.hidden = true;
    }

    el("heading-settings").textContent = s.workspace.settings_title;

    let activityMsg = s.workspace.activity_status_running;
    if (snapshot.session_locked) {
      activityMsg = s.workspace.activity_status_locked;
    } else if (snapshot.activity_paused) {
      activityMsg = s.workspace.activity_status_paused;
    }
    el("activity-status-text").textContent = activityMsg;

    el("btn-toggle-activity").textContent = snapshot.activity_paused
      ? s.tray.resume_activity
      : s.tray.pause_activity;

    el("recent-activity-label").textContent = `${s.workspace.recent_activity_label}: ${snapshot.recent_samples.length}`;
    const list = el("recent-activity-list");
    list.innerHTML = "";
    for (const sample of snapshot.recent_samples) {
      const li = document.createElement("li");
      li.textContent = `${sample.process_name} (idle ${sample.idle_sec}s)`;
      list.appendChild(li);
    }

    const chkStartup = el("chk-launch-at-login");
    chkStartup.checked = snapshot.launch_at_login === "enabled";
    el("label-launch-at-login").textContent = s.workspace.launch_at_login_label;
    el("note-launch-at-login").textContent = s.workspace.launch_at_login_note;

    const chkRetainVoice = el("chk-retain-voice-audio");
    chkRetainVoice.checked = Boolean(snapshot.retain_voice_audio);
    el("label-retain-voice-audio").textContent = s.workspace.retain_voice_audio_label;
    el("note-retain-voice-audio").textContent = s.workspace.retain_voice_audio_note;
    el("voice-model-status").textContent = snapshot.voice_model_ready
      ? s.workspace.voice_model_ready
      : s.workspace.voice_model_missing;

    el("label-theme").textContent = s.workspace.theme_label;
    el("select-theme").value = snapshot.theme;

    el("label-locale").textContent = s.workspace.locale_label;
    el("select-locale").value = snapshot.locale;

    el("label-capture-hotkey").textContent = s.hotkey.capture_label;
    el("input-capture-hotkey").value = snapshot.capture_hotkey;
    el("btn-rebind-capture").textContent = s.hotkey.rebind_action;

    el("label-voice-hotkey").textContent = s.hotkey.voice_label;
    el("input-voice-hotkey").value = snapshot.voice_hotkey;
    el("btn-rebind-voice").textContent = s.hotkey.rebind_action;

    el("label-nudge-hotkey").textContent = s.hotkey.nudge_label;
    el("input-nudge-hotkey").value = snapshot.nudge_hotkey;
    el("btn-rebind-nudge").textContent = s.hotkey.rebind_action;

    el("note-countdowns").textContent = s.settings.countdowns_note;

    if (snapshot.route === "settings") {
      el("settings-panel").scrollIntoView({ behavior: "auto" });
    }
  }

  window.__vunOnIpcMessage = function (message) {
    if (!message) {
      return;
    }
    if (message.type === "state" && message.snapshot) {
      renderState(message.snapshot);
    } else if (message.type === "error" && message.message) {
      const statusBanner = el("status-announcement");
      statusBanner.textContent = message.message;
      statusBanner.hidden = false;
    }
  };

  document.addEventListener("DOMContentLoaded", () => {
    el("btn-quick-capture").addEventListener("click", () => {
      sendIpc({ type: "trigger_capture" });
    });

    el("btn-voice-capture").addEventListener("click", () => {
      sendIpc({ type: "trigger_voice_capture" });
    });

    el("btn-test-nudge").addEventListener("click", () => {
      sendIpc({ type: "show_test_nudge" });
    });

    el("btn-toggle-activity").addEventListener("click", () => {
      sendIpc({ type: "toggle_activity_monitoring" });
    });

    el("btn-dismiss-consent-banner").addEventListener("click", () => {
      consentBannerDismissed = true;
      el("inbox-consent-banner").hidden = true;
    });

    el("chk-launch-at-login").addEventListener("change", (ev) => {
      sendIpc({
        type: "set_launch_at_login",
        enabled: Boolean(ev.target.checked),
      });
    });

    el("chk-retain-voice-audio").addEventListener("change", (ev) => {
      sendIpc({
        type: "set_retain_voice_audio",
        retain: Boolean(ev.target.checked),
      });
    });

    el("select-theme").addEventListener("change", (ev) => {
      sendIpc({ type: "set_theme", theme: ev.target.value });
    });

    el("select-locale").addEventListener("change", (ev) => {
      sendIpc({ type: "set_locale", locale: ev.target.value });
    });

    el("form-capture-hotkey").addEventListener("submit", (ev) => {
      ev.preventDefault();
      sendIpc({
        type: "rebind_hotkey",
        kind: "capture",
        binding: el("input-capture-hotkey").value,
      });
    });

    el("form-voice-hotkey").addEventListener("submit", (ev) => {
      ev.preventDefault();
      sendIpc({
        type: "rebind_hotkey",
        kind: "voice_capture",
        binding: el("input-voice-hotkey").value,
      });
    });

    el("form-nudge-hotkey").addEventListener("submit", (ev) => {
      ev.preventDefault();
      sendIpc({
        type: "rebind_hotkey",
        kind: "focus_nudge",
        binding: el("input-nudge-hotkey").value,
      });
    });

    sendIpc({ type: "get_shell_state" });
  });
})();
