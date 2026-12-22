use redstart_protocol::pty_crypto::{PtyRole, derive_cipher_state_from_shared};
use redstart_protocol::virtual_display::{
    DisplayControlMode, DisplayInputEvent, DisplayPointerAction, DisplayReticle, HistoryDirection,
    MouseButton, VDISPLAY_MAX_HEIGHT, VDISPLAY_MAX_WIDTH, VDISPLAY_MIN_HEIGHT, VDISPLAY_MIN_WIDTH,
    VideoFrameFormat, VirtualDisplayError, VirtualDisplayFrame, VirtualDisplayHandshakeKeypair,
    VirtualDisplayRole, VirtualDisplaySessionSummary, clamp_coord, clamp_viewport_dimensions,
    derive_vdisplay_cipher_state_from_shared, sanitize_display_title, sanitize_key_name,
    sanitize_reticle_label, sanitize_type_text, validate_sandbox_url,
};

#[test]
fn validate_sandbox_url_allows_only_http_https_and_about_blank() {
    assert_eq!(validate_sandbox_url("about:blank").unwrap(), "about:blank");
    assert_eq!(
        validate_sandbox_url("  ABOUT:BLANK ").unwrap(),
        "about:blank"
    );
    assert_eq!(
        validate_sandbox_url("http://127.0.0.1:3000/app?x=1#top").unwrap(),
        "http://127.0.0.1:3000/app?x=1#top"
    );
    assert_eq!(
        validate_sandbox_url("HTTPS://example.com/docs").unwrap(),
        "https://example.com/docs"
    );
    assert_eq!(
        validate_sandbox_url("http://[::1]:8080/health").unwrap(),
        "http://[::1]:8080/health"
    );

    let blocked = [
        "",
        "   ",
        "file:///etc/passwd",
        "FILE:///C:/Windows/System32",
        "javascript:alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "chrome://settings",
        "chrome-extension://abcdef/index.html",
        "devtools://devtools/bundled/inspector.html",
        "view-source:https://example.com",
        "blob:https://example.com/123",
        "ftp://example.com/pub",
        "http://",
        "https:///missing-host",
        "http://user:pass@example.com/",
        "http://example.com\\evil.com/",
        "https://example.com/foo\nbar",
        "https://example.com/foo bar",
        "http://127.0.0.1:99999/",
        "http://[::1/bad",
    ];
    for url in blocked {
        assert!(
            matches!(
                validate_sandbox_url(url),
                Err(VirtualDisplayError::DisallowedUrl(_))
            ),
            "expected URL to be blocked: {url:?}"
        );
    }
}

#[test]
fn dimension_and_coord_clamping_handle_extremes() {
    assert_eq!(
        clamp_viewport_dimensions(10, 10),
        (VDISPLAY_MIN_WIDTH, VDISPLAY_MIN_HEIGHT)
    );
    assert_eq!(
        clamp_viewport_dimensions(9999, 9999),
        (VDISPLAY_MAX_WIDTH, VDISPLAY_MAX_HEIGHT)
    );
    assert_eq!(clamp_viewport_dimensions(1280, 800), (1280, 800));

    assert_eq!(clamp_coord(-5.0, 2000.0, 1280, 800), (0.0, 800.0));
    assert_eq!(clamp_coord(f64::NAN, f64::INFINITY, 1280, 800), (0.0, 0.0));
    assert_eq!(clamp_coord(640.5, 400.25, 1280, 800), (640.5, 400.25));
}

#[test]
fn sanitizers_strip_controls_and_bidi() {
    assert_eq!(sanitize_key_name("enter").as_deref(), Some("Enter"));
    assert_eq!(sanitize_key_name("ArrowDown").as_deref(), Some("ArrowDown"));
    assert_eq!(sanitize_key_name(" ").as_deref(), Some(" "));
    assert_eq!(sanitize_key_name("a").as_deref(), Some("a"));
    assert_eq!(sanitize_key_name("\x1b"), None);
    assert_eq!(sanitize_key_name("InvalidLongKeyName"), None);

    assert_eq!(
        sanitize_type_text("hello\x00\u{202E}\tworld\n!").as_deref(),
        Some("hello\tworld\n!")
    );
    assert_eq!(sanitize_type_text("\x00\x07"), None);

    assert_eq!(
        sanitize_reticle_label("  Click\u{202E} Login\n ").as_deref(),
        Some("Click Login")
    );
    assert_eq!(sanitize_display_title("My\x07 App\u{202E}"), "My App");
}

#[test]
fn e2ee_handshake_and_all_frame_variants_round_trip() {
    let client_kp = VirtualDisplayHandshakeKeypair::generate().unwrap();
    let server_kp = VirtualDisplayHandshakeKeypair::generate().unwrap();

    let c_hello = client_kp.build_client_hello("vd-1".to_owned(), Some(10), Some(75));
    let s_pub = server_kp.pub_key_b64();
    let s_salt = server_kp.salt_b64();

    let (mut client_cipher, c_fp) = client_kp
        .finish(VirtualDisplayRole::Client, &s_pub, &s_salt)
        .unwrap();
    let (mut server_cipher, s_fp) = server_kp
        .finish(VirtualDisplayRole::Server, &c_hello.pub_key, &c_hello.salt)
        .unwrap();
    assert_eq!(c_fp, s_fp);
    assert_eq!(c_fp.len(), 9);

    let summary = VirtualDisplaySessionSummary {
        id: "vd-1".to_owned(),
        backend: "chromium-cdp".to_owned(),
        url: "https://example.com".to_owned(),
        title: "Example".to_owned(),
        width: 1280,
        height: 800,
        control_mode: DisplayControlMode::AgentAutonomous,
        computer_use_enabled: true,
        viewer_count: 1,
        created_at_ms: 1_700_000_000_000,
        last_activity_ms: 1_700_000_001_000,
        takeover_reason: None,
    };

    let s2c_frames = vec![
        VirtualDisplayFrame::VideoFrame {
            format: VideoFrameFormat::Jpeg,
            width: 1280,
            height: 800,
            seq: 42,
            payload: vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10],
        },
        VirtualDisplayFrame::State { summary },
        VirtualDisplayFrame::Reticle(DisplayReticle {
            x: 320.0,
            y: 240.0,
            action: "click".to_owned(),
            label: Some("Submit".to_owned()),
            expires_ms: 1200,
        }),
        VirtualDisplayFrame::Keepalive,
        VirtualDisplayFrame::Error {
            message: "navigation failed".to_owned(),
        },
        VirtualDisplayFrame::Closed {
            reason: "closed by user".to_owned(),
        },
    ];

    for frame in s2c_frames {
        let wire = server_cipher.seal_frame(&frame).unwrap();
        let decoded = client_cipher.open_frame(&wire).unwrap();
        assert_eq!(decoded, frame);
    }

    let c2s_frames = vec![
        VirtualDisplayFrame::Input(DisplayInputEvent::Pointer {
            action: DisplayPointerAction::Click,
            x: 120.5,
            y: 88.25,
            button: MouseButton::Left,
        }),
        VirtualDisplayFrame::Input(DisplayInputEvent::Wheel {
            x: 120.0,
            y: 200.0,
            delta_x: 0.0,
            delta_y: 120.0,
        }),
        VirtualDisplayFrame::Input(DisplayInputEvent::Key {
            key: "Enter".to_owned(),
            down: true,
            shift: false,
            ctrl: false,
            alt: false,
            meta: false,
        }),
        VirtualDisplayFrame::Input(DisplayInputEvent::Text {
            text: "hello".to_owned(),
        }),
        VirtualDisplayFrame::Input(DisplayInputEvent::Navigate {
            url: "https://example.com".to_owned(),
        }),
        VirtualDisplayFrame::Input(DisplayInputEvent::History {
            direction: HistoryDirection::Reload,
        }),
        VirtualDisplayFrame::Control {
            mode: DisplayControlMode::HumanControl,
        },
        VirtualDisplayFrame::Resize {
            width: 1024,
            height: 768,
        },
    ];

    for frame in c2s_frames {
        let wire = client_cipher.seal_frame(&frame).unwrap();
        let decoded = server_cipher.open_frame(&wire).unwrap();
        assert_eq!(decoded, frame);
    }
}

#[test]
fn e2ee_rejects_replay_and_tampering_and_separates_domain_from_pty() {
    let shared = [0x42u8; 32];
    let mut c_pub = [0x11u8; 65];
    c_pub[0] = 0x04;
    let mut s_pub = [0x22u8; 65];
    s_pub[0] = 0x04;
    let c_salt = [0x33u8; 32];
    let s_salt = [0x44u8; 32];

    let (mut vd_client, vd_fp) = derive_vdisplay_cipher_state_from_shared(
        VirtualDisplayRole::Client,
        &shared,
        &c_pub,
        &s_pub,
        &c_salt,
        &s_salt,
    )
    .unwrap();
    let (mut vd_server, vd_fp_s) = derive_vdisplay_cipher_state_from_shared(
        VirtualDisplayRole::Server,
        &shared,
        &c_pub,
        &s_pub,
        &c_salt,
        &s_salt,
    )
    .unwrap();
    assert_eq!(vd_fp, vd_fp_s);

    // Must never collide with PTY transcript domain even with identical ECDH inputs!
    let (_pty_client, pty_fp) =
        derive_cipher_state_from_shared(PtyRole::Client, &shared, &c_pub, &s_pub, &c_salt, &s_salt)
            .unwrap();
    assert_ne!(vd_fp, pty_fp);

    let wire0 = vd_client
        .seal_frame(&VirtualDisplayFrame::Keepalive)
        .unwrap();
    // Tampering fails authentication without advancing sequence.
    let mut tampered = wire0.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    assert_eq!(
        vd_server.open_frame(&tampered),
        Err(VirtualDisplayError::DecryptFailed)
    );
    // Valid frame 0 still succeeds.
    assert_eq!(
        vd_server.open_frame(&wire0),
        Ok(VirtualDisplayFrame::Keepalive)
    );
    // Replaying frame 0 fails with sequence mismatch.
    assert_eq!(
        vd_server.open_frame(&wire0),
        Err(VirtualDisplayError::SequenceMismatch {
            expected: 1,
            got: 0
        })
    );
}
