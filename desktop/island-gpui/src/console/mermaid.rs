//! Pure-Rust Mermaid diagram rendering to GPUI `RenderImage` with content-hash caching.
//!
//! Uses `mermaid-svg` to parse and lay out Mermaid source into SVG, then rasterizes
//! the SVG with `resvg` (the same renderer `gpui` uses) into a straight-BGRA `RenderImage`.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::RenderImage;

/// Maximum number of rendered Mermaid diagrams retained in the in-memory cache.
const MAX_CACHE_ENTRIES: usize = 64;

/// Maximum pixel dimension (width or height) when rasterizing a Mermaid SVG.
const MAX_RASTER_DIM: f32 = 2048.0;

/// Default rasterization scale factor for crisp HiDPI rendering.
const DEFAULT_RASTER_SCALE: f32 = 2.0;

struct CacheEntry {
    source: String,
    image: Arc<RenderImage>,
}

struct MermaidCache {
    entries: HashMap<u64, CacheEntry>,
    order: VecDeque<u64>,
}

impl MermaidCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, hash: u64, source: &str) -> Option<Arc<RenderImage>> {
        self.entries
            .get(&hash)
            .filter(|entry| entry.source == source)
            .map(|entry| Arc::clone(&entry.image))
    }

    fn insert(&mut self, hash: u64, source: String, image: Arc<RenderImage>) {
        if self.entries.contains_key(&hash) {
            self.entries.insert(hash, CacheEntry { source, image });
            return;
        }
        while self.order.len() >= MAX_CACHE_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(hash);
        self.entries.insert(hash, CacheEntry { source, image });
    }
}

fn cache() -> &'static Mutex<MermaidCache> {
    static CACHE: OnceLock<Mutex<MermaidCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(MermaidCache::new()))
}

fn font_db() -> &'static Arc<resvg::usvg::fontdb::Database> {
    static FONT_DB: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    FONT_DB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
}

fn content_hash(source: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    hasher.finish()
}

/// Premultiplied RGBA to straight BGRA in place (matches `gpui`'s image pixel format).
fn swap_rgba_pa_to_bgra(color: &mut [u8; 4]) {
    color.swap(0, 2);
    if color[3] > 0 {
        let a = color[3] as f32 / 255.0;
        color[0] = (color[0] as f32 / a).min(255.0) as u8;
        color[1] = (color[1] as f32 / a).min(255.0) as u8;
        color[2] = (color[2] as f32 / a).min(255.0) as u8;
    }
}

fn rasterize_svg(svg: &str) -> Result<RenderImage, String> {
    let mut opts = resvg::usvg::Options::default();
    opts.fontdb = Arc::clone(font_db());

    let tree = resvg::usvg::Tree::from_str(svg, &opts)
        .map_err(|err| format!("failed to parse Mermaid SVG: {err}"))?;

    let size = tree.size();
    let src_w = size.width().max(1.0);
    let src_h = size.height().max(1.0);
    let scale = DEFAULT_RASTER_SCALE.min(MAX_RASTER_DIM / src_w.max(src_h)).max(0.1);

    let px_w = (src_w * scale).ceil().max(1.0) as u32;
    let px_h = (src_h * scale).ceil().max(1.0) as u32;

    let mut pixmap = resvg::tiny_skia::Pixmap::new(px_w, px_h)
        .ok_or_else(|| format!("failed to allocate {px_w}x{px_h} pixmap for Mermaid diagram"))?;

    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    let mut data = pixmap.take();
    for pixel in data.as_chunks_mut::<4>().0 {
        swap_rgba_pa_to_bgra(pixel);
    }

    let buffer = image::RgbaImage::from_raw(px_w, px_h, data)
        .ok_or_else(|| "failed to build RGBA buffer from rasterized Mermaid SVG".to_string())?;

    Ok(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// Renders a Mermaid diagram source string to a cached GPUI [`RenderImage`].
///
/// Results are cached in memory by content hash so repeated renders of the same diagram
/// return the existing `Arc<RenderImage>` without re-parsing or re-rasterizing.
pub fn render_mermaid_image(source: &str) -> Result<Arc<RenderImage>, String> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err("Mermaid source is empty".to_string());
    }

    let hash = content_hash(trimmed);
    if let Ok(guard) = cache().lock() {
        if let Some(cached) = guard.get(hash, trimmed) {
            return Ok(cached);
        }
    }

    let svg = mermaid_svg::render(trimmed)
        .map_err(|err| format!("failed to render Mermaid diagram: {err}"))?;
    let image = Arc::new(rasterize_svg(&svg)?);

    if let Ok(mut guard) = cache().lock() {
        guard.insert(hash, trimmed.to_string(), Arc::clone(&image));
    }

    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mermaid_renders_flowchart_and_caches_by_content_hash() {
        let src = "flowchart TD\n    A[Start] --> B[Done]";
        let first = render_mermaid_image(src).expect("flowchart should render");
        let second = render_mermaid_image(src).expect("cached flowchart should render");
        assert!(Arc::ptr_eq(&first, &second), "expected content-hash cache hit");
        let size = first.size(0);
        assert!(size.width.0 > 0 && size.height.0 > 0, "expected non-zero image dimensions");
    }

    #[test]
    fn mermaid_renders_distinct_diagrams_separately() {
        let a = render_mermaid_image("pie\n\"Alpha\" : 40\n\"Beta\" : 60").expect("pie should render");
        let b = render_mermaid_image("sequenceDiagram\n    Alice->>Bob: Hi").expect("sequence should render");
        assert!(!Arc::ptr_eq(&a, &b), "distinct diagrams must not share cache entry");
    }

    #[test]
    fn mermaid_rejects_empty_and_invalid_input() {
        assert!(render_mermaid_image("   \n\t ").is_err());
        assert!(render_mermaid_image("not_a_mermaid_diagram ::: ???").is_err());
    }
}
