//! CDP input dispatch helpers translating [`DisplayInputEvent`] into Chrome `DevTools` Protocol
//! JSON-RPC commands with strict bounds clamping and key/text sanitization.

use redstart_protocol::virtual_display::{
    DisplayInputEvent, DisplayPointerAction, MouseButton, clamp_coord, sanitize_key_name,
    sanitize_type_text,
};
use serde_json::{Value, json};

/// A single CDP `(method, params)` command to execute sequentially.
pub(crate) struct CdpCommand {
    pub(crate) method: &'static str,
    pub(crate) params: Value,
}

fn cdp_button_str(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Middle => "middle",
        MouseButton::Right => "right",
    }
}

fn cdp_button_mask(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 4,
    }
}

fn key_virtual_code(key: &str) -> u32 {
    match key {
        "Backspace" => 8,
        "Tab" => 9,
        "Enter" => 13,
        "Escape" => 27,
        "Space" | " " => 32,
        "PageUp" => 33,
        "PageDown" => 34,
        "End" => 35,
        "Home" => 36,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "Insert" => 45,
        "Delete" => 46,
        _ => 0,
    }
}

fn mouse_cmd(kind: &str, x: f64, y: f64, btn: &str, buttons: u8, clicks: u8) -> CdpCommand {
    CdpCommand {
        method: "Input.dispatchMouseEvent",
        params: json!({
            "type": kind,
            "x": x,
            "y": y,
            "button": btn,
            "buttons": buttons,
            "clickCount": clicks,
        }),
    }
}

fn build_pointer_commands(
    action: DisplayPointerAction,
    x: f64,
    y: f64,
    button: MouseButton,
    width: u16,
    height: u16,
) -> Vec<CdpCommand> {
    let (cx, cy) = clamp_coord(x, y, width, height);
    let btn = cdp_button_str(button);
    let mask = cdp_button_mask(button);
    let move_cmd = CdpCommand {
        method: "Input.dispatchMouseEvent",
        params: json!({ "type": "mouseMoved", "x": cx, "y": cy }),
    };
    match action {
        DisplayPointerAction::Move => vec![move_cmd],
        DisplayPointerAction::Down => vec![mouse_cmd("mousePressed", cx, cy, btn, mask, 1)],
        DisplayPointerAction::Up => vec![mouse_cmd("mouseReleased", cx, cy, btn, 0, 1)],
        DisplayPointerAction::Click => vec![
            move_cmd,
            mouse_cmd("mousePressed", cx, cy, btn, mask, 1),
            mouse_cmd("mouseReleased", cx, cy, btn, 0, 1),
        ],
        DisplayPointerAction::DoubleClick => vec![
            move_cmd,
            mouse_cmd("mousePressed", cx, cy, btn, mask, 1),
            mouse_cmd("mouseReleased", cx, cy, btn, 0, 1),
            mouse_cmd("mousePressed", cx, cy, btn, mask, 2),
            mouse_cmd("mouseReleased", cx, cy, btn, 0, 2),
        ],
    }
}

/// Converts a [`DisplayInputEvent`] into one or more validated CDP commands.
pub(crate) fn build_cdp_input_commands(
    event: &DisplayInputEvent,
    width: u16,
    height: u16,
) -> Result<Vec<CdpCommand>, String> {
    match event {
        DisplayInputEvent::Pointer {
            action,
            x,
            y,
            button,
        } => Ok(build_pointer_commands(
            *action, *x, *y, *button, width, height,
        )),
        DisplayInputEvent::Wheel {
            x,
            y,
            delta_x,
            delta_y,
        } => {
            let (cx, cy) = clamp_coord(*x, *y, width, height);
            let dx = if delta_x.is_finite() {
                delta_x.clamp(-2400.0, 2400.0)
            } else {
                0.0
            };
            let dy = if delta_y.is_finite() {
                delta_y.clamp(-2400.0, 2400.0)
            } else {
                0.0
            };
            Ok(vec![CdpCommand {
                method: "Input.dispatchMouseEvent",
                params: json!({
                    "type": "mouseWheel",
                    "x": cx,
                    "y": cy,
                    "deltaX": dx,
                    "deltaY": dy,
                }),
            }])
        }
        DisplayInputEvent::Key {
            key,
            down,
            shift,
            ctrl,
            alt,
            meta,
        } => {
            let clean = sanitize_key_name(key)
                .ok_or_else(|| format!("unsupported or unsafe key `{key}`"))?;
            let mods = u8::from(*alt)
                | (u8::from(*ctrl) << 1)
                | (u8::from(*meta) << 2)
                | (u8::from(*shift) << 3);
            let vk = key_virtual_code(&clean);
            let wire_key = if clean == "Space" {
                " "
            } else {
                clean.as_str()
            };
            let text_val = if *down && !ctrl && !alt && !meta {
                if clean == "Enter" {
                    Some("\r")
                } else if wire_key.chars().count() == 1 {
                    Some(wire_key)
                } else {
                    None
                }
            } else {
                None
            };
            let mut params = json!({
                "type": if *down { "keyDown" } else { "keyUp" },
                "key": wire_key,
                "modifiers": mods,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
            });
            if let Some(txt) = text_val
                && let Some(obj) = params.as_object_mut()
            {
                obj.insert("text".to_owned(), json!(txt));
                obj.insert("unmodifiedText".to_owned(), json!(txt));
            }
            Ok(vec![CdpCommand {
                method: "Input.dispatchKeyEvent",
                params,
            }])
        }
        DisplayInputEvent::Text { text } => {
            let clean = sanitize_type_text(text)
                .ok_or_else(|| "text input is empty after sanitization".to_owned())?;
            Ok(vec![CdpCommand {
                method: "Input.insertText",
                params: json!({ "text": clean }),
            }])
        }
        DisplayInputEvent::Navigate { .. } | DisplayInputEvent::History { .. } => {
            Err("navigation events must use navigate()/history()".to_owned())
        }
    }
}
