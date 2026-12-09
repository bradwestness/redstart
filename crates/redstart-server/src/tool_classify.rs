use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::plan_store::{CanonicalPlanStep, extract_plan_steps};

const MEDIA_EXTENSIONS: [&str; 6] = [".png", ".jpg", ".jpeg", ".webp", ".gif", ".svg"];

/// Option inside a classified `AskUserQuestion` / `ask_question` tool card.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AskQuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// Question inside a classified `AskUserQuestion` / `ask_question` tool card.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AskQuestionEntry {
    pub question: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header: String,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub options: Vec<AskQuestionOption>,
}

/// Host-classified presentation metadata for a tool call so Web and Android render identical
/// cards without duplicating heuristic regexes or schema probes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolUiCard {
    pub card_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pills: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<CanonicalPlanStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<AskQuestionEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media_paths: Vec<String>,
    #[serde(default)]
    pub hide_from_timeline: bool,
}

#[must_use]
pub fn is_checklist_tool_title(title: &str) -> bool {
    let low = title.to_ascii_lowercase();
    low.contains("update_steps")
        || low.contains("update_plan")
        || low.contains("todo_write")
        || low.contains("todowrite")
        || low.contains("write_todos")
}

#[must_use]
pub fn is_ask_question_title(title: &str) -> bool {
    let low = title.trim().to_ascii_lowercase();
    low.contains("ask_question")
        || low.contains("ask_user_question")
        || low.contains("askuserquestion")
        || low.contains("request_user_input")
        || low == "question"
        || low == "run question"
}

fn parse_ask_question_entries(title: &str, obj: &Map<String, Value>) -> Vec<AskQuestionEntry> {
    let Some(arr) = obj.get("questions").and_then(Value::as_array) else {
        return Vec::new();
    };
    if arr.is_empty() {
        return Vec::new();
    }
    if !is_ask_question_title(title)
        && arr[0]
            .get("question")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
    {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(arr.len());
    for q in arr {
        let Some(q_obj) = q.as_object() else {
            continue;
        };
        let Some(question) = q_obj
            .get("question")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let header = q_obj
            .get("header")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let multi_select = ["is_multi_select", "multiSelect", "multi_select", "multiple"]
            .iter()
            .any(|k| q_obj.get(*k).and_then(Value::as_bool) == Some(true));
        let options = q_obj
            .get("options")
            .and_then(Value::as_array)
            .map_or_default(|opts| {
                opts.iter()
                    .filter_map(|o| {
                        if let Some(s) = o.as_str() {
                            let lbl = s.trim();
                            (!lbl.is_empty()).then(|| AskQuestionOption {
                                label: lbl.to_owned(),
                                description: String::new(),
                            })
                        } else if let Some(m) = o.as_object() {
                            let lbl = m
                                .get("label")
                                .or_else(|| m.get("name"))
                                .and_then(Value::as_str)
                                .map_or("", str::trim);
                            if lbl.is_empty() {
                                return None;
                            }
                            let desc = m
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim()
                                .to_owned();
                            Some(AskQuestionOption {
                                label: lbl.to_owned(),
                                description: desc,
                            })
                        } else {
                            None
                        }
                    })
                    .collect()
            });
        out.push(AskQuestionEntry {
            question: question.to_owned(),
            header,
            multi_select,
            options,
        });
    }
    out
}

fn extract_media_paths_from_str(text: &str, out: &mut Vec<String>) {
    for raw_tok in text.split_whitespace() {
        let cleaned = raw_tok.trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';'
            )
        });
        let path = cleaned.strip_prefix("file://").unwrap_or(cleaned);
        let low = path.to_ascii_lowercase();
        let is_media = MEDIA_EXTENSIONS.iter().any(|ext| low.ends_with(ext));
        if is_media
            && (path.starts_with('/') || path.starts_with("./") || path.contains('/'))
            && !out.iter().any(|p| p == path)
        {
            out.push(path.to_owned());
            if out.len() >= 8 {
                break;
            }
        }
    }
}

fn collect_media_paths(raw_obj: Option<&Value>, detail: Option<&str>) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some(obj) = raw_obj.and_then(Value::as_object) {
        for key in ["Path", "path", "filePath", "file_path", "outputPath", "src"] {
            if let Some(s) = obj.get(key).and_then(Value::as_str) {
                extract_media_paths_from_str(s, &mut paths);
            }
        }
    }
    if let Some(d) = detail {
        extract_media_paths_from_str(d, &mut paths);
    }
    paths
}

fn str_field<'a>(obj: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn base_card(card_type: &str) -> ToolUiCard {
    ToolUiCard {
        card_type: card_type.to_owned(),
        badge: None,
        pills: Vec::new(),
        summary: None,
        steps: Vec::new(),
        questions: Vec::new(),
        media_paths: Vec::new(),
        hide_from_timeline: false,
    }
}

/// Classifies a tool call's structured payload into a canonical presentation card for both Web
/// and Android clients.
#[must_use]
pub fn classify_tool_card(
    title: &str,
    raw_obj: Option<&Value>,
    detail: Option<&str>,
) -> Option<ToolUiCard> {
    let low = title.trim().to_ascii_lowercase();
    if let Some(val) = raw_obj
        && let Some(obj) = val.as_object()
    {
        let questions = parse_ask_question_entries(title, obj);
        if !questions.is_empty() {
            let mut card = base_card("ask_question");
            card.questions = questions;
            return Some(card);
        }

        let steps = extract_plan_steps(val);
        if !steps.is_empty() {
            let done = steps
                .iter()
                .filter(|s| s.status == "completed" || s.status == "done")
                .count();
            let mut card = base_card("checklist");
            card.badge = Some(format!("{done}/{}", steps.len()));
            card.hide_from_timeline = is_checklist_tool_title(title);
            card.steps = steps;
            return Some(card);
        }

        if let Some(card) = classify_well_known_tool(&low, obj) {
            return Some(card);
        }
    }

    let media_paths = collect_media_paths(raw_obj, detail);
    if !media_paths.is_empty() {
        let mut card = base_card("media");
        card.media_paths = media_paths;
        return Some(card);
    }

    None
}

fn classify_well_known_tool(low_title: &str, obj: &Map<String, Value>) -> Option<ToolUiCard> {
    if low_title.contains("invoke_subagent")
        || low_title.contains("subagent")
        || low_title == "run agent"
        || low_title == "run task"
    {
        let role = str_field(obj, &["Role", "role", "description"]);
        let kind = str_field(obj, &["TypeName", "typeName", "subagent_type"]);
        let prompt = str_field(obj, &["Prompt", "prompt"]);
        if role.is_some() || kind.is_some() || prompt.is_some() {
            let mut card = base_card("subagent");
            card.badge = role.map(|r| r.chars().take(24).collect());
            if let Some(r) = role {
                card.pills.push(r.to_owned());
            }
            if let Some(k) = kind {
                card.pills.push(k.to_owned());
            }
            card.summary = prompt.map(str::to_owned);
            return Some(card);
        }
    }
    if (low_title.contains("search_web")
        || low_title.contains("web_search")
        || low_title.contains("websearch"))
        && let Some(query) = str_field(obj, &["query"])
    {
        let mut card = base_card("web_search");
        card.pills.push("Web search".to_owned());
        if let Some(domain) = str_field(obj, &["domain"]) {
            card.pills.push(format!("site:{domain}"));
        }
        card.summary = Some(query.to_owned());
        return Some(card);
    }
    if (low_title.contains("web_fetch")
        || low_title.contains("webfetch")
        || low_title.contains("fetch_url"))
        && let Some(summary) = str_field(obj, &["prompt", "url"])
    {
        let mut card = base_card("web_fetch");
        card.pills.push("Web fetch".to_owned());
        if let Some(url) = str_field(obj, &["url"]) {
            card.pills.push(url.chars().take(48).collect());
        }
        card.summary = Some(summary.to_owned());
        return Some(card);
    }
    if low_title.contains("save_memory")
        && let Some(fact) = str_field(obj, &["fact", "memory", "content"])
    {
        let mut card = base_card("memory");
        card.pills.push("Memory".to_owned());
        card.summary = Some(fact.to_owned());
        return Some(card);
    }
    if (low_title.contains("exitplanmode") || low_title.contains("exit_plan_mode"))
        && let Some(plan) = str_field(obj, &["plan", "summary"])
    {
        let mut card = base_card("plan_approval");
        card.pills.push("Plan approval".to_owned());
        card.summary = Some(plan.to_owned());
        return Some(card);
    }
    None
}

/// Enriches an outbound ACP `tool_call` / `tool_call_update` object with `_meta.redstart.toolCard`
/// when host classification matches.
pub(crate) fn enrich_tool_update_meta(update: &mut Map<String, Value>) -> bool {
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let raw_obj = update
        .get("rawInput")
        .filter(|v| v.is_object())
        .or_else(|| update.get("rawOutput").filter(|v| v.is_object()));
    let detail_str = update.get("rawOutput").and_then(Value::as_str);
    let Some(card) = classify_tool_card(title, raw_obj, detail_str) else {
        return false;
    };
    let Ok(card_val) = serde_json::to_value(card) else {
        return false;
    };
    let meta = update
        .entry("_meta".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !meta.is_object() {
        *meta = Value::Object(Map::new());
    }
    let Some(meta_obj) = meta.as_object_mut() else {
        return false;
    };
    let rs = meta_obj
        .entry("redstart".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !rs.is_object() {
        *rs = Value::Object(Map::new());
    }
    let Some(rs_obj) = rs.as_object_mut() else {
        return false;
    };
    rs_obj.insert("toolCard".to_owned(), card_val);
    true
}

/// Extracts the current in-progress (or latest) plan step content for durable run progress logs.
#[must_use]
pub(crate) fn extract_active_plan_step_label(update: &serde_json::Value) -> Option<String> {
    let entries = update
        .get("entries")
        .and_then(serde_json::Value::as_array)?;
    let chosen = entries
        .iter()
        .find(|e| e.get("status").and_then(serde_json::Value::as_str) == Some("in_progress"))
        .or_else(|| entries.last())?;
    chosen
        .get("content")
        .or_else(|| chosen.get("title"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_ask_question_checklist_well_known_and_media_tools() {
        let ask = json!({
            "questions": [{
                "question": "Pick a target?",
                "header": "Target",
                "is_multi_select": true,
                "options": ["Pixel", {"label": "Web", "description": "Browser"}]
            }]
        });
        let card = classify_tool_card("ask_question", Some(&ask), None).expect("ask card");
        assert_eq!(card.card_type, "ask_question");
        assert_eq!(card.questions.len(), 1);
        assert!(card.questions[0].multi_select);
        assert_eq!(card.questions[0].options.len(), 2);

        let steps = json!({
            "steps": [
                {"title": "Build", "status": "done"},
                {"title": "Verify", "status": "in_progress"}
            ]
        });
        let cl = classify_tool_card("update_steps", Some(&steps), None).expect("checklist");
        assert_eq!(cl.card_type, "checklist");
        assert_eq!(cl.badge.as_deref(), Some("1/2"));
        assert!(cl.hide_from_timeline);

        let search = json!({"query": "ACP v2 release", "domain": "github.com"});
        let ws = classify_tool_card("search_web", Some(&search), None).expect("search");
        assert_eq!(ws.card_type, "web_search");
        assert_eq!(ws.pills, vec!["Web search", "site:github.com"]);
        assert_eq!(ws.summary.as_deref(), Some("ACP v2 release"));

        let media = classify_tool_card("read_file", None, Some("Saved /tmp/ui-check.png ok"))
            .expect("media");
        assert_eq!(media.card_type, "media");
        assert_eq!(media.media_paths, vec!["/tmp/ui-check.png"]);
    }

    #[test]
    fn reconciles_and_finalizes_plan_steps() {
        use crate::plan_store::{finalize_plan_steps, reconcile_plan_steps};
        let rep = vec![
            CanonicalPlanStep {
                content: "A".to_owned(),
                status: "completed".to_owned(),
            },
            CanonicalPlanStep {
                content: "B".to_owned(),
                status: "in_progress".to_owned(),
            },
        ];
        let done = reconcile_plan_steps(&rep, &[], false);
        assert_eq!(done[1].status, "completed");

        let cancelled = finalize_plan_steps(&rep, "cancelled");
        assert_eq!(cancelled[0].status, "completed");
        assert_eq!(cancelled[1].status, "cancelled");
    }
}
