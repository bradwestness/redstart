//! Guarded agent computer-use operations and phone-bridge notification helpers for
//! [`crate::vdisplay_manager::VirtualDisplayManager`].

use std::sync::atomic::Ordering;

use redstart_protocol::virtual_display::{
    DisplayControlMode, DisplayInputEvent, DisplayReticle, VirtualDisplaySessionSummary,
    clamp_viewport_dimensions, sanitize_display_title, sanitize_reticle_label,
    validate_sandbox_url,
};
use serde_json::json;

use crate::db_attention::now_epoch_millis;
use crate::vdisplay_backend::{CapturedFrame, PageMeta};
use crate::vdisplay_handback::{PendingTakeover, TakeoverCallbackContext, TakeoverHandbackEvent};
use crate::vdisplay_manager::{DisplayEvent, ManagedDisplayEntry, VirtualDisplayManager};

impl VirtualDisplayManager {
    fn require_agent_mutation(&self, entry: &ManagedDisplayEntry) -> Result<(), String> {
        if !self.computer_use_enabled() {
            return Err(
                "computer use is disabled on this host; start redstart-server with --enable-computer-use (or REDSTART_ENABLE_COMPUTER_USE=true) to allow agent browser control"
                    .to_owned(),
            );
        }
        let mode = entry
            .summary
            .lock()
            .map_err(|_| "summary lock poisoned".to_owned())?
            .control_mode;
        if !mode.allows_agent_mutation() {
            return Err(format!(
                "virtual display is currently in `{}` mode; wait for the human user to hand control back",
                mode.as_str()
            ));
        }
        Ok(())
    }

    /// Agent MCP tool: opens a URL (reusing an existing display or spawning a fresh one).
    pub async fn agent_open_url(
        &self,
        display_id: Option<&str>,
        url: &str,
        width: Option<u16>,
        height: Option<u16>,
    ) -> Result<VirtualDisplaySessionSummary, String> {
        if !self.computer_use_enabled() {
            return Err(
                "computer use is disabled on this host; start redstart-server with --enable-computer-use (or REDSTART_ENABLE_COMPUTER_USE=true)"
                    .to_owned(),
            );
        }
        let safe_url = validate_sandbox_url(url).map_err(|e| e.to_string())?;
        if let Some(id) = display_id {
            let entry = self
                .entry(id)
                .ok_or_else(|| format!("virtual display `{id}` not found"))?;
            let _op = entry.op_lock.lock().await;
            self.require_agent_mutation(&entry)?;
            let meta = entry.handle.navigate(safe_url).await?;
            return Ok(self.apply_meta(&entry, meta));
        }
        self.create_session(
            Some(&safe_url),
            width,
            height,
            DisplayControlMode::AgentAutonomous,
        )
        .await
    }

    /// Agent MCP tool: captures a screenshot (read-only; still requires `--enable-computer-use`).
    pub async fn agent_screenshot(
        &self,
        id: &str,
    ) -> Result<(CapturedFrame, VirtualDisplaySessionSummary), String> {
        if !self.computer_use_enabled() {
            return Err(
                "computer use is disabled on this host; start redstart-server with --enable-computer-use"
                    .to_owned(),
            );
        }
        let entry = self
            .entry(id)
            .ok_or_else(|| format!("virtual display `{id}` not found"))?;
        let frame = entry.handle.screenshot().await?;
        let meta = entry.handle.current_meta().await;
        let summary = self.apply_meta(&entry, meta);
        Ok((frame, summary))
    }

    /// Agent MCP tool: dispatches a guarded input action and broadcasts an animated reticle.
    pub async fn agent_action(
        &self,
        id: &str,
        event: DisplayInputEvent,
        reticle: Option<DisplayReticle>,
    ) -> Result<VirtualDisplaySessionSummary, String> {
        let entry = self
            .entry(id)
            .ok_or_else(|| format!("virtual display `{id}` not found"))?;
        let _op = entry.op_lock.lock().await;
        self.require_agent_mutation(&entry)?;
        if let Some(mut r) = reticle {
            r.label = r.label.as_deref().and_then(sanitize_reticle_label);
            let _ = entry.event_tx.send(DisplayEvent::Reticle(r));
        }
        match &event {
            DisplayInputEvent::Navigate { url } => {
                let safe = validate_sandbox_url(url).map_err(|e| e.to_string())?;
                let meta = entry.handle.navigate(safe).await?;
                Ok(self.apply_meta(&entry, meta))
            }
            DisplayInputEvent::History { direction } => {
                let meta = entry.handle.history(*direction).await?;
                Ok(self.apply_meta(&entry, meta))
            }
            _ => {
                entry.handle.dispatch_input(event).await?;
                let meta = entry.handle.current_meta().await;
                Ok(self.apply_meta(&entry, meta))
            }
        }
    }

    /// Agent MCP tool: dispatches a paired `keyDown` + `keyUp` atomically under the session's
    /// operation lock so a concurrent human takeover cannot split the press and leave keys stuck.
    #[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
    pub async fn agent_key_press(
        &self,
        id: &str,
        key: String,
        shift: bool,
        ctrl: bool,
        alt: bool,
        meta: bool,
    ) -> Result<VirtualDisplaySessionSummary, String> {
        let entry = self
            .entry(id)
            .ok_or_else(|| format!("virtual display `{id}` not found"))?;
        let _op = entry.op_lock.lock().await;
        self.require_agent_mutation(&entry)?;
        entry
            .handle
            .dispatch_input(DisplayInputEvent::Key {
                key: key.clone(),
                down: true,
                shift,
                ctrl,
                alt,
                meta,
            })
            .await?;
        entry
            .handle
            .dispatch_input(DisplayInputEvent::Key {
                key,
                down: false,
                shift,
                ctrl,
                alt,
                meta,
            })
            .await?;
        let page_meta = entry.handle.current_meta().await;
        Ok(self.apply_meta(&entry, page_meta))
    }

    /// Agent MCP tool: closes a session only if computer use is enabled and control mode allows
    /// agent mutations (blocking destruction of human-controlled or paused sessions).
    pub async fn agent_close_session(&self, id: &str) -> Result<bool, String> {
        if !self.computer_use_enabled() {
            return Err(
                "computer use is disabled on this host; start redstart-server with --enable-computer-use (or REDSTART_ENABLE_COMPUTER_USE=true)"
                    .to_owned(),
            );
        }
        let Some(entry) = self.entry(id) else {
            return Ok(false);
        };
        let _op = entry.op_lock.lock().await;
        self.require_agent_mutation(&entry)?;
        Ok(self.close_session(id, "closed by agent").await)
    }

    /// Transitions control mode (`AgentAutonomous`, `HumanControl`, or `Paused`),
    /// waiting for any in-flight agent or human operation to drain first.
    pub async fn set_control_mode(
        &self,
        id: &str,
        mode: DisplayControlMode,
        takeover_reason: Option<String>,
    ) -> Result<VirtualDisplaySessionSummary, String> {
        let entry = self
            .entry(id)
            .ok_or_else(|| format!("virtual display `{id}` not found"))?;
        let _op = entry.op_lock.lock().await;
        if entry.closed.load(Ordering::Acquire) {
            return Err(format!("virtual display `{id}` not found"));
        }
        let fresh_meta = if matches!(mode, DisplayControlMode::AgentAutonomous) {
            Some(entry.handle.current_meta().await)
        } else {
            None
        };
        let (prev_mode, updated) = {
            let mut s = entry
                .summary
                .lock()
                .map_err(|_| "summary lock poisoned".to_owned())?;
            let prev = s.control_mode;
            if let Some(meta) = fresh_meta {
                if !meta.url.is_empty() {
                    s.url = meta.url;
                }
                if !meta.title.is_empty() {
                    s.title = sanitize_display_title(&meta.title);
                }
            }
            s.control_mode = mode;
            s.last_activity_ms = now_epoch_millis();
            s.takeover_reason = if matches!(mode, DisplayControlMode::HumanControl) {
                takeover_reason.or_else(|| s.takeover_reason.clone())
            } else {
                None
            };
            (prev, s.clone())
        };
        let handback_event = if matches!(mode, DisplayControlMode::AgentAutonomous)
            && !matches!(prev_mode, DisplayControlMode::AgentAutonomous)
        {
            entry
                .pending_handback
                .lock()
                .ok()
                .and_then(|mut pending| pending.take())
                .map(|pending| TakeoverHandbackEvent {
                    display_id: updated.id.clone(),
                    url: updated.url.clone(),
                    reason: pending.reason,
                    target: pending.target,
                })
        } else {
            None
        };
        let _ = entry.event_tx.send(DisplayEvent::State(updated.clone()));
        self.broadcast_phone_event("vdisplay_changed", Some(&updated));
        if let Some(ev) = handback_event {
            self.dispatch_handback(ev);
        }
        Ok(updated)
    }

    /// Agent MCP tool: pauses agent control and requests user intervention (e.g., MFA/CAPTCHA/login).
    /// When `callback_target` is provided, clicking Hand Back will automatically enqueue a
    /// wake-up message to that session so the agent can resume.
    pub async fn agent_request_human_takeover(
        &self,
        id: &str,
        reason: &str,
        callback_target: Option<TakeoverCallbackContext>,
    ) -> Result<VirtualDisplaySessionSummary, String> {
        if !self.computer_use_enabled() {
            return Err(
                "computer use is disabled on this host; start redstart-server with --enable-computer-use"
                    .to_owned(),
            );
        }
        let clean_reason = sanitize_reticle_label(reason)
            .unwrap_or_else(|| "Agent requested user takeover".to_owned());
        let entry = self
            .entry(id)
            .ok_or_else(|| format!("virtual display `{id}` not found"))?;
        let updated = {
            let _op = entry.op_lock.lock().await;
            if entry.closed.load(Ordering::Acquire) {
                return Err(format!("virtual display `{id}` not found"));
            }
            let current_mode = entry
                .summary
                .lock()
                .map_err(|_| "summary lock poisoned".to_owned())?
                .control_mode;
            if matches!(current_mode, DisplayControlMode::Paused) {
                return Err(
                    "virtual display is paused; wait for the user to resume or hand control back"
                        .to_owned(),
                );
            }
            if let Ok(mut pending) = entry.pending_handback.lock() {
                if let Some(existing) = pending.as_ref() {
                    if let Some(new_target) = callback_target.as_ref()
                        && existing.target.session_id != new_target.session_id
                    {
                        return Err(
                            "another session already has a pending takeover request on this virtual display"
                                .to_owned(),
                        );
                    }
                    if let Some(target) = callback_target {
                        *pending = Some(PendingTakeover {
                            target,
                            reason: Some(clean_reason.clone()),
                        });
                    }
                } else if let Some(target) = callback_target {
                    *pending = Some(PendingTakeover {
                        target,
                        reason: Some(clean_reason.clone()),
                    });
                }
            }
            let mut s = entry
                .summary
                .lock()
                .map_err(|_| "summary lock poisoned".to_owned())?;
            s.control_mode = DisplayControlMode::HumanControl;
            s.last_activity_ms = now_epoch_millis();
            s.takeover_reason = Some(clean_reason.clone());
            s.clone()
        };
        let _ = entry.event_tx.send(DisplayEvent::State(updated.clone()));
        self.broadcast_phone_event("vdisplay_changed", Some(&updated));
        self.broadcast_takeover_notification(&updated, &clean_reason);
        Ok(updated)
    }

    /// Dispatches a human viewer input event (requires [`DisplayControlMode::HumanControl`]).
    pub async fn dispatch_human_input(
        &self,
        id: &str,
        event: DisplayInputEvent,
    ) -> Result<Option<VirtualDisplaySessionSummary>, String> {
        let entry = self
            .entry(id)
            .ok_or_else(|| format!("virtual display `{id}` not found"))?;
        let _op = entry.op_lock.lock().await;
        let mode = entry
            .summary
            .lock()
            .map_err(|_| "summary lock poisoned".to_owned())?
            .control_mode;
        if !mode.allows_human_input() {
            return Err(
                "take control first before sending input to the virtual browser".to_owned(),
            );
        }
        match &event {
            DisplayInputEvent::Navigate { url } => {
                let safe = validate_sandbox_url(url).map_err(|e| e.to_string())?;
                let meta = entry.handle.navigate(safe).await?;
                Ok(Some(self.apply_meta(&entry, meta)))
            }
            DisplayInputEvent::History { direction } => {
                let meta = entry.handle.history(*direction).await?;
                Ok(Some(self.apply_meta(&entry, meta)))
            }
            _ => {
                entry.handle.dispatch_input(event).await?;
                Self::touch_activity(&entry);
                Ok(None)
            }
        }
    }

    /// Resizes a session viewport on behalf of a human viewer.
    pub async fn resize_session(
        &self,
        id: &str,
        width: u16,
        height: u16,
    ) -> Result<VirtualDisplaySessionSummary, String> {
        let entry = self
            .entry(id)
            .ok_or_else(|| format!("virtual display `{id}` not found"))?;
        let _op = entry.op_lock.lock().await;
        let (w, h) = clamp_viewport_dimensions(width, height);
        entry.handle.resize(w, h).await?;
        let updated = {
            let mut s = entry
                .summary
                .lock()
                .map_err(|_| "summary lock poisoned".to_owned())?;
            s.width = w;
            s.height = h;
            s.last_activity_ms = now_epoch_millis();
            s.clone()
        };
        let _ = entry.event_tx.send(DisplayEvent::State(updated.clone()));
        Ok(updated)
    }

    fn touch_activity(entry: &ManagedDisplayEntry) {
        if let Ok(mut s) = entry.summary.lock() {
            s.last_activity_ms = now_epoch_millis();
        }
    }

    pub(crate) fn apply_meta(
        &self,
        entry: &ManagedDisplayEntry,
        meta: PageMeta,
    ) -> VirtualDisplaySessionSummary {
        let updated = if let Ok(mut s) = entry.summary.lock() {
            if !meta.url.is_empty() {
                s.url = meta.url;
            }
            s.title = sanitize_display_title(&meta.title);
            s.last_activity_ms = now_epoch_millis();
            s.clone()
        } else {
            return VirtualDisplaySessionSummary {
                id: String::new(),
                backend: self.backend.backend_name().to_owned(),
                url: meta.url,
                title: meta.title,
                width: 1280,
                height: 800,
                control_mode: DisplayControlMode::Paused,
                computer_use_enabled: self.computer_use_enabled(),
                viewer_count: 0,
                created_at_ms: 0,
                last_activity_ms: 0,
                takeover_reason: None,
            };
        };
        let _ = entry.event_tx.send(DisplayEvent::State(updated.clone()));
        updated
    }

    pub(crate) fn broadcast_phone_event(
        &self,
        action: &str,
        summary: Option<&VirtualDisplaySessionSummary>,
    ) {
        let Some(tx) = self.phone_tx() else {
            return;
        };
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": {
                "action": action,
                "display": summary,
            }
        })
        .to_string();
        let _ = tx.send(frame);
    }

    fn broadcast_takeover_notification(
        &self,
        summary: &VirtualDisplaySessionSummary,
        reason: &str,
    ) {
        let Some(tx) = self.phone_tx() else {
            return;
        };
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "redstart/phone_action",
            "params": {
                "action": "notify",
                "title": "Virtual Browser Needs You",
                "body": format!("{reason} ({})", summary.url),
                "display_id": summary.id,
            }
        })
        .to_string();
        let _ = tx.send(frame);
    }
}
