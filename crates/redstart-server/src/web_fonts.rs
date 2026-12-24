//! Vendored SIL OFL 1.1 variable fonts (`Inter`, `Literata`, `Monaspace Neon`)
//! served directly from `redstart-server` with immutable content fingerprints
//! so the Web UI renders bespoke typography with zero external CDN requests.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::web_assets::{MIME_CSS, ResolvedAsset, fingerprinted_bytes};

/// MIME type for WOFF2 font responses.
pub const MIME_WOFF2: &str = "font/woff2";

const INTER_VAR_WOFF2: &[u8] = include_bytes!("../assets/vendor/fonts/InterVariable.woff2");
const INTER_VAR_ITALIC_WOFF2: &[u8] =
    include_bytes!("../assets/vendor/fonts/InterVariable-Italic.woff2");
const LITERATA_VAR_WOFF2: &[u8] = include_bytes!("../assets/vendor/fonts/LiterataVariable.woff2");
const LITERATA_VAR_ITALIC_WOFF2: &[u8] =
    include_bytes!("../assets/vendor/fonts/LiterataVariable-Italic.woff2");
const MONASPACE_NEON_VAR_WOFF2: &[u8] =
    include_bytes!("../assets/vendor/fonts/MonaspaceNeonVar.woff2");

struct FontFaceSpec {
    stem: &'static str,
    family: &'static str,
    weight_range: &'static str,
    style: &'static str,
    bytes: &'static [u8],
}

const FONT_FACES: &[FontFaceSpec] = &[
    FontFaceSpec {
        stem: "inter-var",
        family: "Redstart Inter",
        weight_range: "100 900",
        style: "normal",
        bytes: INTER_VAR_WOFF2,
    },
    FontFaceSpec {
        stem: "inter-var-italic",
        family: "Redstart Inter",
        weight_range: "100 900",
        style: "italic",
        bytes: INTER_VAR_ITALIC_WOFF2,
    },
    FontFaceSpec {
        stem: "literata-var",
        family: "Redstart Literata",
        weight_range: "200 900",
        style: "normal",
        bytes: LITERATA_VAR_WOFF2,
    },
    FontFaceSpec {
        stem: "literata-var-italic",
        family: "Redstart Literata",
        weight_range: "200 900",
        style: "italic",
        bytes: LITERATA_VAR_ITALIC_WOFF2,
    },
    FontFaceSpec {
        stem: "monaspace-neon-var",
        family: "Redstart Monaspace Neon",
        weight_range: "200 800",
        style: "normal",
        bytes: MONASPACE_NEON_VAR_WOFF2,
    },
];

struct BuiltFontsCss {
    css: String,
    css_name: String,
    font_entries: Vec<(String, &'static [u8])>,
}

/// Lazily builds the `@font-face` stylesheet referencing fingerprinted sibling
/// `.woff2` files via relative URLs (which resolve cleanly under both `/` and
/// `/acp` base prefixes).
static BUILT_FONTS: LazyLock<BuiltFontsCss> = LazyLock::new(|| {
    let mut css = String::with_capacity(1024);
    let mut font_entries = Vec::with_capacity(FONT_FACES.len());
    for spec in FONT_FACES {
        let filename = fingerprinted_bytes(spec.stem, "woff2", spec.bytes);
        css.push_str("@font-face{font-family:\"");
        css.push_str(spec.family);
        css.push_str("\";src:url(\"");
        css.push_str(&filename);
        css.push_str("\") format(\"woff2\");font-weight:");
        css.push_str(spec.weight_range);
        css.push_str(";font-style:");
        css.push_str(spec.style);
        css.push_str(";font-display:swap;}\n");
        font_entries.push((filename, spec.bytes));
    }
    let css_name = fingerprinted_bytes("fonts", "css", css.as_bytes());
    BuiltFontsCss {
        css,
        css_name,
        font_entries,
    }
});

/// Registers all vendored `.woff2` font files and the generated `fonts.<hash>.css`
/// stylesheet into the static asset lookup table, returning the stylesheet filename.
pub(crate) fn register_assets(by_name: &mut HashMap<String, ResolvedAsset>) -> String {
    let built = &*BUILT_FONTS;
    for (filename, bytes) in &built.font_entries {
        by_name.insert(
            filename.clone(),
            ResolvedAsset {
                content_type: MIME_WOFF2,
                body: bytes,
                immutable: true,
            },
        );
    }
    by_name.insert(
        built.css_name.clone(),
        ResolvedAsset {
            content_type: MIME_CSS,
            body: built.css.as_bytes(),
            immutable: true,
        },
    );
    built.css_name.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_assets;

    #[test]
    fn all_vendored_woff2_assets_have_valid_magic_and_resolve_immutably() {
        let urls = web_assets::urls("");
        let css_name = urls
            .fonts_css
            .strip_prefix("/assets/")
            .expect("prefixed fonts.css URL");
        let css_asset = web_assets::lookup(css_name).expect("fonts.css should resolve");
        assert!(css_asset.immutable);
        assert_eq!(css_asset.content_type, MIME_CSS);
        let css_text = std::str::from_utf8(css_asset.body).expect("fonts.css must be UTF-8");
        assert!(css_text.contains("Redstart Inter"));
        assert!(css_text.contains("Redstart Literata"));
        assert!(css_text.contains("Redstart Monaspace Neon"));

        for (filename, _) in &BUILT_FONTS.font_entries {
            assert!(
                css_text.contains(filename.as_str()),
                "fonts.css should reference {filename}"
            );
            let font = web_assets::lookup(filename).expect("font asset should resolve");
            assert!(font.immutable);
            assert_eq!(font.content_type, MIME_WOFF2);
            assert!(
                font.body.starts_with(b"wOF2"),
                "{filename} should start with wOF2 magic bytes"
            );
        }
    }
}
