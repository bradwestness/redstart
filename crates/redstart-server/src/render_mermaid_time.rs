use std::collections::HashMap;
use std::fmt::Write as _;

use crate::render_svg::{SvgPalette, scaled_svg_dims, truncate_label, usize_to_f64, xml_escape};

const MAX_GANTT_TASKS: usize = 48;
const MAX_GANTT_DURATION_DAYS: f64 = 36_500.0;
const MIN_ISO_DAY: i64 = -719_162; // 0001-01-01
const MAX_ISO_DAY: i64 = 2_932_896; // 9999-12-31
const MAX_TIMELINE_COLS: usize = 16;
const MAX_TIMELINE_EVENTS: usize = 8;
const MAX_JOURNEY_TASKS: usize = 36;

fn parse_iso_day(raw: &str) -> Option<i64> {
    let mut parts = raw.trim().split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if !(1900..=2200).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y_adj = y - i64::from(m <= 2);
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn format_iso_day(days: i64) -> String {
    let clamped = days.clamp(MIN_ISO_DAY, MAX_ISO_DAY);
    let z = clamped + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let yr = y + i64::from(m <= 2);
    format!("{yr:04}-{m:02}-{d:02}")
}

fn parse_duration_days(raw: &str) -> Option<f64> {
    let s = raw.trim();
    let days = if let Some(n) = s.strip_suffix('d') {
        n.parse::<f64>().ok()?
    } else if let Some(n) = s.strip_suffix('w') {
        n.parse::<f64>().ok()? * 7.0
    } else {
        let n = s.strip_suffix('h')?;
        let hours = n.parse::<f64>().ok()?;
        if !hours.is_finite() || hours < 0.0 {
            return None;
        }
        (hours / 24.0).max(0.25)
    };
    (days.is_finite() && (0.0..=MAX_GANTT_DURATION_DAYS).contains(&days)).then_some(days)
}

struct GanttTask {
    label: String,
    section_idx: usize,
    start: f64,
    end: f64,
    crit: bool,
    done: bool,
    milestone: bool,
}

fn parse_gantt(lines: &[&str]) -> (Option<String>, Vec<GanttTask>, bool) {
    let mut title = None;
    let mut section_idx = 0usize;
    let mut tasks = Vec::new();
    let mut end_by_id: HashMap<String, f64> = HashMap::new();
    let mut cursor = 0.0_f64;
    let mut uses_dates = false;

    for raw in lines {
        let line = raw.trim();
        if line.starts_with("dateFormat")
            || line.starts_with("axisFormat")
            || line.starts_with("excludes")
            || line.starts_with("todayMarker")
        {
            continue;
        }
        if let Some(t) = line.strip_prefix("title ") {
            title = Some(truncate_label(t, 48));
            continue;
        }
        if line.starts_with("section ") {
            section_idx += 1;
            continue;
        }
        let Some((name_raw, meta_raw)) = line.split_once(':') else {
            continue;
        };
        if tasks.len() >= MAX_GANTT_TASKS {
            break;
        }
        let (mut crit, mut done, mut milestone) = (false, false, false);
        let mut id: Option<String> = None;
        let mut start: Option<f64> = None;
        let mut dur: Option<f64> = None;
        let mut explicit_end: Option<f64> = None;
        for tok in meta_raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match tok {
                "crit" => crit = true,
                "done" => done = true,
                "active" => {}
                "milestone" => milestone = true,
                t if t.starts_with("after ") => {
                    let dep = t.trim_start_matches("after ").trim();
                    if let Some(&prev_end) = end_by_id.get(dep) {
                        start = Some(prev_end);
                    }
                }
                t if parse_iso_day(t).is_some() => {
                    let d = i64_to_f64(parse_iso_day(t).unwrap_or(0));
                    uses_dates = true;
                    if start.is_none() {
                        start = Some(d);
                    } else {
                        explicit_end = Some(d);
                    }
                }
                t if parse_duration_days(t).is_some() => {
                    dur = parse_duration_days(t);
                }
                t if id.is_none() => id = Some(t.to_owned()),
                _ => {}
            }
        }
        let s = start.unwrap_or(cursor);
        let e = if milestone {
            s
        } else if let Some(ed) = explicit_end {
            ed.max(s + 1.0)
        } else {
            s + dur.unwrap_or(3.0).max(0.5)
        };
        if !s.is_finite() || !e.is_finite() {
            continue;
        }
        cursor = e;
        if let Some(tid) = id {
            end_by_id.insert(tid, e);
        }
        tasks.push(GanttTask {
            label: truncate_label(name_raw, 28),
            section_idx,
            start: s,
            end: e,
            crit,
            done,
            milestone,
        });
    }
    (title, tasks, uses_dates)
}

fn i64_to_f64(v: i64) -> f64 {
    f64::from(i32::try_from(v).unwrap_or(0))
}

fn format_gantt_tick(val: f64, min_t: f64, uses_dates: bool) -> String {
    if uses_dates {
        let rounded = if val.is_finite() {
            val.round().clamp(-719_162.0, 2_932_896.0)
        } else {
            0.0
        };
        #[allow(clippy::cast_possible_truncation)]
        format_iso_day(rounded as i64)
    } else {
        let delta = val - min_t;
        if delta.is_finite() {
            format!("D{delta:.0}")
        } else {
            "D0".to_owned()
        }
    }
}

/// Parses and renders a Mermaid `gantt` chart block to SVG.
#[must_use]
pub fn render_gantt_svg(lines: &[&str], pal: SvgPalette) -> Option<String> {
    let (title, tasks, uses_dates) = parse_gantt(lines);
    if tasks.is_empty() {
        return None;
    }
    let min_t = tasks.iter().map(|t| t.start).fold(f64::INFINITY, f64::min);
    let max_t = tasks
        .iter()
        .map(|t| t.end)
        .fold(f64::NEG_INFINITY, f64::max)
        .max(min_t + 1.0);
    let span = (max_t - min_t).max(1.0);
    if !min_t.is_finite() || !max_t.is_finite() || !span.is_finite() {
        return None;
    }

    let (label_w, chart_w, pad_r, pad_t, row_h) = (176.0_f64, 520.0_f64, 28.0_f64, 48.0_f64, 30.0);
    let total_w = label_w + chart_w + pad_r;
    let total_h = pad_t + usize_to_f64(tasks.len()) * row_h + 36.0;
    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 1280.0, 1200.0);
    let colors = pal.series_colors();
    let x_of = |v: f64| {
        let ratio = (v - min_t) / span;
        let safe_ratio = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        label_w + safe_ratio * chart_w
    };

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid Gantt chart"><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#
    );
    if let Some(t) = &title {
        let _ = write!(
            svg,
            r#"<text x="{:.1}" y="24" text-anchor="middle" font-size="14.5" font-weight="700" fill="{}">{}</text>"#,
            total_w * 0.5,
            pal.text,
            xml_escape(t),
        );
    }
    for tick in 0..=4 {
        let frac = usize_to_f64(tick) / 4.0;
        let x = label_w + frac * chart_w;
        let tick_lbl = format_gantt_tick(min_t + span * frac, min_t, uses_dates);
        let _ = write!(
            svg,
            r#"<line x1="{x:.1}" y1="{pad_t:.1}" x2="{x:.1}" y2="{:.1}" stroke="{}" stroke-width="1" stroke-dasharray="3 3"/><text x="{x:.1}" y="{:.1}" text-anchor="middle" font-size="10.5" fill="{}">{}</text>"#,
            total_h - 24.0,
            pal.border,
            total_h - 8.0,
            pal.muted,
            xml_escape(&tick_lbl),
        );
    }
    for (i, t) in tasks.iter().enumerate() {
        let y = pad_t + usize_to_f64(i) * row_h;
        let _ = write!(
            svg,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="end" font-size="11.5" fill="{}">{}</text>"#,
            label_w - 10.0,
            y + 18.0,
            pal.text,
            xml_escape(&t.label),
        );
        let fill = if t.crit {
            "#ef4444"
        } else if t.done {
            pal.border
        } else {
            colors[t.section_idx % colors.len()]
        };
        let sx = x_of(t.start);
        if t.milestone {
            let cy = y + 14.0;
            let _ = write!(
                svg,
                r#"<polygon points="{sx:.1},{:.1} {:.1},{cy:.1} {sx:.1},{:.1} {:.1},{cy:.1}" fill="{}" stroke="{}" stroke-width="1.5"/>"#,
                cy - 7.0,
                sx + 7.0,
                cy + 7.0,
                sx - 7.0,
                pal.accent,
                pal.bg,
            );
        } else {
            let ex = x_of(t.end);
            let bw = (ex - sx).max(8.0);
            let _ = write!(
                svg,
                r#"<rect x="{sx:.1}" y="{:.1}" width="{bw:.1}" height="18" rx="4" fill="{fill}" fill-opacity="0.88"/>"#,
                y + 5.0,
            );
        }
    }
    svg.push_str("</g></svg>");
    Some(svg)
}

/// Parses and renders a Mermaid `timeline` diagram block to SVG.
#[must_use]
pub fn render_timeline_svg(lines: &[&str], pal: SvgPalette) -> Option<String> {
    let mut title = None;
    let mut section = 0usize;
    let mut cols: Vec<(String, usize, Vec<String>)> = Vec::new();

    for raw in lines {
        let line = raw.trim();
        if let Some(t) = line.strip_prefix("title ") {
            title = Some(truncate_label(t, 48));
            continue;
        }
        if line.starts_with("section ") {
            section += 1;
            continue;
        }
        if let Some(ev) = line.strip_prefix(':') {
            if let Some(last) = cols.last_mut()
                && last.2.len() < MAX_TIMELINE_EVENTS
            {
                last.2.push(truncate_label(ev, 24));
            }
            continue;
        }
        if cols.len() >= MAX_TIMELINE_COLS {
            continue;
        }
        let mut parts = line.split(':').map(str::trim).filter(|s| !s.is_empty());
        if let Some(period) = parts.next() {
            let events: Vec<String> = parts
                .take(MAX_TIMELINE_EVENTS)
                .map(|e| truncate_label(e, 24))
                .collect();
            cols.push((truncate_label(period, 18), section, events));
        }
    }
    if cols.is_empty() {
        return None;
    }

    let max_ev = cols.iter().map(|c| c.2.len()).max().unwrap_or(1).max(1);
    let (col_w, gap, pad_x, rail_y) = (152.0_f64, 18.0_f64, 24.0_f64, 72.0_f64);
    let total_w =
        pad_x * 2.0 + usize_to_f64(cols.len()) * col_w + usize_to_f64(cols.len() - 1) * gap;
    let total_h = rail_y + 28.0 + usize_to_f64(max_ev) * 38.0 + 20.0;
    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 1400.0, 1000.0);
    let colors = pal.series_colors();

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid timeline diagram"><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#
    );
    if let Some(t) = &title {
        let _ = write!(
            svg,
            r#"<text x="{:.1}" y="24" text-anchor="middle" font-size="14.5" font-weight="700" fill="{}">{}</text>"#,
            total_w * 0.5,
            pal.text,
            xml_escape(t),
        );
    }
    let _ = write!(
        svg,
        r#"<line x1="{:.1}" y1="{rail_y:.1}" x2="{:.1}" y2="{rail_y:.1}" stroke="{}" stroke-width="2.5"/>"#,
        pad_x + col_w * 0.5,
        total_w - pad_x - col_w * 0.5,
        pal.border,
    );
    for (i, (period, sec, events)) in cols.iter().enumerate() {
        let x = pad_x + usize_to_f64(i) * (col_w + gap);
        let cx = x + col_w * 0.5;
        let color = colors[*sec % colors.len()];
        let _ = write!(
            svg,
            r#"<rect x="{:.1}" y="38" width="{:.1}" height="24" rx="12" fill="{color}" fill-opacity="0.18" stroke="{color}" stroke-width="1.3"/><text x="{cx:.1}" y="54" text-anchor="middle" font-size="12" font-weight="700" fill="{}">{}</text><circle cx="{cx:.1}" cy="{rail_y:.1}" r="5.5" fill="{color}" stroke="{}" stroke-width="2"/>"#,
            x + 10.0,
            col_w - 20.0,
            pal.text,
            xml_escape(period),
            pal.bg,
        );
        for (ei, ev) in events.iter().enumerate() {
            let ey = rail_y + 22.0 + usize_to_f64(ei) * 38.0;
            let _ = write!(
                svg,
                r#"<rect x="{x:.1}" y="{ey:.1}" width="{col_w:.1}" height="30" rx="6" fill="{}" stroke="{}" stroke-width="1.2"/><text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="11.5" fill="{}">{}</text>"#,
                pal.surface,
                pal.border,
                ey + 19.0,
                pal.text,
                xml_escape(ev),
            );
        }
    }
    svg.push_str("</g></svg>");
    Some(svg)
}

/// Parses and renders a Mermaid user `journey` diagram block to SVG.
#[must_use]
pub fn render_journey_svg(lines: &[&str], pal: SvgPalette) -> Option<String> {
    let mut title = None;
    let mut section = String::new();
    let mut tasks: Vec<(String, String, u8, String)> = Vec::new();

    for raw in lines {
        let line = raw.trim();
        if let Some(t) = line.strip_prefix("title ") {
            title = Some(truncate_label(t, 48));
        } else if let Some(s) = line.strip_prefix("section ") {
            section = truncate_label(s, 22);
        } else if tasks.len() < MAX_JOURNEY_TASKS {
            let mut parts = line.split(':').map(str::trim);
            if let (Some(name), Some(score_s)) = (parts.next(), parts.next())
                && let Ok(score) = score_s.parse::<u8>()
            {
                let actors = truncate_label(parts.next().unwrap_or(""), 20);
                tasks.push((
                    section.clone(),
                    truncate_label(name, 22),
                    score.clamp(1, 5),
                    actors,
                ));
            }
        }
    }
    if tasks.is_empty() {
        return None;
    }

    let (card_w, gap, pad_x, top_y, track_h) = (138.0_f64, 14.0_f64, 24.0_f64, 48.0_f64, 150.0_f64);
    let total_w =
        pad_x * 2.0 + usize_to_f64(tasks.len()) * card_w + usize_to_f64(tasks.len() - 1) * gap;
    let total_h = top_y + track_h + 44.0;
    let (dw, dh, vbw, vbh) = scaled_svg_dims(total_w, total_h, 1400.0, 900.0);
    let score_colors = ["#ef4444", "#f97316", "#eab308", "#22c55e", "#10b981"];

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{dw}" height="{dh}" viewBox="0 0 {vbw} {vbh}" role="img" aria-label="Mermaid user journey diagram"><g font-family="-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif">"#
    );
    if let Some(t) = &title {
        let _ = write!(
            svg,
            r#"<text x="{:.1}" y="24" text-anchor="middle" font-size="14.5" font-weight="700" fill="{}">{}</text>"#,
            total_w * 0.5,
            pal.text,
            xml_escape(t),
        );
    }
    let mut poly = String::new();
    for (i, (sec, name, score, actors)) in tasks.iter().enumerate() {
        let x = pad_x + usize_to_f64(i) * (card_w + gap);
        let cx = x + card_w * 0.5;
        let cy = top_y + track_h - (f64::from(*score - 1) / 4.0) * (track_h - 68.0) - 24.0;
        let color = score_colors[usize::from(*score - 1)];
        if !poly.is_empty() {
            poly.push(' ');
        }
        let _ = write!(poly, "{cx:.1},{cy:.1}");
        let _ = write!(
            svg,
            r#"<rect x="{x:.1}" y="{top_y:.1}" width="{card_w:.1}" height="{track_h:.1}" rx="8" fill="{}" stroke="{}" stroke-width="1.2"/><text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="10.5" fill="{}">{}</text><text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="11.5" font-weight="600" fill="{}">{}</text><text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="10" fill="{}">{}</text>"#,
            pal.surface,
            pal.border,
            top_y + 16.0,
            pal.muted,
            xml_escape(sec),
            top_y + track_h + 18.0,
            pal.text,
            xml_escape(name),
            top_y + track_h + 33.0,
            pal.muted,
            xml_escape(actors),
        );
        let _ = write!(
            svg,
            r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="11" fill="{color}"/><text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="11" font-weight="700" fill="#ffffff">{score}</text>"##,
            cy + 4.0,
        );
    }
    let _ = write!(
        svg,
        r#"<polyline points="{poly}" fill="none" stroke="{}" stroke-width="1.6" stroke-dasharray="4 3" stroke-opacity="0.6"/>"#,
        pal.muted,
    );
    svg.push_str("</g></svg>");
    Some(svg)
}
