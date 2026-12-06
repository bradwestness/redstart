//! XML 1.0 entity decoding and SVG attribute-value safety validation helpers
//! shared by [`crate::render_svg_sanitize`].

const MAX_ATTR_VALUE_BYTES: usize = 8_192;

const URL_REF_ATTRS: &[&str] = &[
    "fill",
    "stroke",
    "clip-path",
    "mask",
    "marker-start",
    "marker-mid",
    "marker-end",
];

const BANNED_ATTR_SUBSTRINGS: &[&str] = &[
    "javascript:",
    "vbscript:",
    "data:",
    "http:",
    "https:",
    "//",
    "/*",
    "expression(",
    "image-set(",
    "-webkit-image-set(",
    "cross-fade(",
    "src(",
    "element(",
    "@import",
];

/// Returns `true` if `s` contains any disallowed XML 1.0 control character or noncharacter.
#[must_use]
pub(crate) fn has_disallowed_xml_char(s: &str) -> bool {
    s.chars().any(|ch| {
        (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
            || matches!(ch, '\u{FFFE}' | '\u{FFFF}')
    })
}

fn decode_numeric_entity(spec: &str) -> Option<char> {
    let (digits, radix) =
        if let Some(hex) = spec.strip_prefix('x').or_else(|| spec.strip_prefix('X')) {
            (hex, 16)
        } else {
            (spec, 10)
        };
    if digits.is_empty() || !digits.bytes().all(|b| char::from(b).is_digit(radix)) {
        return None;
    }
    let trimmed = digits.trim_start_matches('0');
    let code = if trimmed.is_empty() {
        0u32
    } else {
        u32::from_str_radix(trimmed, radix).ok()?
    };
    let ch = char::from_u32(code)?;
    (!ch.is_control() && !matches!(ch, '\u{FFFE}' | '\u{FFFF}')).then_some(ch)
}

/// Scans for the closing `;` of an XML entity reference after `&`, stopping
/// immediately on any character that cannot appear inside an entity reference.
///
/// Stopping on `&` guarantees strictly disjoint scans across consecutive `&`
/// characters, keeping [`decode_xml_entities`] O(N) on pathological inputs.
fn find_entity_semicolon(after_amp: &str) -> Option<usize> {
    for (idx, ch) in after_amp.char_indices() {
        if ch == ';' {
            return Some(idx);
        }
        if ch.is_whitespace() || matches!(ch, '<' | '>' | '&') {
            return None;
        }
    }
    None
}

/// Decodes predefined XML 1.0 entities and valid non-control numeric character references.
///
/// Rejects malformed or illegal XML 1.0 numeric character references (such as `&#0;`, control
/// codes, UTF-16 surrogates, or noncharacters). When `normalize_ws` is `true` (attribute values),
/// `\r` is rejected, `\n`/`\t` are normalized to ASCII spaces per XML 1.0 §3.3.3, and decoding
/// aborts early once output exceeds `MAX_ATTR_VALUE_BYTES`; otherwise `\r\n` and `\r` are
/// normalized to `\n` per XML 1.0 §2.11 so subsequent serialization via `xml_escape` never
/// drops or mutates characters after validation.
#[must_use]
pub(crate) fn decode_xml_entities(raw: &str, normalize_ws: bool) -> Option<String> {
    let cap = if normalize_ws {
        raw.len().min(MAX_ATTR_VALUE_BYTES)
    } else {
        raw.len()
    };
    let mut out = String::with_capacity(cap);
    let mut rest = raw;
    while !rest.is_empty() {
        if let Some(after_amp) = rest.strip_prefix('&') {
            if let Some(semi) = find_entity_semicolon(after_amp) {
                let ent = &after_amp[..semi];
                let decoded = match ent {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    s if s.starts_with('#') => Some(decode_numeric_entity(&s[1..])?),
                    _ => None,
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    if normalize_ws && out.len() > MAX_ATTR_VALUE_BYTES {
                        return None;
                    }
                    rest = &after_amp[semi + 1..];
                    continue;
                }
            }
            out.push('&');
            if normalize_ws && out.len() > MAX_ATTR_VALUE_BYTES {
                return None;
            }
            rest = after_amp;
            continue;
        }
        let ch = rest.chars().next()?;
        rest = &rest[ch.len_utf8()..];
        if ch == '\r' {
            if normalize_ws {
                return None;
            }
            if rest.starts_with('\n') {
                rest = &rest[1..];
            }
            out.push('\n');
        } else if normalize_ws && matches!(ch, '\n' | '\t') {
            out.push(' ');
        } else if (ch.is_control() && !matches!(ch, '\n' | '\t'))
            || matches!(ch, '\u{FFFE}' | '\u{FFFF}')
        {
            return None;
        } else {
            out.push(ch);
        }
        if normalize_ws && out.len() > MAX_ATTR_VALUE_BYTES {
            return None;
        }
    }
    Some(out)
}

fn is_safe_url_refs(low: &str) -> bool {
    let mut rest = low;
    while let Some(pos) = rest.find("url(") {
        let after = rest[pos + 4..].trim_start();
        let Some(close_rel) = after.find(')') else {
            return false;
        };
        let mut inner = after[..close_rel].trim();
        if let Some(s) = inner.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            inner = s;
        } else if let Some(s) = inner.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
            inner = s;
        }
        let Some(frag) = inner.strip_prefix('#') else {
            return false;
        };
        if frag.is_empty()
            || !frag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return false;
        }
        rest = &after[close_rel + 1..];
    }
    true
}

/// Validates a decoded, control-character-free SVG attribute value.
#[must_use]
pub(crate) fn is_safe_attr_value(attr_lower: &str, val: &str) -> bool {
    if val.len() > MAX_ATTR_VALUE_BYTES
        || val.contains('<')
        || val.contains('>')
        || val.contains('\\')
    {
        return false;
    }
    if attr_lower == "xmlns" {
        return val.trim() == "http://www.w3.org/2000/svg";
    }
    let low = val.to_ascii_lowercase();
    if BANNED_ATTR_SUBSTRINGS.iter().any(|bad| low.contains(bad)) {
        return false;
    }
    if low.contains("url(") && (!URL_REF_ATTRS.contains(&attr_lower) || !is_safe_url_refs(&low)) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_xml_entities_handles_standard_and_leading_zero_numeric_refs() {
        assert_eq!(
            decode_xml_entities("a&amp;b &lt;c&gt; &quot;d&quot; &apos;e&apos;", false).as_deref(),
            Some(r#"a&b <c> "d" 'e'"#)
        );
        assert_eq!(
            decode_xml_entities("&#x0000000000000075;&#0000000065;", false).as_deref(),
            Some("uA")
        );
        assert_eq!(
            decode_xml_entities("&unknown; &a<b>&amp;", false).as_deref(),
            Some("&unknown; &a<b>&")
        );
        assert!(decode_xml_entities("&#0;", false).is_none());
        assert!(decode_xml_entities("&#x110000;", false).is_none());
    }

    #[test]
    fn decode_xml_entities_is_linear_on_repeated_ampersands() {
        let amps = "&".repeat(65_536);
        let decoded = decode_xml_entities(&amps, false).expect("text ampersands");
        assert_eq!(decoded, amps);

        let mut amps_with_semi = "&".repeat(65_536);
        amps_with_semi.push(';');
        let decoded_semi = decode_xml_entities(&amps_with_semi, false).expect("trailing semi");
        assert_eq!(decoded_semi, amps_with_semi);

        // Oversized attribute values abort early once decoded length exceeds MAX_ATTR_VALUE_BYTES.
        assert!(decode_xml_entities(&amps, true).is_none());
        let exact_limit = "a".repeat(MAX_ATTR_VALUE_BYTES);
        assert_eq!(
            decode_xml_entities(&exact_limit, true).as_deref(),
            Some(exact_limit.as_str())
        );
        let over_limit = "a".repeat(MAX_ATTR_VALUE_BYTES + 1);
        assert!(decode_xml_entities(&over_limit, true).is_none());
    }
}
