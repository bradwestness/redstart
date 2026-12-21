use super::Osc52QueryScrubber;

#[test]
fn preserves_utf8_prompts_containing_0x9d_and_0x9c_continuation_bytes() {
    let mut scrubber = Osc52QueryScrubber::new();
    // Starship `❯` (E2 9D AF), smart quote `”` (E2 80 9D), `❌` (E2 9D 8C), `❤️` (E2 9D A4), `東` (E6 9D B1)
    let input = "❯ echo ”❌❤️東”\r\n".as_bytes();
    let mut out = Vec::new();
    for chunk in input.chunks(1) {
        out.extend_from_slice(&scrubber.filter_chunk(chunk));
    }
    out.extend_from_slice(&scrubber.flush());
    assert_eq!(out, input);
}

#[test]
fn strips_osc52_queries_including_leading_zeros_double_esc_and_utf8_c1() {
    let mut scrubber = Osc52QueryScrubber::new();
    let mut input = Vec::new();
    input.extend_from_slice(b"A\x1b]52;c;?\x07");
    input.extend_from_slice(b"B\x1b]052;p;?\x1b\\");
    input.extend_from_slice(b"C\x1b]0;title\x1b\x1b]52;c;?\x07");
    input.extend_from_slice(b"D\x1b]52;c;?\xc2\x9c");
    input.extend_from_slice(b"E\xc2\x9d52;c;?\xc2\x9c");
    input.extend_from_slice(b"F\x1b]52;c;SGVsbG8=\x07G");

    let mut out = Vec::new();
    for chunk in input.chunks(1) {
        out.extend_from_slice(&scrubber.filter_chunk(chunk));
    }
    out.extend_from_slice(&scrubber.flush());
    assert_eq!(out, b"ABC\x1b]0;title\x1bDEF\x1b]52;c;SGVsbG8=\x07G");
}

#[test]
fn drains_oversized_osc52_without_leaking_tail_into_stdout() {
    let mut scrubber = Osc52QueryScrubber::new();
    let mut input = b"HEAD".to_vec();
    input.extend_from_slice(b"\x1b]52;c;");
    input.extend(std::iter::repeat_n(b'A', 5000));
    input.push(0x07);
    input.extend_from_slice(b"TAIL");

    let mut out = scrubber.filter_chunk(&input);
    out.extend_from_slice(&scrubber.flush());
    assert_eq!(out, b"HEADTAIL");
}

#[test]
fn blocks_round2_scrubber_bypass_payloads() {
    // 1. ESC + UTF-8 C1 OSC 0xC2 0x9D nested inside OSC 0.
    let mut s1 = Osc52QueryScrubber::new();
    let out1 = s1.filter_chunk(b"X\x1b]0;t\x1b\xc2\x9d52;c;?\x07Y");
    assert!(!out1.windows(6).any(|w| w == b"52;c;?"));

    // 2. Oversized OSC 0 ending in ESC ESC ] 52;c;? BEL.
    let mut s2 = Osc52QueryScrubber::new();
    let mut p2 = b"\x1b]0;".to_vec();
    p2.extend(std::iter::repeat_n(b'A', 4091));
    p2.extend_from_slice(b"\x1b\x1b]52;c;?\x07END");
    let mut out2 = s2.filter_chunk(&p2);
    out2.extend_from_slice(&s2.flush());
    assert!(!out2.windows(6).any(|w| w == b"52;c;?"));
    assert!(out2.ends_with(b"END"));

    // 3. >4096-byte leading-zero OSC 0000...52;c;? BEL.
    let mut s3 = Osc52QueryScrubber::new();
    let mut p3 = b"PRE\x1b]".to_vec();
    p3.extend(std::iter::repeat_n(b'0', 4096));
    p3.extend_from_slice(b"52;c;?\x07POST");
    let mut out3 = s3.filter_chunk(&p3);
    out3.extend_from_slice(&s3.flush());
    assert_eq!(out3, b"PREPOST");
}

#[test]
fn extracts_and_strips_osc_7501_across_chunk_boundaries_preserving_utf8() {
    use redstart_protocol::pty_status::PtyProgramStatus;

    let mut scrubber = Osc52QueryScrubber::new();
    let stream = b"prompt \xe2\x9d\xaf \x1b]7501;needs_input;Approve sudo\x07ok \x1b]07501;state=error;detail=fail\x1b\\done";
    let mut out = Vec::new();
    let mut events = Vec::new();
    for chunk in stream.chunks(5) {
        out.extend_from_slice(&scrubber.filter_chunk(chunk));
        events.extend(scrubber.take_status_events());
    }
    out.extend_from_slice(&scrubber.flush());
    events.extend(scrubber.take_status_events());

    assert_eq!(out, "prompt ❯ ok done".as_bytes());
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].status, PtyProgramStatus::NeedsInput);
    assert_eq!(events[0].detail.as_deref(), Some("Approve sudo"));
    assert_eq!(events[1].status, PtyProgramStatus::Error);
    assert_eq!(events[1].detail.as_deref(), Some("fail"));
}

#[test]
fn bounds_osc_buffer_on_repeated_0xc2_and_0x1b_floods() {
    let mut scrubber = Osc52QueryScrubber::new();
    let _ = scrubber.filter_chunk(b"\x1b]");
    for _ in 0..10_000 {
        let _ = scrubber.filter_chunk(&[0xC2]);
        assert!(
            scrubber.osc_buf.len() <= super::MAX_OSC_BUFFER_BYTES,
            "osc_buf grew past ceiling on repeated 0xC2: {}",
            scrubber.osc_buf.len()
        );
    }
    let _ = scrubber.filter_chunk(b"\x1b]");
    for _ in 0..5_000 {
        let _ = scrubber.filter_chunk(&[0x1B, 0xC2]);
        assert!(
            scrubber.osc_buf.len() <= super::MAX_OSC_BUFFER_BYTES,
            "osc_buf grew past ceiling on alternating 0x1B/0xC2: {}",
            scrubber.osc_buf.len()
        );
    }
    // Subsequent OSC 52 query must still be scrubbed cleanly after flood recovery.
    let mut tail = scrubber.filter_chunk(b"OK\x1b]52;c;?\x07END");
    tail.extend_from_slice(&scrubber.flush());
    assert!(!tail.windows(6).any(|w| w == b"52;c;?"));
    assert!(tail.ends_with(b"END"));
}

#[test]
fn preserves_multibyte_utf8_straddling_4096_byte_osc_boundary() {
    let mut scrubber = Osc52QueryScrubber::new();
    // Construct a non-52 OSC sequence whose 4096th byte is `0xE2` (lead byte of `❯` = E2 9D AF).
    let mut input = b"\x1b]0;".to_vec(); // 4 bytes
    input.extend(std::iter::repeat_n(b'a', super::MAX_OSC_BUFFER_BYTES - 5)); // total 4095 bytes
    input.extend_from_slice("❯ hello".as_bytes()); // byte 4096 = 0xE2, byte 4097 = 0x9D, byte 4098 = 0xAF
    input.push(0x07);
    input.extend_from_slice(b"TAIL");

    let mut out = Vec::new();
    for chunk in input.chunks(1) {
        out.extend_from_slice(&scrubber.filter_chunk(chunk));
    }
    out.extend_from_slice(&scrubber.flush());
    assert_eq!(
        out, input,
        "0x9D continuation byte at 4097 must not start C1 OSC"
    );
}

#[test]
fn oversized_osc52_terminating_with_st_at_4096_boundary_does_not_swallow_tail() {
    let mut scrubber = Osc52QueryScrubber::new();
    // Byte 4096 is ESC (0x1B), byte 4097 is `\` (ST), immediately followed by "AFTER".
    let mut input = b"PRE\x1b]52;c;".to_vec();
    input.extend(std::iter::repeat_n(b'A', super::MAX_OSC_BUFFER_BYTES - 8));
    input.extend_from_slice(b"\x1b\\AFTER");

    let mut out = scrubber.filter_chunk(&input);
    out.extend_from_slice(&scrubber.flush());
    assert_eq!(out, b"PREAFTER");
}
