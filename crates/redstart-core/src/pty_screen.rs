//! Pure-Rust VT100 terminal screen snapshot extraction for `UniFFI` clients.

use std::num::NonZeroU16;

use redstart_protocol::clamp_pty_dimensions;

pub(crate) const DEFAULT_PTY_SCROLLBACK_LINES: usize = 2000;
const MAX_PTY_TITLE_CHARS: usize = 256;

/// Terminal cell foreground or background color exported across `UniFFI`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PtyColor {
    Default,
    Indexed { idx: u8 },
    Rgb { r: u8, g: u8, b: u8 },
}

/// Run-length merged span of cells sharing identical visual attributes on a terminal row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
#[allow(clippy::struct_excessive_bools)]
pub struct PtySpan {
    pub text: String,
    pub fg: PtyColor,
    pub bg: PtyColor,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub is_cursor: bool,
}

/// A single visible terminal row composed of styled `PtySpan` runs.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PtyRow {
    pub spans: Vec<PtySpan>,
}

/// Immutable snapshot of the visible terminal grid and cursor state for UI rendering.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PtyScreenSnapshot {
    pub cols: u16,
    pub rows: u16,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub cursor_visible: bool,
    pub alternate_screen: bool,
    pub title: String,
    pub scrollback_len: u32,
    pub scrollback_offset: u32,
    pub lines: Vec<PtyRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
struct CellStyle {
    fg: PtyColor,
    bg: PtyColor,
    bold: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
}

impl CellStyle {
    const DEFAULT: Self = Self {
        fg: PtyColor::Default,
        bg: PtyColor::Default,
        bold: false,
        italic: false,
        underline: false,
        inverse: false,
    };

    fn from_cell(cell: &vt100::Cell) -> Self {
        Self {
            fg: map_color(cell.fgcolor()),
            bg: map_color(cell.bgcolor()),
            bold: cell.bold(),
            italic: cell.italic(),
            underline: cell.underline(),
            inverse: cell.inverse(),
        }
    }

    fn into_span(self, text: String, is_cursor: bool) -> PtySpan {
        PtySpan {
            text,
            fg: self.fg,
            bg: self.bg,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            inverse: self.inverse,
            is_cursor,
        }
    }
}

fn map_color(color: vt100::Color) -> PtyColor {
    match color {
        vt100::Color::Default => PtyColor::Default,
        vt100::Color::Idx(idx) => PtyColor::Indexed { idx },
        vt100::Color::Rgb(r, g, b) => PtyColor::Rgb { r, g, b },
    }
}

pub(crate) fn non_zero_dim(value: u16) -> NonZeroU16 {
    NonZeroU16::new(value).unwrap_or(NonZeroU16::MIN)
}

#[derive(Default)]
pub(crate) struct PtyTitleCallbacks {
    title: String,
}

impl vt100::Callbacks for PtyTitleCallbacks {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title)
            .chars()
            .filter(|ch| !ch.is_control())
            .take(MAX_PTY_TITLE_CHARS)
            .collect();
    }
}

pub(crate) struct PtyParserState {
    parser: vt100::Parser<PtyTitleCallbacks>,
    cols: u16,
    rows: u16,
}

impl PtyParserState {
    pub(crate) fn new(cols: u16, rows: u16) -> Self {
        let (cols, rows) = clamp_pty_dimensions(cols, rows);
        Self {
            parser: new_title_parser(cols, rows),
            cols,
            rows,
        }
    }

    pub(crate) const fn dimensions(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    pub(crate) fn process(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    pub(crate) fn set_size(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = clamp_pty_dimensions(cols, rows);
        self.cols = cols;
        self.rows = rows;
        self.parser.set_size(non_zero_dim(rows), non_zero_dim(cols));
    }

    pub(crate) fn scrollback_offset(&self) -> usize {
        self.parser.screen().scrollback()
    }

    pub(crate) fn set_scrollback(&mut self, offset: u32) -> PtyScreenSnapshot {
        let requested = usize::try_from(offset).unwrap_or(usize::MAX);
        self.parser.screen_mut().set_scrollback(requested);
        self.snapshot()
    }

    pub(crate) fn snapshot(&self) -> PtyScreenSnapshot {
        extract_screen_snapshot_from_screen(
            self.parser.screen(),
            self.parser.callbacks().title.clone(),
        )
    }

    pub(crate) fn clear(&mut self) {
        self.parser = new_title_parser(self.cols, self.rows);
    }
}

fn new_title_parser(cols: u16, rows: u16) -> vt100::Parser<PtyTitleCallbacks> {
    vt100::Parser::new_with_callbacks(
        non_zero_dim(rows),
        non_zero_dim(cols),
        DEFAULT_PTY_SCROLLBACK_LINES,
        PtyTitleCallbacks::default(),
    )
}

/// Extracts a run-length merged `PtyScreenSnapshot` from a `vt100::Parser`.
#[must_use]
pub fn extract_screen_snapshot(parser: &vt100::Parser) -> PtyScreenSnapshot {
    extract_screen_snapshot_from_screen(parser.screen(), String::new())
}

pub(crate) fn extract_screen_snapshot_from_screen(
    screen: &vt100::Screen,
    title: String,
) -> PtyScreenSnapshot {
    let (rows_nz, cols_nz) = screen.size();
    let (rows, cols) = (rows_nz.get(), cols_nz.get());
    let (cursor_row, cursor_col) = screen.cursor_position();
    let scrollback_len = u32::try_from(screen.scrollback_len()).unwrap_or(u32::MAX);
    let scrollback_offset = u32::try_from(screen.scrollback()).unwrap_or(u32::MAX);
    let cursor_visible = !screen.hide_cursor() && scrollback_offset == 0;
    let lines = (0..rows)
        .map(|r| {
            let row_cursor = (cursor_visible && r == cursor_row).then_some(cursor_col);
            extract_row(screen, r, cols, row_cursor)
        })
        .collect();

    PtyScreenSnapshot {
        cols,
        rows,
        cursor_row,
        cursor_col,
        cursor_visible,
        alternate_screen: screen.alternate_screen(),
        title,
        scrollback_len,
        scrollback_offset,
        lines,
    }
}

fn extract_row(screen: &vt100::Screen, row: u16, cols: u16, cursor_col: Option<u16>) -> PtyRow {
    let mut spans = Vec::new();
    let mut active_style: Option<CellStyle> = None;
    let mut active_text = String::with_capacity(usize::from(cols));

    for col in 0..cols {
        let (style, txt) = match screen.cell(row, col) {
            Some(cell) => {
                if cell.is_wide_continuation() {
                    continue;
                }
                let txt = if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                };
                (CellStyle::from_cell(cell), txt)
            }
            None => (CellStyle::DEFAULT, " "),
        };

        if cursor_col == Some(col) {
            if let Some(prev_style) = active_style.take() {
                spans.push(prev_style.into_span(std::mem::take(&mut active_text), false));
            }
            spans.push(style.into_span(txt.to_owned(), true));
            continue;
        }

        if active_style == Some(style) {
            active_text.push_str(txt);
        } else {
            if let Some(prev_style) = active_style.replace(style) {
                spans.push(prev_style.into_span(std::mem::take(&mut active_text), false));
            }
            active_text.push_str(txt);
        }
    }

    if let Some(style) = active_style {
        spans.push(style.into_span(active_text, false));
    }

    PtyRow { spans }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_text(row: &PtyRow) -> String {
        row.spans.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn extracts_ansi_sgr_16_256_rgb_and_text_attributes() {
        let mut parser = vt100::Parser::new(non_zero_dim(4), non_zero_dim(40), 0);
        parser.process(
            b"\x1b[1;31mRED\x1b[0m\x1b[3;4;38;5;208;48;5;17m256\x1b[0m\x1b[7;38;2;12;34;56;48;2;78;90;123mRGB\x1b[0m",
        );
        let snap = extract_screen_snapshot(&parser);
        let spans = &snap.lines[0].spans;
        assert_eq!((snap.cols, snap.rows, spans.len()), (40, 4, 5));
        assert_eq!(spans[0].text, "RED");
        assert_eq!(spans[0].fg, PtyColor::Indexed { idx: 1 });
        assert!(spans[0].bold && !spans[0].italic);

        assert_eq!(spans[1].text, "256");
        assert_eq!(spans[1].fg, PtyColor::Indexed { idx: 208 });
        assert_eq!(spans[1].bg, PtyColor::Indexed { idx: 17 });
        assert!(spans[1].italic && spans[1].underline && !spans[1].bold);

        assert_eq!(spans[2].text, "RGB");
        assert_eq!(
            spans[2].fg,
            PtyColor::Rgb {
                r: 12,
                g: 34,
                b: 56
            }
        );
        assert_eq!(
            spans[2].bg,
            PtyColor::Rgb {
                r: 78,
                g: 90,
                b: 123
            }
        );
        assert!(spans[2].inverse);
        assert_eq!(spans[3].text, " ");
        assert!(spans[3].is_cursor);
        assert_eq!(spans[4].text, " ".repeat(30));
        assert!(!spans[4].is_cursor);
    }

    #[test]
    fn tracks_cursor_movement_visibility_and_alternate_screen() {
        let mut parser = vt100::Parser::new(non_zero_dim(6), non_zero_dim(20), 0);
        parser.process(b"primary\x1b[3;8H\x1b[?25l");
        let snap = extract_screen_snapshot(&parser);
        assert_eq!((snap.cursor_row, snap.cursor_col), (2, 7));
        assert!(!snap.cursor_visible && !snap.alternate_screen);
        assert!(row_text(&snap.lines[0]).starts_with("primary"));

        parser.process(b"\x1b[?25h\x1b[?1049halt-view");
        let alt = extract_screen_snapshot(&parser);
        assert!(alt.alternate_screen && alt.cursor_visible);
        assert!(row_text(&alt.lines[0]).starts_with("alt-view"));

        parser.process(b"\x1b[?1049l");
        let back = extract_screen_snapshot(&parser);
        assert!(!back.alternate_screen);
        assert!(row_text(&back.lines[0]).starts_with("primary"));
    }

    #[test]
    fn aligns_wide_characters_and_skips_continuation_cells() {
        let mut parser = vt100::Parser::new(non_zero_dim(4), non_zero_dim(10), 0);
        parser.process("A中B".as_bytes());
        let snap = extract_screen_snapshot(&parser);
        assert_eq!(row_text(&snap.lines[0]), "A中B      ");
        assert_eq!(snap.cursor_col, 4);
        assert_eq!(snap.lines[0].spans.len(), 3);
        assert_eq!(snap.lines[0].spans[0].text, "A中B");
        assert!(!snap.lines[0].spans[0].is_cursor);
        assert_eq!(snap.lines[0].spans[1].text, " ");
        assert!(snap.lines[0].spans[1].is_cursor);
        assert_eq!(snap.lines[0].spans[2].text, "     ");
        assert!(!snap.lines[0].spans[2].is_cursor);
    }

    #[test]
    fn marks_cursor_span_on_wide_cjk_and_emoji_without_splitting_graphemes() {
        let mut parser = vt100::Parser::new(non_zero_dim(4), non_zero_dim(10), 0);
        parser.process("A中B\x1b[1;2H".as_bytes());
        let cjk = extract_screen_snapshot(&parser);
        assert_eq!((cjk.cursor_row, cjk.cursor_col), (0, 1));
        let cjk_spans = &cjk.lines[0].spans;
        assert_eq!(cjk_spans.len(), 3);
        assert_eq!(
            (cjk_spans[0].text.as_str(), cjk_spans[0].is_cursor),
            ("A", false)
        );
        assert_eq!(
            (cjk_spans[1].text.as_str(), cjk_spans[1].is_cursor),
            ("中", true)
        );
        assert_eq!(
            (cjk_spans[2].text.as_str(), cjk_spans[2].is_cursor),
            ("B      ", false)
        );

        let mut emoji_parser = vt100::Parser::new(non_zero_dim(4), non_zero_dim(10), 0);
        emoji_parser.process("🚀x\x1b[1;1H".as_bytes());
        let emoji_on_rocket = extract_screen_snapshot(&emoji_parser);
        let rocket_spans = &emoji_on_rocket.lines[0].spans;
        assert_eq!(rocket_spans.len(), 2);
        assert_eq!(
            (rocket_spans[0].text.as_str(), rocket_spans[0].is_cursor),
            ("🚀", true)
        );
        assert_eq!(
            (rocket_spans[1].text.as_str(), rocket_spans[1].is_cursor),
            ("x       ", false)
        );

        emoji_parser.process(b"\x1b[1;3H");
        let emoji_on_x = extract_screen_snapshot(&emoji_parser);
        let x_spans = &emoji_on_x.lines[0].spans;
        assert_eq!(x_spans.len(), 3);
        assert_eq!(
            (x_spans[0].text.as_str(), x_spans[0].is_cursor),
            ("🚀", false)
        );
        assert_eq!(
            (x_spans[1].text.as_str(), x_spans[1].is_cursor),
            ("x", true)
        );
        assert!(!x_spans[2].is_cursor);

        emoji_parser.process(b"\x1b[?25l");
        let hidden = extract_screen_snapshot(&emoji_parser);
        assert!(hidden.lines[0].spans.iter().all(|s| !s.is_cursor));
    }

    #[test]
    fn reports_scrollback_length_preserves_offset_and_tracks_osc_title() {
        let mut state = PtyParserState::new(20, 4);
        state.process(b"\x1b]2;zsh - repo\x07line0\r\nline1\r\nline2\r\nline3\r\nline4\r\nline5");
        let live = state.snapshot();
        assert_eq!(live.title, "zsh - repo");
        assert_eq!((live.scrollback_len, live.scrollback_offset), (2, 0));
        assert!(live.cursor_visible && row_text(&live.lines[0]).starts_with("line2"));

        let scrolled = state.set_scrollback(2);
        assert_eq!(
            (scrolled.scrollback_len, scrolled.scrollback_offset),
            (2, 2)
        );
        assert!(!scrolled.cursor_visible && row_text(&scrolled.lines[0]).starts_with("line0"));

        let again = state.snapshot();
        assert_eq!(again.scrollback_offset, 2);
        assert!(row_text(&again.lines[0]).starts_with("line0"));
    }
}
