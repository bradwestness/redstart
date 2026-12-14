//! Round-trip, validation, and backwards-compatibility tests for Private Shell resume/close frames.

use redstart_protocol::{
    PtyClientHello, PtyCryptoError, PtyFrame, PtyHandshakeKeypair, PtyRole, PtyServerHello,
};

#[test]
fn session_token_and_close_frames_round_trip_over_aead() {
    let client_kp = PtyHandshakeKeypair::generate().expect("client kp");
    let server_kp = PtyHandshakeKeypair::generate().expect("server kp");
    let c_pub = client_kp.pub_key_b64();
    let c_salt = client_kp.salt_b64();
    let s_pub = server_kp.pub_key_b64();
    let s_salt = server_kp.salt_b64();

    let (mut client_cipher, c_fp) = client_kp
        .finish(PtyRole::Client, &s_pub, &s_salt)
        .expect("client finish");
    let (mut server_cipher, s_fp) = server_kp
        .finish(PtyRole::Server, &c_pub, &c_salt)
        .expect("server finish");
    assert_eq!(c_fp, s_fp);

    let token_frame = PtyFrame::SessionToken {
        session_id: "sid_abc123".to_owned(),
        resume_token: "tok_secret_xyz987".to_owned(),
    };
    let wire_tok = server_cipher.seal_frame(&token_frame).expect("seal token");
    let decoded_tok = client_cipher.open_frame(&wire_tok).expect("open token");
    assert_eq!(decoded_tok, token_frame);

    let wire_close = client_cipher
        .seal_frame(&PtyFrame::Close)
        .expect("seal close");
    let decoded_close = server_cipher.open_frame(&wire_close).expect("open close");
    assert_eq!(decoded_close, PtyFrame::Close);
}

#[test]
fn rejects_malformed_session_token_and_close_frames() {
    assert_eq!(
        PtyFrame::SessionToken {
            session_id: String::new(),
            resume_token: "abc".to_owned(),
        }
        .encode(),
        Err(PtyCryptoError::InvalidPlaintextFrame)
    );
    assert_eq!(
        PtyFrame::SessionToken {
            session_id: "sid".to_owned(),
            resume_token: "bad\ntoken".to_owned(),
        }
        .encode(),
        Err(PtyCryptoError::InvalidPlaintextFrame)
    );
    // Trailing payload on TAG_CLOSE (0x07) must be rejected.
    assert_eq!(
        PtyFrame::decode(&[0x07, 0x00]),
        Err(PtyCryptoError::InvalidPlaintextFrame)
    );
    // Truncated TAG_SESSION_TOKEN (0x06) must be rejected.
    assert_eq!(
        PtyFrame::decode(&[0x06, 0x00, 0x05, b'a', b'b']),
        Err(PtyCryptoError::InvalidPlaintextFrame)
    );
}

#[test]
fn client_and_server_hello_remain_backwards_compatible() {
    let kp = PtyHandshakeKeypair::generate().expect("kp");
    let fresh = kp.build_client_hello(100, 30, Some("/tmp".to_owned()));
    let fresh_json = serde_json::to_string(&fresh).expect("serialize fresh");
    assert!(!fresh_json.contains("resume_session_id"));
    assert!(!fresh_json.contains("resume_token"));

    let resume =
        kp.build_resume_client_hello(120, 40, None, "sid-1".to_owned(), "tok-1".to_owned());
    let resume_json = serde_json::to_string(&resume).expect("serialize resume");
    let parsed_resume: PtyClientHello =
        serde_json::from_str(&resume_json).expect("deserialize resume");
    assert_eq!(parsed_resume.resume_session_id.as_deref(), Some("sid-1"));
    assert_eq!(parsed_resume.resume_token.as_deref(), Some("tok-1"));

    // Legacy server_hello without `resumed` or `grace_secs` still deserializes cleanly.
    let legacy_server_json = r#"{
        "type": "server_hello",
        "v": 1,
        "pub_key": "AAA",
        "salt": "BBB",
        "shell": "bash",
        "cwd": "/tmp",
        "fingerprint": "1234-5678"
    }"#;
    let legacy: PtyServerHello =
        serde_json::from_str(legacy_server_json).expect("deserialize legacy server_hello");
    assert!(!legacy.resumed);
    assert_eq!(legacy.grace_secs, None);
}
