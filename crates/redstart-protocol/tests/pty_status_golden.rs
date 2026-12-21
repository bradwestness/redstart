use redstart_protocol::pty_status::{PtyProgramStatus, parse_osc_7501_payload, sanitize_pty_label};
use redstart_protocol::{PtyFrame, SERVER_CAPABILITIES};
use serde::Deserialize;

#[derive(Deserialize)]
struct GoldenFixture {
    osc7501_cases: Vec<OscCase>,
    program_status_frames: Vec<FrameCase>,
    label_cases: Vec<LabelCase>,
}

#[derive(Deserialize)]
struct OscCase {
    payload: String,
    status: Option<String>,
    detail: Option<String>,
    needs_attention: bool,
}

#[derive(Deserialize)]
struct FrameCase {
    status: Option<String>,
    detail: Option<String>,
    wire_hex: String,
}

#[derive(Deserialize)]
struct LabelCase {
    raw: String,
    expected: Option<String>,
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[test]
fn pty_status_golden_contracts_match_rust() {
    let fixture: GoldenFixture =
        serde_json::from_str(include_str!("fixtures/pty_status_golden.json"))
            .expect("valid pty_status_golden.json");

    assert!(SERVER_CAPABILITIES.contains(&"pty_multi_tab_osc7501"));

    for case in fixture.osc7501_cases {
        let parsed = parse_osc_7501_payload(case.payload.as_bytes());
        match case.status.as_deref() {
            Some(expected_status) => {
                let got = parsed.expect("expected valid OSC 7501 status");
                assert_eq!(
                    got.status.as_str(),
                    expected_status,
                    "payload={}",
                    case.payload
                );
                assert_eq!(got.detail, case.detail, "payload={}", case.payload);
                assert_eq!(got.status.needs_attention(), case.needs_attention);
            }
            None => {
                assert!(
                    parsed.is_none(),
                    "expected None for payload={}",
                    case.payload
                );
            }
        }
    }

    for frame_case in fixture.program_status_frames {
        let status = frame_case
            .status
            .as_deref()
            .map(|s| PtyProgramStatus::parse_str(s).expect("valid status"));
        let frame = PtyFrame::ProgramStatus {
            status,
            detail: frame_case.detail.clone(),
        };
        let encoded = frame.encode().expect("encode program status frame");
        assert_eq!(hex_encode(&encoded), frame_case.wire_hex);
        let decoded = PtyFrame::decode(&encoded).expect("decode program status frame");
        assert_eq!(decoded, frame);
    }

    for lbl in fixture.label_cases {
        assert_eq!(sanitize_pty_label(&lbl.raw), lbl.expected);
    }
}
