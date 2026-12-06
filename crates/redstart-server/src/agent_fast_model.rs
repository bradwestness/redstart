use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};

const MAX_FAST_MODEL_VALUE_LEN: usize = 256;
const MAX_CONFIG_FILE_BYTES: u64 = 256 * 1024;
const MAX_CHOICE_DEPTH: usize = 8;
static OPENCODE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Validates a user-supplied fast-model value (`<= 256` chars, no ASCII control characters).
pub(crate) fn validate_fast_model_value(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_FAST_MODEL_VALUE_LEN {
        return Err("fast_model value exceeds maximum length (256)".to_owned());
    }
    if trimmed.bytes().any(|b| b <= 0x1f || b == 0x7f) {
        return Err("fast_model value contains invalid control characters".to_owned());
    }
    Ok(())
}

/// Canonical ACP v1 option ID for the Redstart `fast_model` extension.
pub const FAST_MODEL_CONFIG_ID: &str = "fast_model";
/// ACP v1-compliant custom category (`_`-prefixed) under the Redstart extension namespace.
pub const FAST_MODEL_CATEGORY: &str = "_redstart_fast_model";
/// Non-empty ACP `SessionConfigValueId` sentinel representing "same as primary model".
pub const FAST_MODEL_DEFAULT_VALUE: &str = "__default__";

/// Appends the synthesized canonical `_redstart_fast_model` option to `opts` when applicable.
pub(crate) fn inject_fast_model_option(
    backend: FastModelBackend,
    opts: &mut Vec<Value>,
    override_val: Option<&str>,
    session_cwd: Option<&str>,
) -> bool {
    if !backend.is_enabled() || has_fast_model_option(opts) {
        return false;
    }
    let effective = match override_val {
        Some(v) => (!v.is_empty()).then(|| v.to_owned()),
        None => backend.read_configured_value(session_cwd),
    };
    let Some(opt) = synthesize_fast_model_option(backend, opts, effective.as_deref()) else {
        return false;
    };
    opts.push(opt);
    true
}

/// Host-side backend describing how an ACP agent persists/applies an auxiliary fast model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FastModelBackend {
    #[default]
    None,
    /// Qwen Code: persists `fastModel` via `qwen/settings/setCoreValue` and `~/.qwen/settings.json`.
    Qwen,
    /// `OpenCode`: persists `small_model` in `~/.config/opencode/opencode.json`.
    OpenCode,
}

impl FastModelBackend {
    #[must_use]
    pub(crate) fn detect(name_or_cmd: &str) -> Self {
        let low = name_or_cmd.to_ascii_lowercase();
        if low.contains("qwen") {
            Self::Qwen
        } else if low.contains("opencode") {
            Self::OpenCode
        } else {
            Self::None
        }
    }

    #[must_use]
    pub(crate) fn is_enabled(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Reads the currently configured fast-model ID from the agent's local settings files.
    #[must_use]
    pub(crate) fn read_configured_value(self, session_cwd: Option<&str>) -> Option<String> {
        match self {
            Self::None => None,
            Self::Qwen => read_qwen_fast_model(session_cwd),
            Self::OpenCode => read_opencode_small_model(session_cwd),
        }
    }

    /// Builds an agent-native JSON-RPC mutation request when the agent exposes a vendor RPC
    /// for updating its fast model (Qwen's `qwen/settings/setCoreValue`).
    #[must_use]
    pub(crate) fn build_rpc_mutation(
        self,
        req_id: &Value,
        raw_value: &str,
        session_cwd: Option<&str>,
    ) -> Option<String> {
        match self {
            Self::Qwen => {
                let effective = decode_fast_model_value(raw_value);
                let mut params = json!({
                    "key": "fastModel",
                    "value": effective,
                    "scope": "user"
                });
                if let Some(cwd) = session_cwd.filter(|s| !s.trim().is_empty())
                    && let Some(obj) = params.as_object_mut()
                {
                    obj.insert("cwd".to_owned(), Value::String(cwd.to_owned()));
                }
                serde_json::to_string(&json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "method": "qwen/settings/setCoreValue",
                    "params": params
                }))
                .ok()
            }
            Self::None | Self::OpenCode => None,
        }
    }

    /// Directly persists a fast-model change for config-file-backed agents (`OpenCode`) without
    /// requiring a vendor RPC.
    pub(crate) fn apply_local_config_mutation(self, raw_value: &str) -> Result<bool, String> {
        validate_fast_model_value(raw_value)?;
        match self {
            Self::OpenCode => {
                let effective = decode_fast_model_value(raw_value);
                write_opencode_small_model(effective)?;
                Ok(true)
            }
            Self::None | Self::Qwen => Ok(false),
        }
    }

    #[must_use]
    fn source_label(self) -> &'static str {
        match self {
            Self::Qwen => "qwen_core_settings",
            Self::OpenCode => "opencode_config",
            Self::None => "native",
        }
    }
}

/// Maps the canonical ACP `"__default__"` sentinel back to an empty string for agent storage.
#[must_use]
pub fn decode_fast_model_value(val: &str) -> &str {
    let trimmed = val.trim();
    if trimmed.is_empty() || trimmed == FAST_MODEL_DEFAULT_VALUE {
        ""
    } else {
        trimmed
    }
}

/// Encodes an agent's configured fast-model string (`""` / `None` -> `"__default__"`).
#[must_use]
pub fn encode_fast_model_value(val: Option<&str>) -> String {
    match val.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => v.to_owned(),
        None => FAST_MODEL_DEFAULT_VALUE.to_owned(),
    }
}

/// Returns `true` when an ACP `configOptions` array already includes a fast-model selector.
#[must_use]
pub fn has_fast_model_option(opts: &[Value]) -> bool {
    opts.iter().any(|o| {
        let id = o
            .get("id")
            .or_else(|| o.get("configId"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let cat = o.get("category").and_then(Value::as_str).unwrap_or("");
        id == FAST_MODEL_CONFIG_ID || cat == FAST_MODEL_CATEGORY
    })
}

/// Builds a canonical ACP v1 `fast_model` `SessionConfigOption` (`_redstart_fast_model`) from
/// the session's existing `model` choices and the configured fast-model value.
#[must_use]
pub(crate) fn synthesize_fast_model_option(
    backend: FastModelBackend,
    existing_opts: &[Value],
    configured_fast_model: Option<&str>,
) -> Option<Value> {
    if !backend.is_enabled() || has_fast_model_option(existing_opts) {
        return None;
    }

    let model_choices = extract_model_choices(existing_opts);
    let current = encode_fast_model_value(configured_fast_model);
    if model_choices.is_empty() && current == FAST_MODEL_DEFAULT_VALUE {
        return None;
    }

    let mut choices = Vec::with_capacity(model_choices.len() + 2);
    choices.push(json!({
        "value": FAST_MODEL_DEFAULT_VALUE,
        "name": "Auto",
        "description": "Use the active primary model"
    }));

    let mut seen_current = current == FAST_MODEL_DEFAULT_VALUE;
    for (val, name, desc) in model_choices {
        if val == current {
            seen_current = true;
        }
        let mut entry = json!({ "value": val, "name": name });
        if let Some(d) = desc
            && let Some(map) = entry.as_object_mut()
        {
            map.insert("description".to_owned(), Value::String(d));
        }
        choices.push(entry);
    }
    if !seen_current {
        choices.push(json!({
            "value": current,
            "name": current,
            "description": "Configured in agent settings"
        }));
    }

    if choices.len() <= 1 {
        return None;
    }

    Some(json!({
        "id": FAST_MODEL_CONFIG_ID,
        "name": "Fast Model",
        "description": "Auxiliary model for tool summaries, suggestions, and utility tasks (applies to new/reloaded sessions)",
        "category": FAST_MODEL_CATEGORY,
        "type": "select",
        "currentValue": current,
        "options": choices,
        "_meta": {
            "redstart": {
                "extension": "fast_model",
                "chipPrefix": "Fast",
                "source": backend.source_label()
            }
        }
    }))
}

fn extract_model_choices(opts: &[Value]) -> Vec<(String, String, Option<String>)> {
    let Some(model_opt) = opts.iter().find(|o| {
        let id = o
            .get("id")
            .or_else(|| o.get("configId"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let cat = o.get("category").and_then(Value::as_str).unwrap_or("");
        id == "model" || cat == "model"
    }) else {
        return Vec::new();
    };
    let Some(arr) = model_opt.get("options").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_select_choices(arr, &mut out, 0);
    out
}

fn collect_select_choices(
    arr: &[Value],
    out: &mut Vec<(String, String, Option<String>)>,
    depth: usize,
) {
    if depth >= MAX_CHOICE_DEPTH {
        return;
    }
    for item in arr {
        if let Some(sub) = item.get("options").and_then(Value::as_array) {
            collect_select_choices(sub, out, depth + 1);
            continue;
        }
        let Some(val) = item
            .get("value")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if out.iter().any(|(existing, _, _)| existing == val) {
            continue;
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(val)
            .to_owned();
        let desc = item
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        out.push((val.to_owned(), name, desc));
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn read_bounded_regular_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("stat: {e}"))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err("refusing to read non-regular config file".to_owned());
    }
    if meta.len() > MAX_CONFIG_FILE_BYTES {
        return Err("config file exceeds 256 KiB safety limit".to_owned());
    }
    let file = std::fs::File::open(path).map_err(|e| format!("open: {e}"))?;
    let mut raw = String::new();
    file.take(MAX_CONFIG_FILE_BYTES.saturating_add(1))
        .read_to_string(&mut raw)
        .map_err(|e| format!("read: {e}"))?;
    if (raw.len() as u64) > MAX_CONFIG_FILE_BYTES {
        return Err("config file exceeds 256 KiB safety limit".to_owned());
    }
    Ok(raw)
}

fn read_json_string_field(path: &Path, key: &str) -> Option<String> {
    let raw = read_bounded_regular_file(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn read_qwen_fast_model(session_cwd: Option<&str>) -> Option<String> {
    if let Some(cwd) = session_cwd.filter(|s| !s.trim().is_empty()) {
        let ws_path = Path::new(cwd).join(".qwen").join("settings.json");
        if let Some(val) = read_json_string_field(&ws_path, "fastModel") {
            return Some(val);
        }
    }
    let user_path = home_dir()?.join(".qwen").join("settings.json");
    read_json_string_field(&user_path, "fastModel")
}

fn opencode_config_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(xdg).join("opencode").join("opencode.json"));
    }
    Some(
        home_dir()?
            .join(".config")
            .join("opencode")
            .join("opencode.json"),
    )
}

fn read_opencode_small_model(session_cwd: Option<&str>) -> Option<String> {
    if let Some(cwd) = session_cwd.filter(|s| !s.trim().is_empty()) {
        let local = Path::new(cwd).join("opencode.json");
        if let Some(val) = read_json_string_field(&local, "small_model") {
            return Some(val);
        }
    }
    let path = opencode_config_path()?;
    read_json_string_field(&path, "small_model")
}

fn write_opencode_small_model(value: &str) -> Result<(), String> {
    let path = opencode_config_path().ok_or_else(|| "cannot locate opencode.json".to_owned())?;
    #[allow(unused_mut)]
    let mut existing_mode: Option<u32> = None;
    let mut obj: Map<String, Value> = match std::fs::symlink_metadata(&path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err("refusing to overwrite symlink or non-regular opencode.json".to_owned());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                existing_mode = Some(meta.permissions().mode() & 0o777);
            }
            let raw = read_bounded_regular_file(&path)?;
            if raw.trim().is_empty() {
                Map::new()
            } else {
                serde_json::from_str::<Value>(&raw)
                    .ok()
                    .and_then(|v| v.as_object().cloned())
                    .ok_or_else(|| {
                        "opencode.json is not a plain JSON object (e.g. JSONC comments); refusing to overwrite"
                            .to_owned()
                    })?
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create opencode config dir: {e}"))?;
            }
            Map::new()
        }
        Err(err) => return Err(format!("stat opencode.json: {err}")),
    };
    if value.is_empty() {
        obj.remove("small_model");
    } else {
        obj.insert("small_model".to_owned(), Value::String(value.to_owned()));
    }
    let serialized =
        serde_json::to_string_pretty(&Value::Object(obj)).map_err(|e| e.to_string())?;
    atomic_write_config(&path, serialized.as_bytes(), existing_mode)
}

fn atomic_write_config(path: &Path, bytes: &[u8], mode: Option<u32>) -> Result<(), String> {
    use std::io::Write;
    let seq = OPENCODE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".opencode.{}.{seq}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode.unwrap_or(0o600));
    }
    #[cfg(not(unix))]
    let _ = mode;
    let res = opts
        .open(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("write opencode.json: {e}"));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesizes_acp_v1_compliant_redstart_fast_model_option() {
        let model_opts = vec![json!({
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "llama-primary",
            "options": [
                { "value": "llama-primary", "name": "llama-primary" },
                { "value": "llama-fast", "name": "llama-fast" }
            ]
        })];

        let synthesized =
            synthesize_fast_model_option(FastModelBackend::Qwen, &model_opts, Some("llama-fast"))
                .expect("synthesized");
        assert_eq!(synthesized["id"], FAST_MODEL_CONFIG_ID);
        assert_eq!(synthesized["category"], FAST_MODEL_CATEGORY);
        assert!(
            synthesized["category"]
                .as_str()
                .expect("cat")
                .starts_with('_')
        );
        assert_eq!(synthesized["currentValue"], "llama-fast");
        assert_eq!(synthesized["options"][0]["value"], FAST_MODEL_DEFAULT_VALUE);
        assert_eq!(synthesized["_meta"]["redstart"]["extension"], "fast_model");
        assert_eq!(synthesized["_meta"]["redstart"]["chipPrefix"], "Fast");

        // Builds valid Qwen setCoreValue RPC mapping __default__ -> ""
        let rpc = FastModelBackend::Qwen
            .build_rpc_mutation(&json!(7), FAST_MODEL_DEFAULT_VALUE, Some("/repo"))
            .expect("rpc");
        let parsed: Value = serde_json::from_str(&rpc).expect("json");
        assert_eq!(parsed["method"], "qwen/settings/setCoreValue");
        assert_eq!(parsed["params"]["key"], "fastModel");
        assert_eq!(parsed["params"]["value"], "");
        assert_eq!(parsed["params"]["scope"], "user");
        assert_eq!(parsed["params"]["cwd"], "/repo");
    }
}
