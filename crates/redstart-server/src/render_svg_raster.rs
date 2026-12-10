use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::{ColorType, ImageEncoder};
use resvg::tiny_skia::{Color, Pixmap, Transform};
use resvg::usvg;

use crate::render_svg::MAX_SVG_OUTPUT_BYTES;
use crate::render_svg_export::{
    ExportBackground, ExportFormat, ExportOptions, MAX_EXPORT_PADDING, MAX_RASTER_DIM,
    MAX_RASTER_OUTPUT_BYTES, MAX_RASTER_PIXELS,
};
use crate::render_svg_fonts::bounded_font_resolver;
use crate::render_svg_guard::{MAX_USVG_DEPTH, validate_svg_for_raster};
use crate::render_svg_tree_guard::validate_usvg_tree;

const JPEG_QUALITY: u8 = 92;

/// Pure-Rust conversion of sanitized SVG XML into SVG (transparent or solid theme backdrop),
/// lossless RGBA WebP, RGBA PNG, or solid-backdrop JPEG.
#[must_use]
pub fn export_svg_bytes(svg_xml: &str, opts: ExportOptions) -> Option<Vec<u8>> {
    if svg_xml.is_empty() || svg_xml.len() > MAX_SVG_OUTPUT_BYTES {
        return None;
    }
    if opts.format == ExportFormat::Svg {
        let out = match opts.background {
            ExportBackground::Transparent => svg_xml.as_bytes().to_vec(),
            ExportBackground::Theme => {
                apply_svg_theme_backdrop(svg_xml, opts.theme_backdrop_hex())?.into_bytes()
            }
        };
        return (out.len() <= MAX_SVG_OUTPUT_BYTES).then_some(out);
    }
    rasterize_and_encode(svg_xml, opts)
}

fn find_root_svg_open_tag(svg_xml: &str) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    while let Some(rel) = svg_xml[offset..].find("<svg") {
        let start = offset + rel;
        let next = svg_xml.as_bytes().get(start + 4).copied();
        if matches!(next, Some(b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/')) {
            let end = svg_xml[start..].find('>')? + start + 1;
            return Some((start, end));
        }
        offset = start + 4;
    }
    None
}

fn parse_viewbox_quad(val: &str) -> Option<(f64, f64, f64, f64)> {
    let mut nums = val
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<f64>().ok());
    let min_x = nums.next()??;
    let min_y = nums.next()??;
    let vb_w = nums.next()??;
    let vb_h = nums.next()??;
    if nums.next().is_some() {
        return None;
    }
    (min_x.is_finite()
        && min_y.is_finite()
        && vb_w.is_finite()
        && vb_h.is_finite()
        && vb_w > 0.0
        && vb_h > 0.0)
        .then_some((min_x, min_y, vb_w, vb_h))
}

fn extract_svg_viewbox(open_tag: &str) -> Option<(f64, f64, f64, f64)> {
    let inner = open_tag
        .strip_prefix('<')?
        .strip_suffix('>')?
        .trim_end()
        .trim_end_matches('/')
        .trim_end();
    let ws = inner.find(|c: char| c.is_ascii_whitespace())?;
    let mut rest = inner[ws..].trim_start();
    while !rest.is_empty() {
        let eq = rest.find('=')?;
        let name = rest[..eq].trim();
        let after_eq = rest[eq + 1..].trim_start();
        let quote = after_eq.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let val_rest = &after_eq[1..];
        let end_q = val_rest.find(quote)?;
        let val = &val_rest[..end_q];
        rest = val_rest[end_q + 1..].trim_start();
        if name.eq_ignore_ascii_case("viewbox") {
            return parse_viewbox_quad(val);
        }
    }
    None
}

fn apply_svg_theme_backdrop(svg_xml: &str, bg_hex: &str) -> Option<String> {
    let (open_start, open_end) = find_root_svg_open_tag(svg_xml)?;
    let open_tag = &svg_xml[open_start..open_end];
    let rect = match extract_svg_viewbox(open_tag) {
        Some((min_x, min_y, vb_w, vb_h)) if min_x != 0.0 || min_y != 0.0 => format!(
            r#"<rect x="{min_x}" y="{min_y}" width="{vb_w}" height="{vb_h}" fill="{bg_hex}"/>"#
        ),
        _ => format!(r#"<rect width="100%" height="100%" fill="{bg_hex}"/>"#),
    };
    let inner = &svg_xml[open_start..open_end - 1];
    if let Some(before_slash) = inner.trim_end().strip_suffix('/') {
        let mut out = String::with_capacity(svg_xml.len() + rect.len() + 6);
        out.push_str(&svg_xml[..open_start]);
        out.push_str(before_slash);
        out.push('>');
        out.push_str(&rect);
        out.push_str("</svg>");
        out.push_str(&svg_xml[open_end..]);
        return Some(out);
    }
    let mut out = String::with_capacity(svg_xml.len() + rect.len());
    out.push_str(&svg_xml[..open_end]);
    out.push_str(&rect);
    out.push_str(&svg_xml[open_end..]);
    Some(out)
}

#[derive(Debug, Clone, Copy)]
struct RasterDimensions {
    out_w: u32,
    out_h: u32,
    eff_scale: f32,
    pad_px: f32,
}

fn compute_raster_dimensions(
    svg_w: f32,
    svg_h: f32,
    scale: f32,
    padding: u32,
) -> Option<RasterDimensions> {
    if !svg_w.is_finite() || !svg_h.is_finite() || svg_w <= 0.0 || svg_h <= 0.0 {
        return None;
    }
    let pad = f64::from(padding.min(MAX_EXPORT_PADDING));
    let logical_w = (f64::from(svg_w) + pad * 2.0).max(1.0);
    let logical_h = (f64::from(svg_h) + pad * 2.0).max(1.0);
    let max_edge = f64::from(MAX_RASTER_DIM);
    let mut eff_scale = f64::from(scale.clamp(1.0, 3.0))
        .min(max_edge / logical_w)
        .min(max_edge / logical_h);
    let area = (logical_w * eff_scale) * (logical_h * eff_scale);
    #[allow(clippy::cast_precision_loss)]
    let max_area = MAX_RASTER_PIXELS as f64;
    if area > max_area {
        eff_scale *= (max_area / area).sqrt();
    }
    if !eff_scale.is_finite() || eff_scale <= 0.0 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out_w = (logical_w * eff_scale).floor().clamp(16.0, max_edge) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out_h = (logical_h * eff_scale).floor().clamp(16.0, max_edge) as u32;
    if u64::from(out_w).saturating_mul(u64::from(out_h)) > MAX_RASTER_PIXELS {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    Some(RasterDimensions {
        out_w,
        out_h,
        eff_scale: eff_scale as f32,
        pad_px: (pad * eff_scale) as f32,
    })
}

fn rasterize_and_encode(svg_xml: &str, opts: ExportOptions) -> Option<Vec<u8>> {
    if !validate_svg_for_raster(svg_xml) {
        return None;
    }
    let usvg_opts = usvg::Options {
        resources_dir: None,
        max_depth: MAX_USVG_DEPTH,
        ..usvg::Options::default()
    };
    let font_resolver = bounded_font_resolver();
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
        font: &font_resolver,
    };
    let tree = usvg::Tree::from_str(svg_xml, &usvg_opts, &resolvers).ok()?;
    let size = tree.size();
    let dims = compute_raster_dimensions(size.width(), size.height(), opts.scale, opts.padding)?;
    let transform = Transform::from_row(
        dims.eff_scale,
        0.0,
        0.0,
        dims.eff_scale,
        dims.pad_px,
        dims.pad_px,
    );
    if !validate_usvg_tree(&tree, transform, dims.out_w, dims.out_h) {
        return None;
    }
    let mut pixmap = Pixmap::new(dims.out_w, dims.out_h)?;
    if opts.background == ExportBackground::Theme || opts.format == ExportFormat::Jpg {
        let (r, g, b) = opts.theme_backdrop_rgb();
        pixmap.fill(Color::from_rgba8(r, g, b, 255));
    }
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let encoded = match opts.format {
        ExportFormat::Svg => return None,
        ExportFormat::Png => encode_png(&pixmap)?,
        ExportFormat::Webp => encode_webp(&pixmap)?,
        ExportFormat::Jpg => encode_jpeg(&pixmap)?,
    };
    (encoded.len() <= MAX_RASTER_OUTPUT_BYTES).then_some(encoded)
}

fn demultiply_rgba(pixmap: &Pixmap) -> Vec<u8> {
    let pixels = pixmap.pixels();
    let mut out = Vec::with_capacity(pixels.len() * 4);
    for px in pixels {
        let s = px.demultiply();
        out.extend_from_slice(&[s.red(), s.green(), s.blue(), s.alpha()]);
    }
    out
}

fn pixmap_to_rgb(pixmap: &Pixmap) -> Vec<u8> {
    let pixels = pixmap.pixels();
    let mut out = Vec::with_capacity(pixels.len() * 3);
    for px in pixels {
        let s = px.demultiply();
        out.extend_from_slice(&[s.red(), s.green(), s.blue()]);
    }
    out
}

fn encode_png(pixmap: &Pixmap) -> Option<Vec<u8>> {
    let rgba = demultiply_rgba(pixmap);
    let mut buf = Vec::new();
    PngEncoder::new(&mut buf)
        .write_image(
            &rgba,
            pixmap.width(),
            pixmap.height(),
            ColorType::Rgba8.into(),
        )
        .ok()?;
    Some(buf)
}

fn encode_webp(pixmap: &Pixmap) -> Option<Vec<u8>> {
    let rgba = demultiply_rgba(pixmap);
    let mut buf = Vec::new();
    WebPEncoder::new_lossless(&mut buf)
        .write_image(
            &rgba,
            pixmap.width(),
            pixmap.height(),
            ColorType::Rgba8.into(),
        )
        .ok()?;
    Some(buf)
}

fn encode_jpeg(pixmap: &Pixmap) -> Option<Vec<u8>> {
    let rgb = pixmap_to_rgb(pixmap);
    let mut cursor = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut cursor, JPEG_QUALITY)
        .write_image(
            &rgb,
            pixmap.width(),
            pixmap.height(),
            ColorType::Rgb8.into(),
        )
        .ok()?;
    Some(cursor.into_inner())
}
