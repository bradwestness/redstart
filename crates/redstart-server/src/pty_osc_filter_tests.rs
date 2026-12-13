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
