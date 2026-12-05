use serde_json::{Map, Value, json};

pub(crate) fn normalize_config_options_in_container(container: &mut Map<String, Value>) -> bool {
    if let Some(arr) = container
        .get("configOptions")
        .and_then(Value::as_array)
        .cloned()
    {
        let canonical = canonicalize_config_option_array(&arr);
        if canonical != arr {
            container.insert("configOptions".to_owned(), Value::Array(canonical));
            return true;
        }
        return false;
    }
    let synthesized = synthesize_legacy_config_options(container);
    if !synthesized.is_empty() {
        container.insert("configOptions".to_owned(), Value::Array(synthesized));
        return true;
    }
    false
}

fn is_config_option_available(item: &Value) -> bool {
    let Some(meta) = item.get("_meta").and_then(Value::as_object) else {
        return true;
    };
    !meta
        .values()
        .any(|v| v.get("available").and_then(Value::as_bool) == Some(false))
}

fn canonicalize_config_option_array(arr: &[Value]) -> Vec<Value> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if !is_config_option_available(item) {
            continue;
        }
        let Some(mut obj) = item.as_object().cloned() else {
            continue;
        };
        if !obj.contains_key("id")
            && let Some(cid) = obj.get("configId").cloned()
        {
            obj.insert("id".to_owned(), cid);
        }
        if let Some(id_str) = obj.get("id").and_then(Value::as_str).map(str::to_owned)
            && matches!(
                id_str.as_str(),
                "fast_model" | "small_model" | "fastModel" | "utility_model"
            )
        {
            let needs_cat = obj
                .get("category")
                .and_then(Value::as_str)
                .is_none_or(|c| !c.starts_with('_'));
            if needs_cat {
                obj.insert(
                    "category".to_owned(),
                    Value::String(crate::agent_fast_model::FAST_MODEL_CATEGORY.to_owned()),
                );
            }
        }
        if let Some(b) = obj.get("currentValue").and_then(Value::as_bool) {
            obj.insert(
                "currentValue".to_owned(),
                Value::String(if b { "true" } else { "false" }.to_owned()),
            );
            let missing_opts = obj
                .get("options")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty);
            if missing_opts {
                obj.insert(
                    "options".to_owned(),
                    json!([
                        { "value": "false", "name": "Off" },
                        { "value": "true", "name": "On" }
                    ]),
                );
            }
        }
        out.push(Value::Object(obj));
    }
    out
}

fn synthesize_legacy_config_options(container: &Map<String, Value>) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(modes) = container.get("modes").and_then(Value::as_object)
        && let Some(avail) = modes.get("availableModes").and_then(Value::as_array)
        && !avail.is_empty()
    {
        let current = modes
            .get("currentModeId")
            .and_then(Value::as_str)
            .or_else(|| avail[0].get("id").and_then(Value::as_str))
            .unwrap_or("");
        let options = map_legacy_choices(avail, "id", None);
        if !options.is_empty() {
            out.push(json!({
                "id": "mode",
                "name": "Mode",
                "category": "mode",
                "type": "select",
                "currentValue": current,
                "options": options
            }));
        }
    }
    if let Some(models) = container.get("models").and_then(Value::as_object)
        && let Some(avail) = models.get("availableModels").and_then(Value::as_array)
        && !avail.is_empty()
    {
        let current = models
            .get("currentModelId")
            .and_then(Value::as_str)
            .or_else(|| avail[0].get("modelId").and_then(Value::as_str))
            .unwrap_or("");
        let options = map_legacy_choices(avail, "modelId", Some("id"));
        if !options.is_empty() {
            out.push(json!({
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": current,
                "options": options
            }));
        }
    }
    out
}

fn map_legacy_choices(avail: &[Value], primary_key: &str, alt_key: Option<&str>) -> Vec<Value> {
    avail
        .iter()
        .filter_map(|m| {
            let id = m
                .get(primary_key)
                .or_else(|| alt_key.and_then(|k| m.get(k)))
                .and_then(Value::as_str)?;
            let name = m.get("name").and_then(Value::as_str).unwrap_or(id);
            let mut o = json!({ "value": id, "name": name });
            if let Some(desc) = m.get("description").and_then(Value::as_str)
                && let Some(map) = o.as_object_mut()
            {
                map.insert("description".to_owned(), Value::String(desc.to_owned()));
            }
            Some(o)
        })
        .collect()
}

pub(crate) fn build_legacy_config_fallback(
    req_id: &Value,
    session_id: &str,
    config_id: &str,
    value: &str,
) -> Option<String> {
    let (method, field) = match config_id {
        "mode" => ("session/set_mode", "modeId"),
        "model" => ("session/set_model", "modelId"),
        _ => return None,
    };
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": method,
        "params": {
            "sessionId": session_id,
            field: value,
        }
    }))
    .ok()
}

pub(crate) fn update_config_options_value(
    opts: &mut [Value],
    config_id: &str,
    next_val: &str,
) -> bool {
    let mut changed = false;
    for opt in opts.iter_mut() {
        if let Some(obj) = opt.as_object_mut() {
            let matches = obj.get("id").and_then(Value::as_str) == Some(config_id)
                || (config_id == "mode"
                    && obj.get("category").and_then(Value::as_str) == Some("mode"));
            if matches {
                obj.insert(
                    "currentValue".to_owned(),
                    Value::String(next_val.to_owned()),
                );
                changed = true;
            }
        }
    }
    changed
}
