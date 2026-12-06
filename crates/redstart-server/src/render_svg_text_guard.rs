//! Inherited SVG `font-size`, `stroke`, `stroke-width`, and `<text>`/`<tspan>` coordinate
//! guards shared by [`crate::render_svg_guard`] and [`crate::render_svg_sanitize`].
//!
//! Prevents compounded relative `font-size` (`em`/`ex`/`%`/keywords) and stroked `<text>`
//! with extreme sizes, widths, or offsets from triggering `tiny-skia`'s `PathStroker`
//! ULP exhaustion inside `usvg::Tree::from_str` before post-parse tree guards run.

const MAX_RASTER_FONT_SIZE_PX: f64 = 512.0;
const MAX_STROKED_TEXT_FONT_SIZE_PX: f64 = 256.0;
const MAX_STROKED_TEXT_STROKE_WIDTH_PX: f64 = 64.0;
const MAX_STROKED_TEXT_COORD_PX: f64 = 16_384.0;
const MAX_STROKED_TEXT_SPACING_PX: f64 = 64.0;
const MAX_STROKED_TEXT_LENGTH_PX: f64 = 4_096.0;
const DEFAULT_DPI: f64 = 96.0;
const DEFAULT_FONT_SIZE_PX: f64 = 12.0;

#[derive(Clone, Copy)]
enum LengthUnit {
    Px,
    Pt,
    Pc,
    In,
    Cm,
    Mm,
    Em,
    Ex,
    Percent,
}

#[derive(Clone, Copy)]
struct SvgLength {
    value: f64,
    unit: LengthUnit,
}

fn parse_svg_length(raw: &str) -> Option<SvgLength> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (num_str, unit) = if let Some(prefix) = s.strip_suffix('%') {
        (prefix, LengthUnit::Percent)
    } else if s.len() >= 2 && s.is_char_boundary(s.len() - 2) {
        let (prefix, suffix) = s.split_at(s.len() - 2);
        match suffix.to_ascii_lowercase().as_str() {
            "px" => (prefix, LengthUnit::Px),
            "pt" => (prefix, LengthUnit::Pt),
            "pc" => (prefix, LengthUnit::Pc),
            "in" => (prefix, LengthUnit::In),
            "cm" => (prefix, LengthUnit::Cm),
            "mm" => (prefix, LengthUnit::Mm),
            "em" => (prefix, LengthUnit::Em),
            "ex" => (prefix, LengthUnit::Ex),
            _ => (s, LengthUnit::Px),
        }
    } else {
        (s, LengthUnit::Px)
    };
    let value = num_str.trim().parse::<f64>().ok()?;
    value.is_finite().then_some(SvgLength { value, unit })
}

fn resolve_non_percent_length(len: SvgLength, font_size_px: f64) -> Option<f64> {
    let px = match len.unit {
        LengthUnit::Px => len.value,
        LengthUnit::Pt => len.value * DEFAULT_DPI / 72.0,
        LengthUnit::Pc => len.value * DEFAULT_DPI / 6.0,
        LengthUnit::In => len.value * DEFAULT_DPI,
        LengthUnit::Cm => len.value * DEFAULT_DPI / 2.54,
        LengthUnit::Mm => len.value * DEFAULT_DPI / 25.4,
        LengthUnit::Em => len.value * font_size_px,
        LengthUnit::Ex => len.value * font_size_px * 0.5,
        LengthUnit::Percent => return None,
    };
    px.is_finite().then_some(px)
}

fn resolve_font_size(raw: &str, parent_font_size_px: f64) -> Option<f64> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("inherit") {
        return Some(parent_font_size_px);
    }
    let resolved = match s.to_ascii_lowercase().as_str() {
        "xx-small" => parent_font_size_px * 1.2_f64.powi(-3),
        "x-small" => parent_font_size_px * 1.2_f64.powi(-2),
        "small" | "smaller" => parent_font_size_px * 1.2_f64.powi(-1),
        "medium" => parent_font_size_px,
        "large" | "larger" => parent_font_size_px * 1.2,
        "x-large" => parent_font_size_px * 1.2_f64.powi(2),
        "xx-large" => parent_font_size_px * 1.2_f64.powi(3),
        _ => {
            let len = parse_svg_length(s)?;
            match len.unit {
                LengthUnit::Percent => len.value * parent_font_size_px * 0.01,
                _ => resolve_non_percent_length(len, parent_font_size_px)?,
            }
        }
    };
    (resolved.is_finite() && (0.0..=MAX_RASTER_FONT_SIZE_PX).contains(&resolved))
        .then_some(resolved)
}

pub(crate) fn is_text_style_attr(attr_lower: &str) -> bool {
    matches!(
        attr_lower,
        "font-size"
            | "stroke"
            | "stroke-width"
            | "letter-spacing"
            | "word-spacing"
            | "baseline-shift"
            | "x"
            | "y"
            | "dx"
            | "dy"
            | "textlength"
    )
}

#[derive(Default)]
pub(crate) struct TextTagAttrs {
    font_size: Option<String>,
    stroke: Option<String>,
    stroke_width: Option<String>,
    letter_spacing: Option<String>,
    word_spacing: Option<String>,
    baseline_shift: Option<String>,
    x: Option<String>,
    y: Option<String>,
    dx: Option<String>,
    dy: Option<String>,
    text_length: Option<String>,
}

impl TextTagAttrs {
    pub(crate) fn record(&mut self, attr_lower: &str, decoded_val: &str) {
        match attr_lower {
            "font-size" => self.font_size = Some(decoded_val.to_owned()),
            "stroke" => self.stroke = Some(decoded_val.to_owned()),
            "stroke-width" => self.stroke_width = Some(decoded_val.to_owned()),
            "letter-spacing" => self.letter_spacing = Some(decoded_val.to_owned()),
            "word-spacing" => self.word_spacing = Some(decoded_val.to_owned()),
            "baseline-shift" => self.baseline_shift = Some(decoded_val.to_owned()),
            "x" => self.x = Some(decoded_val.to_owned()),
            "y" => self.y = Some(decoded_val.to_owned()),
            "dx" => self.dx = Some(decoded_val.to_owned()),
            "dy" => self.dy = Some(decoded_val.to_owned()),
            "textlength" => self.text_length = Some(decoded_val.to_owned()),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Default)]
enum InheritedLength {
    #[default]
    Default,
    Length(SvgLength),
    Invalid,
}

#[derive(Clone, Copy)]
struct TextStyleFrame {
    font_size_px: f64,
    has_stroke: bool,
    stroke_width: InheritedLength,
    letter_spacing: InheritedLength,
    word_spacing: InheritedLength,
    baseline_shift: InheritedLength,
    text_pos_unsafe: bool,
    cumulative_dx_dy: f64,
}

impl Default for TextStyleFrame {
    fn default() -> Self {
        Self {
            font_size_px: DEFAULT_FONT_SIZE_PX,
            has_stroke: false,
            stroke_width: InheritedLength::Default,
            letter_spacing: InheritedLength::Default,
            word_spacing: InheritedLength::Default,
            baseline_shift: InheritedLength::Default,
            text_pos_unsafe: false,
            cumulative_dx_dy: 0.0,
        }
    }
}

fn check_length_list(raw: &str, font_size_px: f64, sum_abs: bool) -> Option<f64> {
    let mut acc = 0.0_f64;
    for tok in raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
    {
        let len = parse_svg_length(tok)?;
        let px = resolve_non_percent_length(len, font_size_px)?.abs();
        if px > MAX_STROKED_TEXT_COORD_PX {
            return None;
        }
        if sum_abs {
            acc += px;
            if !acc.is_finite() || acc > MAX_STROKED_TEXT_COORD_PX {
                return None;
            }
        }
    }
    Some(acc)
}

fn apply_spacing_attr(raw: &str, reset_keywords: &[&str], slot: &mut InheritedLength) {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("inherit") {
        return;
    }
    if reset_keywords.iter().any(|k| s.eq_ignore_ascii_case(k)) {
        *slot = InheritedLength::Default;
        return;
    }
    *slot = parse_svg_length(s).map_or(InheritedLength::Invalid, InheritedLength::Length);
}

fn apply_text_positioning(frame: &mut TextStyleFrame, attrs: &TextTagAttrs) {
    for pos in [attrs.x.as_deref(), attrs.y.as_deref()]
        .into_iter()
        .flatten()
    {
        if check_length_list(pos, frame.font_size_px, false).is_none() {
            frame.text_pos_unsafe = true;
        }
    }
    for delta in [attrs.dx.as_deref(), attrs.dy.as_deref()]
        .into_iter()
        .flatten()
    {
        match check_length_list(delta, frame.font_size_px, true) {
            Some(sum) => {
                frame.cumulative_dx_dy += sum;
                if !frame.cumulative_dx_dy.is_finite()
                    || frame.cumulative_dx_dy > MAX_STROKED_TEXT_COORD_PX
                {
                    frame.text_pos_unsafe = true;
                }
            }
            None => frame.text_pos_unsafe = true,
        }
    }
    if let Some(ref tl) = attrs.text_length
        && parse_svg_length(tl)
            .and_then(|l| resolve_non_percent_length(l, frame.font_size_px))
            .is_none_or(|v| !(0.0..=MAX_STROKED_TEXT_LENGTH_PX).contains(&v))
    {
        frame.text_pos_unsafe = true;
    }
}

fn validate_inherited_spacing(spec: InheritedLength, font_size_px: f64, max_abs: f64) -> bool {
    match spec {
        InheritedLength::Default => true,
        InheritedLength::Invalid => false,
        InheritedLength::Length(len) => {
            resolve_non_percent_length(len, font_size_px).is_some_and(|v| v.abs() <= max_abs)
        }
    }
}

fn validate_stroked_text_frame(frame: &TextStyleFrame) -> bool {
    if frame.font_size_px > MAX_STROKED_TEXT_FONT_SIZE_PX || frame.text_pos_unsafe {
        return false;
    }
    let sw_ok = match frame.stroke_width {
        InheritedLength::Default => true,
        InheritedLength::Invalid => false,
        InheritedLength::Length(len) => resolve_non_percent_length(len, frame.font_size_px)
            .is_some_and(|sw| (0.0..=MAX_STROKED_TEXT_STROKE_WIDTH_PX).contains(&sw)),
    };
    sw_ok
        && validate_inherited_spacing(
            frame.letter_spacing,
            frame.font_size_px,
            MAX_STROKED_TEXT_SPACING_PX,
        )
        && validate_inherited_spacing(
            frame.word_spacing,
            frame.font_size_px,
            MAX_STROKED_TEXT_SPACING_PX,
        )
        && validate_inherited_spacing(
            frame.baseline_shift,
            frame.font_size_px,
            MAX_STROKED_TEXT_FONT_SIZE_PX,
        )
}

/// Tracks inherited `font-size`, `stroke`, `stroke-width`, and text positioning/spacing
/// across the XML element stack.
#[derive(Default)]
pub(crate) struct TextStyleGuard {
    frames: Vec<TextStyleFrame>,
}

impl TextStyleGuard {
    pub(crate) fn enter_tag(
        &mut self,
        tag_lower: &str,
        attrs: &TextTagAttrs,
        self_closing: bool,
    ) -> bool {
        let mut frame = self.frames.last().copied().unwrap_or_default();
        if let Some(ref fs) = attrs.font_size {
            let Some(resolved) = resolve_font_size(fs, frame.font_size_px) else {
                return false;
            };
            frame.font_size_px = resolved;
        }
        if let Some(ref st) = attrs.stroke {
            let trimmed = st.trim();
            if trimmed.eq_ignore_ascii_case("none") {
                frame.has_stroke = false;
            } else if !trimmed.eq_ignore_ascii_case("inherit") {
                frame.has_stroke = true;
            }
        }
        if let Some(ref sw) = attrs.stroke_width {
            let trimmed = sw.trim();
            if !trimmed.eq_ignore_ascii_case("inherit") {
                frame.stroke_width = match parse_svg_length(trimmed) {
                    Some(len) if len.value >= 0.0 => InheritedLength::Length(len),
                    _ => InheritedLength::Invalid,
                };
            }
        }
        if let Some(ref ls) = attrs.letter_spacing {
            apply_spacing_attr(ls, &["normal"], &mut frame.letter_spacing);
        }
        if let Some(ref ws) = attrs.word_spacing {
            apply_spacing_attr(ws, &["normal"], &mut frame.word_spacing);
        }
        if let Some(ref bs) = attrs.baseline_shift {
            apply_spacing_attr(bs, &["baseline", "sub", "super"], &mut frame.baseline_shift);
        }
        if matches!(tag_lower, "text" | "tspan") {
            apply_text_positioning(&mut frame, attrs);
            if frame.has_stroke && !validate_stroked_text_frame(&frame) {
                return false;
            }
        }
        if !self_closing {
            self.frames.push(frame);
        }
        true
    }

    pub(crate) fn pop_tag(&mut self) {
        self.frames.pop();
    }

    pub(crate) fn current_has_stroke(&self) -> bool {
        self.frames.last().is_some_and(|f| f.has_stroke)
    }
}
