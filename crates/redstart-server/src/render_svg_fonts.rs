//! Curated in-memory font database and bounded fallback resolver for SVG rasterization.
//!
//! Preloads only selected sans/serif/mono/symbol system font files once into
//! `fontdb::Source::Binary` buffers so `usvg` font fallback never performs per-request
//! `std::fs::read` scans across `/usr/share/fonts`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

use resvg::usvg::{self, fontdb};

const MAX_PRELOADED_FONT_FILES: usize = 24;
const MAX_FILES_PER_FAMILY: usize = 6;
const MAX_FONT_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PRELOADED_FONT_BYTES: usize = 32 * 1024 * 1024;
const MAX_FALLBACK_LOOKUPS_PER_RENDER: usize = 128;

const SANS_CANDIDATES: &[&str] = &[
    "Inter",
    "Adwaita Sans",
    "Liberation Sans",
    "DejaVu Sans",
    "Noto Sans",
    "Cantarell",
    "Segoe UI",
    "Helvetica Neue",
    "Helvetica",
    "Arial",
];
const SERIF_CANDIDATES: &[&str] = &[
    "Georgia",
    "Liberation Serif",
    "DejaVu Serif",
    "Noto Serif",
    "Times New Roman",
];
const MONO_CANDIDATES: &[&str] = &[
    "Adwaita Mono",
    "Fira Code",
    "Source Code Pro",
    "Liberation Mono",
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Menlo",
    "Consolas",
];
const MATH_SYMBOL_CANDIDATES: &[&str] = &[
    "STIX Two Math",
    "Cambria Math",
    "Noto Sans Math",
    "DejaVu Sans",
    "Noto Sans Symbols",
    "Noto Sans Symbols 2",
    "FreeSerif",
];

static FONT_DB: LazyLock<Arc<fontdb::Database>> =
    LazyLock::new(|| Arc::new(build_in_memory_font_db()));
static FONT_DB_RESOLVER: LazyLock<usvg::FontdbResolver> =
    LazyLock::new(|| usvg::FontdbResolver::new(|| Arc::clone(&FONT_DB)));

#[cfg(test)]
pub(crate) fn shared_font_db() -> Arc<fontdb::Database> {
    Arc::clone(&FONT_DB)
}

/// Per-render `usvg::FontResolver` wrapping the shared in-memory `FontdbResolver`
/// with a strict fallback-lookup budget.
pub(crate) struct BoundedFontResolver {
    inner: &'static usvg::FontdbResolver,
    lookups: AtomicUsize,
}

impl usvg::FontResolver for BoundedFontResolver {
    fn select_font(&self, font: &usvg::Font) -> Option<usvg::FontKey> {
        self.inner.select_font(font)
    }

    fn select_fallback(
        &self,
        c: char,
        font: &usvg::Font,
        used: &[usvg::FontKey],
    ) -> Option<usvg::FontKey> {
        if self.lookups.fetch_add(1, Ordering::Relaxed) >= MAX_FALLBACK_LOOKUPS_PER_RENDER {
            return None;
        }
        self.inner.select_fallback(c, font, used)
    }

    fn load(&self, key: usvg::FontKey) -> Option<usvg::FontData> {
        self.inner.load(key)
    }
}

/// Builds a per-render bounded `FontResolver` backed by the shared in-memory font database.
pub(crate) fn bounded_font_resolver() -> BoundedFontResolver {
    BoundedFontResolver {
        inner: &FONT_DB_RESOLVER,
        lookups: AtomicUsize::new(0),
    }
}

fn load_font_path_into_memory(
    path: &Path,
    db: &mut fontdb::Database,
    loaded_paths: &mut HashSet<PathBuf>,
    total_bytes: &mut usize,
) -> bool {
    if loaded_paths.len() >= MAX_PRELOADED_FONT_FILES || loaded_paths.contains(path) {
        return false;
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_FONT_FILE_BYTES {
        return false;
    }
    let Ok(file_len) = usize::try_from(meta.len()) else {
        return false;
    };
    if total_bytes.saturating_add(file_len) > MAX_PRELOADED_FONT_BYTES {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.is_empty() || total_bytes.saturating_add(bytes.len()) > MAX_PRELOADED_FONT_BYTES {
        return false;
    }
    *total_bytes += bytes.len();
    loaded_paths.insert(path.to_path_buf());
    db.load_font_data(bytes);
    true
}

fn preload_family_into_memory(
    sys_db: &fontdb::Database,
    family: &str,
    db: &mut fontdb::Database,
    loaded_paths: &mut HashSet<PathBuf>,
    total_bytes: &mut usize,
    max_files: usize,
) {
    let mut paths: Vec<(u8, PathBuf)> = Vec::new();
    for face in sys_db.faces() {
        let matches_family = face
            .families
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(family));
        if !matches_family {
            continue;
        }
        if let fontdb::Source::File(path) = &face.source {
            let priority = match (face.stretch, face.weight.0) {
                (fontdb::Stretch::Normal, 400 | 700) => 0,
                (fontdb::Stretch::Normal, 500 | 600) => 1,
                (fontdb::Stretch::Normal, _) => 2,
                _ => 3,
            };
            paths.push((priority, path.clone()));
        }
    }
    paths.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut loaded_for_family = 0usize;
    for (_, path) in paths {
        if loaded_for_family >= max_files {
            break;
        }
        if load_font_path_into_memory(&path, db, loaded_paths, total_bytes) {
            loaded_for_family += 1;
        }
    }
}

fn build_in_memory_font_db() -> fontdb::Database {
    let mut sys_db = fontdb::Database::new();
    sys_db.load_system_fonts();

    let mut db = fontdb::Database::new();
    let mut loaded_paths = HashSet::new();
    let mut total_bytes = 0usize;

    let sans = pick_installed_family(&sys_db, SANS_CANDIDATES);
    let serif = pick_installed_family(&sys_db, SERIF_CANDIDATES);
    let mono = pick_installed_family(&sys_db, MONO_CANDIDATES);
    let math_sym = pick_installed_family(&sys_db, MATH_SYMBOL_CANDIDATES);

    for (family, limit) in [
        (&sans, MAX_FILES_PER_FAMILY),
        (&serif, MAX_FILES_PER_FAMILY),
        (&mono, MAX_FILES_PER_FAMILY),
        (&math_sym, 4),
    ] {
        if let Some(name) = family {
            preload_family_into_memory(
                &sys_db,
                name,
                &mut db,
                &mut loaded_paths,
                &mut total_bytes,
                limit,
            );
        }
    }

    if db.is_empty() {
        let mut fallback_count = 0usize;
        for face in sys_db.faces() {
            if fallback_count >= 4 {
                break;
            }
            if let fontdb::Source::File(path) = &face.source
                && load_font_path_into_memory(path, &mut db, &mut loaded_paths, &mut total_bytes)
            {
                fallback_count += 1;
            }
        }
    }

    let first_loaded = db
        .faces()
        .find_map(|f| f.families.first().map(|(n, _)| n.clone()));
    if let Some(f) = sans
        .filter(|n| has_family(&db, n))
        .or_else(|| first_loaded.clone())
    {
        db.set_sans_serif_family(f);
    }
    if let Some(f) = serif
        .filter(|n| has_family(&db, n))
        .or_else(|| first_loaded.clone())
    {
        db.set_serif_family(f);
    }
    if let Some(f) = mono.filter(|n| has_family(&db, n)).or(first_loaded) {
        db.set_monospace_family(f);
    }
    db
}

fn has_family(db: &fontdb::Database, family: &str) -> bool {
    db.faces().any(|f| {
        f.families
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(family))
    })
}

fn pick_installed_family(db: &fontdb::Database, candidates: &[&str]) -> Option<String> {
    candidates
        .iter()
        .find_map(|cand| has_family(db, cand).then(|| (*cand).to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_font_db_uses_only_in_memory_binary_sources_and_stays_bounded() {
        let db = shared_font_db();
        let file_backed = db
            .faces()
            .filter(|f| !matches!(f.source, fontdb::Source::Binary(_)))
            .count();
        assert_eq!(
            file_backed, 0,
            "FONT_DB must never retain Source::File entries that trigger per-request std::fs::read"
        );
        // Bounded curated subset (not the full system font directory).
        assert!(
            db.len() <= 128,
            "FONT_DB should stay a small curated subset, got {} faces",
            db.len()
        );
    }
}
