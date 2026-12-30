use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode, header};
use axum::routing::post;
use http_body_util::BodyExt;
use redstart_server::db::ServerDb;
use redstart_server::push_store::{UpsertPushEndpointRequest, upsert_push_endpoint};
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use redstart_server::speaker_tts::{
    TtsRuntimeConfig, sanitize_spoken_text, synthesize_speech_with_config,
    validate_tts_endpoint_url,
};
use redstart_server::voice_alexa::set_alexa_skill_id;
use redstart_server::voice_bridge::{VoiceIntent, parse_voice_intent};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt;

async fn test_router(token: Option<&str>) -> Router {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let spec = AgentSpec {
        id: "agy".to_owned(),
        label: "Antigravity".to_owned(),
        command: "true".to_owned(),
        args: vec![],
        cwd: Some(std::env::temp_dir()),
    };
    let registry = AgentRegistry::from_specs(vec![spec], false, Some(std::env::temp_dir()));
    let state = AppState {
        registry,
        token: token.map(|t| Arc::new(t.to_owned())),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: None,
    };
    build_router_with_db(state, db)
}

async fn response_json(resp: axum::response::Response) -> Value {
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("parse json")
}

#[test]
fn parse_voice_intent_classifies_commands_and_addressed_prompts() {
    assert_eq!(parse_voice_intent("What's running?"), VoiceIntent::Status);
    assert_eq!(parse_voice_intent("approve it"), VoiceIntent::Approve);
    assert_eq!(parse_voice_intent("Deny!"), VoiceIntent::Deny);
    assert_eq!(parse_voice_intent("stop everything"), VoiceIntent::Cancel);
    assert_eq!(
        parse_voice_intent("Ask Claude to run cargo test"),
        VoiceIntent::Prompt {
            agent_hint: Some("Claude".to_owned()),
            text: "run cargo test".to_owned(),
        }
    );
    assert_eq!(
        parse_voice_intent("Summarize the latest git diff"),
        VoiceIntent::Prompt {
            agent_hint: None,
            text: "Summarize the latest git diff".to_owned(),
        }
    );
}

#[test]
fn sanitize_spoken_text_strips_code_urls_and_markdown_cleanly() {
    let raw = concat!(
        "## Build Passed!\n\n",
        "See [PR #208](https://github.com/bradwestness/redstart/pull/208) ",
        "and `workspace_paths.rs`.\n",
        "```rust\nfn secret_code() {}\n```\n",
        "Visit https://example.com/noisy for logs."
    );
    let clean = sanitize_spoken_text(raw, 200);
    assert_eq!(
        clean,
        "Build Passed! See PR 208 and workspace_paths.rs. Visit for logs."
    );
    assert!(!clean.contains("secret_code"));
    assert!(!clean.contains("https://"));
}

#[test]
fn validate_tts_endpoint_url_enforces_private_http_and_blocks_metadata() {
    assert!(validate_tts_endpoint_url("http://127.0.0.1:8880/v1/audio/speech").is_ok());
    assert!(validate_tts_endpoint_url("http://192.168.1.20:8880/v1/audio/speech").is_ok());
    assert!(validate_tts_endpoint_url("https://voice.example.com/v1/audio/speech").is_ok());
    assert!(validate_tts_endpoint_url("http://8.8.8.8/v1/audio/speech").is_err());
    assert!(validate_tts_endpoint_url("http://169.254.169.254/latest").is_err());
    assert!(validate_tts_endpoint_url("http://user:pass@127.0.0.1:8880/v1/audio/speech").is_err());
}

#[tokio::test]
async fn synthesize_via_openai_tts_streams_bounded_mp3() {
    let app = Router::new().route(
        "/v1/audio/speech",
        post(|body: Bytes| async move {
            let val: Value = serde_json::from_slice(&body).expect("json body");
            assert_eq!(val["input"], "Build passed on bazzite");
            assert_eq!(val["voice"], "af_heart");
            (
                [(header::CONTENT_TYPE, "audio/mpeg")],
                Bytes::from_static(b"ID3fake-mp3-audio-bytes"),
            )
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = TtsRuntimeConfig {
        endpoint_url: Some(format!("http://{addr}/v1/audio/speech")),
        voice: "af_heart".to_owned(),
        model: "kokoro".to_owned(),
        api_key: None,
    };
    let clip = synthesize_speech_with_config("**Build passed** on `bazzite`", &cfg)
        .await
        .expect("neural TTS should succeed");
    assert_eq!(clip.engine, "neural");
    assert_eq!(clip.content_type, "audio/mpeg");
    assert!(clip.bytes.starts_with(b"ID3"));
    server.abort();
}

#[tokio::test]
async fn push_store_validates_cast_endpoint_scheme_and_lan_policy() {
    let db = ServerDb::open_in_memory().await.expect("db");

    let saved = upsert_push_endpoint(
        db.pool(),
        &UpsertPushEndpointRequest {
            id: None,
            label: "Office Nest Mini".to_owned(),
            kind: "cast".to_owned(),
            url: "cast://192.168.1.42:8009".to_owned(),
            auth_token: None,
            clear_auth_token: false,
            events: Some(vec!["turn_completed".to_owned(), "permission".to_owned()]),
            enabled: Some(true),
            device_id: None,
        },
    )
    .await
    .expect("valid LAN cast endpoint should save");
    assert_eq!(saved.kind.as_str(), "cast");
    assert_eq!(saved.url, "cast://192.168.1.42:8009");

    // Public IP cast:// must be rejected (LAN-only).
    assert!(
        upsert_push_endpoint(
            db.pool(),
            &UpsertPushEndpointRequest {
                id: None,
                label: "Public Cast".to_owned(),
                kind: "cast".to_owned(),
                url: "cast://8.8.8.8:8009".to_owned(),
                auth_token: None,
                clear_auth_token: false,
                events: None,
                enabled: Some(true),
                device_id: None,
            },
        )
        .await
        .is_err()
    );

    // Mismatched kind/scheme must be rejected in both directions.
    assert!(
        upsert_push_endpoint(
            db.pool(),
            &UpsertPushEndpointRequest {
                id: None,
                label: "Wrong Scheme".to_owned(),
                kind: "cast".to_owned(),
                url: "https://ntfy.example.com/topic".to_owned(),
                auth_token: None,
                clear_auth_token: false,
                events: None,
                enabled: Some(true),
                device_id: None,
            },
        )
        .await
        .is_err()
    );
    assert!(
        upsert_push_endpoint(
            db.pool(),
            &UpsertPushEndpointRequest {
                id: None,
                label: "Wrong Kind".to_owned(),
                kind: "ntfy".to_owned(),
                url: "cast://192.168.1.42:8009".to_owned(),
                auth_token: None,
                clear_auth_token: false,
                events: None,
                enabled: Some(true),
                device_id: None,
            },
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn voice_command_and_speaker_discover_routes_require_auth_and_respond() {
    let app = test_router(Some("secret-voice-tok")).await;

    // Unauthenticated request must return 401.
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/voice/command")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"utterance":"status"}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Authenticated status query returns crisp spoken reply.
    let ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/voice/command")
                .header(header::AUTHORIZATION, "Bearer secret-voice-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"utterance":"what's running?"}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ok.status(), StatusCode::OK);
    let body = response_json(ok).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["action"], "status");
    assert!(
        body["spoken_response"]
            .as_str()
            .unwrap_or("")
            .contains("No active turns")
    );

    // Approve when no permission is pending responds gracefully.
    let no_perm = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/voice/command")
                .header(header::AUTHORIZATION, "Bearer secret-voice-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"utterance":"approve"}"#))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(no_perm.status(), StatusCode::OK);
    let np_body = response_json(no_perm).await;
    assert_eq!(np_body["ok"], false);
    assert_eq!(np_body["action"], "approve");
    assert!(
        np_body["spoken_response"]
            .as_str()
            .unwrap_or("")
            .contains("no pending permission")
    );

    // Speaker discovery returns structured TTS capabilities and speaker array.
    let disc = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/speakers/discover?timeout_ms=400")
                .header(header::AUTHORIZATION, "Bearer secret-voice-tok")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(disc.status(), StatusCode::OK);
    let disc_body = response_json(disc).await;
    assert!(disc_body["speakers"].is_array());
    assert!(disc_body["tts"]["ready"].is_boolean());
}

#[tokio::test]
async fn alexa_webhook_enforces_skill_id_and_returns_valid_v1_payloads() {
    let app = test_router(Some("alexa-tok")).await;
    set_alexa_skill_id(None);

    let launch_payload = json!({
        "version": "1.0",
        "session": {
            "application": { "applicationId": "amzn1.ask.skill.test-123" }
        },
        "request": { "type": "LaunchRequest" }
    });

    // Disabled by default -> 404.
    let disabled = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/voice/alexa")
                .header(header::AUTHORIZATION, "Bearer alexa-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(launch_payload.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(disabled.status(), StatusCode::NOT_FOUND);

    // Enable skill ID -> mismatched applicationId returns 403.
    set_alexa_skill_id(Some("amzn1.ask.skill.expected".to_owned()));
    let mismatch = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/voice/alexa")
                .header(header::AUTHORIZATION, "Bearer alexa-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(launch_payload.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(mismatch.status(), StatusCode::FORBIDDEN);

    // Matching applicationId -> StatusIntent returns valid Alexa Skills Kit v1.0 response.
    let status_req = json!({
        "version": "1.0",
        "session": {
            "application": { "applicationId": "amzn1.ask.skill.expected" }
        },
        "request": {
            "type": "IntentRequest",
            "intent": { "name": "StatusIntent" }
        }
    });
    let ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/voice/alexa")
                .header(header::AUTHORIZATION, "Bearer alexa-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(status_req.to_string()))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(ok.status(), StatusCode::OK);
    let body = response_json(ok).await;
    assert_eq!(body["version"], "1.0");
    assert_eq!(body["response"]["outputSpeech"]["type"], "PlainText");
    assert_eq!(body["response"]["shouldEndSession"], true);
    assert!(
        body["response"]["outputSpeech"]["text"]
            .as_str()
            .unwrap_or("")
            .contains("No active turns")
    );

    set_alexa_skill_id(None);
}

#[tokio::test]
async fn mcp_registers_speak_on_speaker_and_voice_status_tools() {
    let app = test_router(Some("mcp-tok")).await;

    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::AUTHORIZATION, "Bearer mcp-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json = response_json(list_resp).await;
    let tools = list_json["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert!(tools.iter().any(|t| t["name"] == "speak_on_speaker"));
    assert!(tools.iter().any(|t| t["name"] == "voice_status"));

    let call_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::AUTHORIZATION, "Bearer mcp-tok")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"voice_status","arguments":{}}}"#,
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(call_resp.status(), StatusCode::OK);
    let call_json = response_json(call_resp).await;
    assert_eq!(call_json["result"]["isError"], false);
    assert!(
        call_json["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("No active turns")
    );
}
