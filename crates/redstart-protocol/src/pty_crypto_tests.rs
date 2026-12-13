use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::pty_crypto::{PtyHandshakeKeypair, PtyRole, derive_cipher_state_from_shared};
use crate::pty_frames::{
    PtyCryptoError, PtyFrame, clamp_pty_dimensions, is_secure_pty_url, sanitize_terminal_command,
};

#[test]
fn ecdh_round_trip_and_direction_isolation() {
    let client_kp = PtyHandshakeKeypair::generate().expect("client kp");
    let server_kp = PtyHandshakeKeypair::generate().expect("server kp");
    let c_hello = client_kp.build_client_hello(120, 40, Some("/tmp".to_owned()));
    let s_pub = server_kp.pub_key_b64();
    let s_salt = server_kp.salt_b64();

    let (mut client, c_fp) = client_kp
        .finish(PtyRole::Client, &s_pub, &s_salt)
        .expect("client finish");
    let (mut server, s_fp) = server_kp
        .finish(PtyRole::Server, &c_hello.pub_key, &c_hello.salt)
        .expect("server finish");
    assert_eq!(c_fp, s_fp);
    assert_eq!(c_fp.len(), 9);

    let wire_in = client
        .seal_frame(&PtyFrame::Data(b"ls -la\r".to_vec()))
        .expect("seal stdin");
    assert_eq!(
        server.open_frame(&wire_in).expect("open stdin"),
        PtyFrame::Data(b"ls -la\r".to_vec())
    );

    let wire_resize = client
        .seal_frame(&PtyFrame::Resize {
            cols: 132,
            rows: 43,
        })
        .expect("seal resize");
    assert_eq!(
        server.open_frame(&wire_resize).expect("open resize"),
        PtyFrame::Resize {
            cols: 132,
            rows: 43
        }
    );

    let wire_out = server
        .seal_frame(&PtyFrame::Data(b"hello world\r\n".to_vec()))
        .expect("seal stdout");
    assert_eq!(
        client.open_frame(&wire_out).expect("open stdout"),
        PtyFrame::Data(b"hello world\r\n".to_vec())
    );

    // Reflecting a client->server frame back to the client must fail.
    assert!(matches!(
        client.open_frame(&wire_in),
        Err(PtyCryptoError::SequenceMismatch { .. } | PtyCryptoError::DecryptFailed)
    ));
}

#[test]
fn replay_tamper_and_out_of_order_rejected() {
    let client_kp = PtyHandshakeKeypair::generate().expect("client kp");
    let server_kp = PtyHandshakeKeypair::generate().expect("server kp");
    let c_pub = client_kp.pub_key_b64();
    let c_salt = client_kp.salt_b64();
    let s_pub = server_kp.pub_key_b64();
    let s_salt = server_kp.salt_b64();

    let (mut client, _) = client_kp
        .finish(PtyRole::Client, &s_pub, &s_salt)
        .expect("client");
    let (mut server, _) = server_kp
        .finish(PtyRole::Server, &c_pub, &c_salt)
        .expect("server");

    let f0 = client
        .seal_frame(&PtyFrame::Data(b"first".to_vec()))
        .expect("f0");
    let f1 = client
        .seal_frame(&PtyFrame::Data(b"second".to_vec()))
        .expect("f1");

    assert_eq!(
        server.open_frame(&f1),
        Err(PtyCryptoError::SequenceMismatch {
            expected: 0,
            got: 1
        })
    );

    let mut tampered = f0.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    assert_eq!(
        server.open_frame(&tampered),
        Err(PtyCryptoError::DecryptFailed)
    );

    assert_eq!(
        server.open_frame(&f0).expect("f0 ok"),
        PtyFrame::Data(b"first".to_vec())
    );
    assert_eq!(
        server.open_frame(&f0),
        Err(PtyCryptoError::SequenceMismatch {
            expected: 1,
            got: 0
        })
    );
}

#[test]
fn deterministic_vector_for_webcrypto_interop() {
    let shared = [0x11u8; 32];
    let mut client_pub = [0x22u8; 65];
    client_pub[0] = 0x04;
    let mut server_pub = [0x33u8; 65];
    server_pub[0] = 0x04;
    let client_salt = [0x44u8; 32];
    let server_salt = [0x55u8; 32];

    let (mut client, fp_c) = derive_cipher_state_from_shared(
        PtyRole::Client,
        &shared,
        &client_pub,
        &server_pub,
        &client_salt,
        &server_salt,
    )
    .expect("client derive");
    let (mut server, fp_s) = derive_cipher_state_from_shared(
        PtyRole::Server,
        &shared,
        &client_pub,
        &server_pub,
        &client_salt,
        &server_salt,
    )
    .expect("server derive");
    assert_eq!(fp_c, fp_s);

    assert_eq!(fp_c, "1C10-0EEB");
    let wire = client
        .seal_frame(&PtyFrame::Data(b"echo secret".to_vec()))
        .expect("seal");
    let wire_b64 = BASE64.encode(&wire);
    // Pinned cross-implementation vector identical to `assets/ts/tests/pty_crypto.test.ts`.
    assert_eq!(wire_b64, "AAAAAAAAAACoMCQeEmcSV8lQHeZmxtPHj99KlEAaPlHkEc/c");
    assert_eq!(
        server.open_frame(&wire).expect("open"),
        PtyFrame::Data(b"echo secret".to_vec())
    );
    // Cross-check Exit & Keepalive framing too.
    let exit_wire = server
        .seal_frame(&PtyFrame::Exit { code: 42 })
        .expect("exit");
    assert_eq!(
        client.open_frame(&exit_wire).expect("open exit"),
        PtyFrame::Exit { code: 42 }
    );
    let ka_wire = client.seal_frame(&PtyFrame::Keepalive).expect("ka");
    assert_eq!(
        server.open_frame(&ka_wire).expect("open ka"),
        PtyFrame::Keepalive
    );
    let act_busy = server
        .seal_frame(&PtyFrame::Activity {
            process: Some("vim\n\x1b".to_owned()),
        })
        .expect("activity busy");
    assert_eq!(
        client.open_frame(&act_busy).expect("open activity busy"),
        PtyFrame::Activity {
            process: Some("vim".to_owned()),
        }
    );
    let act_idle = server
        .seal_frame(&PtyFrame::Activity { process: None })
        .expect("activity idle");
    assert_eq!(
        client.open_frame(&act_idle).expect("open activity idle"),
        PtyFrame::Activity { process: None }
    );
}

#[test]
fn sanitize_terminal_command_strips_controls_and_bidi() {
    assert_eq!(
        sanitize_terminal_command("  gh auth login\r\nrm -rf /\x1b[31m  "),
        Some("gh auth loginrm -rf /[31m".to_owned())
    );
    assert_eq!(
        sanitize_terminal_command("echo \u{202E}evil\u{2066}ok"),
        Some("echo evilok".to_owned())
    );
    assert_eq!(sanitize_terminal_command("\r\n\t\x03\x1b"), None);
    assert_eq!(clamp_pty_dimensions(1, 999), (10, 200));
}

#[test]
fn secure_pty_url_allows_wss_and_loopback_only() {
    assert!(is_secure_pty_url("wss://host.tailnet.ts.net/acp"));
    assert!(is_secure_pty_url("https://host.tailnet.ts.net"));
    assert!(is_secure_pty_url("ws://127.0.0.1:9123/acp"));
    assert!(is_secure_pty_url("ws://localhost:9123/acp"));
    assert!(is_secure_pty_url("ws://[::1]:9123/acp"));
    assert!(is_secure_pty_url("ws://127.0.0.42:9123/acp"));
    assert!(!is_secure_pty_url("ws://127.evil.example:9123/acp"));
    assert!(!is_secure_pty_url("ws://[::1]evil:9123/acp"));
    assert!(!is_secure_pty_url("ws://user@localhost:9123/acp"));
    assert!(!is_secure_pty_url("ws://192.168.1.42:9123/acp"));
    assert!(!is_secure_pty_url("http://100.64.0.10:9123"));
    assert!(!is_secure_pty_url("ws://10.0.2.2:9123/acp"));
}
