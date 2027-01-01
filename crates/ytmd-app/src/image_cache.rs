use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use tokio::sync::{mpsc, Semaphore};

const MAX_CONCURRENT_DOWNLOADS: usize = 6;
const MAX_CACHED_TEXTURES: usize = 128;
const MAX_TEXTURE_BYTES: usize = 24 * 1024 * 1024;
type ImageResult = (String, Option<(ColorImage, Color32)>);

pub struct ImageCache {
    textures: HashMap<String, TextureHandle>,
    bytes: usize,
    accents: HashMap<String, Color32>,
    order: VecDeque<String>,
    in_flight: HashSet<String>,
    retry: HashMap<String, std::time::Instant>,
    tx: mpsc::Sender<ImageResult>,
    rx: mpsc::Receiver<ImageResult>,
    http: reqwest::Client,
    semaphore: Arc<Semaphore>,
    rt: tokio::runtime::Handle,
}

fn extract_vibrant_accent(rgba: &image::RgbaImage) -> Color32 {
    let mut best_r = 0.0_f64;
    let mut best_g = 0.0_f64;
    let mut best_b = 0.0_f64;
    let mut weight_sum = 0.0_f64;

    for (idx, px) in rgba.pixels().enumerate() {
        if idx % 3 != 0 {
            continue;
        }
        let [r, g, b, a] = px.0;
        if a < 200 {
            continue;
        }
        let rf = r as f64 / 255.0;
        let gf = g as f64 / 255.0;
        let bf = b as f64 / 255.0;
        let max_c = rf.max(gf).max(bf);
        let min_c = rf.min(gf).min(bf);
        let lum = (max_c + min_c) * 0.5;
        let sat = if max_c > 0.001 {
            (max_c - min_c) / max_c
        } else {
            0.0
        };
        if !(0.18..=0.82).contains(&lum) || sat < 0.22 {
            continue;
        }
        let w = sat * sat * (1.0 - (lum - 0.5).abs() * 1.4).max(0.1);
        best_r += rf * w;
        best_g += gf * w;
        best_b += bf * w;
        weight_sum += w;
    }

    if weight_sum < 0.5 {
        return Color32::from_rgb(225, 72, 66);
    }

    let mut r = (best_r / weight_sum) as f32;
    let mut g = (best_g / weight_sum) as f32;
    let mut b = (best_b / weight_sum) as f32;

    // Gentle vibrancy boost so accent reads crisply on dark/light editorial surfaces
    let avg = (r + g + b) / 3.0;
    r = (avg + (r - avg) * 1.18).clamp(0.18, 0.96);
    g = (avg + (g - avg) * 1.18).clamp(0.18, 0.96);
    b = (avg + (b - avg) * 1.18).clamp(0.18, 0.96);

    Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

impl ImageCache {
    pub fn new(rt: tokio::runtime::Handle, proxy_url: Option<&str>) -> Self {
        let (tx, rx) = mpsc::channel(6);
        let mut builder = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
            .timeout(std::time::Duration::from_secs(12));
        if let Some(proxy_str) = proxy_url.filter(|s| !s.trim().is_empty()) {
            if let Ok(proxy) = reqwest::Proxy::all(proxy_str.trim()) {
                builder = builder.proxy(proxy);
            }
        }
        Self {
            textures: HashMap::new(),
            bytes: 0,
            accents: HashMap::new(),
            order: VecDeque::new(),
            in_flight: HashSet::new(),
            retry: HashMap::new(),
            tx,
            rx,
            http: builder.build().unwrap_or_else(|_| reqwest::Client::new()),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            rt,
        }
    }

    pub fn usage(&self) -> (usize, usize, usize) {
        (self.bytes, self.textures.len(), self.in_flight.len())
    }
    pub fn clear(&mut self) {
        (self.tx, self.rx) = mpsc::channel(6);
        self.bytes = 0;
        self.textures.clear();
        self.accents.clear();
        self.order.clear();
        self.in_flight.clear();
        self.retry.clear();
    }

    pub fn dominant_color(&self, url: &str) -> Option<Color32> {
        self.accents
            .get(url)
            .or_else(|| self.accents.get(&format!("large:{url}")))
            .copied()
    }

    pub fn poll(&mut self, ctx: &Context) {
        let mut updated = false;
        for _ in 0..4 {
            let Ok((url, maybe_pair)) = self.rx.try_recv() else {
                break;
            };
            self.in_flight.remove(&url);
            let Some((img, accent)) = maybe_pair else {
                if self.retry.len() > 512 {
                    self.retry.clear();
                }
                self.retry.insert(url, std::time::Instant::now());
                continue;
            };
            let bytes = img.pixels.len() * 4;
            while self.textures.len() >= MAX_CACHED_TEXTURES
                || self.bytes + bytes > MAX_TEXTURE_BYTES
            {
                if let Some(oldest) = self.order.pop_front() {
                    if let Some(t) = self.textures.remove(&oldest) {
                        self.bytes = self.bytes.saturating_sub(t.size()[0] * t.size()[1] * 4);
                    }
                    self.accents.remove(&oldest);
                } else {
                    break;
                }
            }
            self.bytes += bytes;
            let handle = ctx.load_texture(url.clone(), img, TextureOptions::LINEAR);
            self.textures.insert(url.clone(), handle);
            self.accents.insert(url.clone(), accent);
            self.order.push_back(url);
            updated = true;
        }
        if updated {
            ctx.request_repaint();
        }
    }

    pub fn get_or_request(&mut self, url: &str) -> Option<&TextureHandle> {
        self.request(url, url, 192)
    }
    pub fn artwork(&mut self, url: &str) -> Option<&TextureHandle> {
        self.request(url, &format!("large:{url}"), 512)
    }
    fn request(&mut self, source: &str, url: &str, edge: u32) -> Option<&TextureHandle> {
        if source.is_empty() {
            return None;
        }
        if self.textures.contains_key(url) {
            if self.order.back().map(String::as_str) != Some(url) {
                self.order.retain(|key| key != url);
                self.order.push_back(url.to_owned());
            }
            return self.textures.get(url);
        }
        if self.in_flight.len() >= 48
            || self
                .retry
                .get(url)
                .is_some_and(|t| t.elapsed().as_secs() < 60)
        {
            return None;
        }
        if !self.in_flight.contains(url) {
            self.in_flight.insert(url.to_string());
            let url_owned = url.to_string();
            let source = source.to_owned();
            let tx = self.tx.clone();
            let http = self.http.clone();
            let sem = self.semaphore.clone();
            self.rt.spawn(async move {
                let Ok(_permit) = sem.acquire().await else {
                    let _ = tx.send((url_owned, None)).await;
                    return;
                };
                if tx.is_closed() {
                    return;
                }
                let mut decoded = None;
                let path = cover_path(&url_owned);
                let local = tokio::fs::read(&path).await.ok();
                let cached = local.is_some();
                let bytes = if let Some(data) = local {
                    Some(data)
                } else {
                    tokio::select! {r=fetch(&http,&source)=>r,_=tx.closed()=>return}
                };
                if let Some(bytes) = bytes {
                    decoded = tokio::task::spawn_blocking(move || {
                        validate_image_dimensions(&bytes)?;
                        let dyn_img = image::load_from_memory(&bytes).ok()?;
                        let resized = if dyn_img.width() > edge || dyn_img.height() > edge {
                            dyn_img.thumbnail(edge, edge)
                        } else {
                            dyn_img
                        };
                        if !cached {
                            if let Some(dir) = path.parent() {
                                let _ = std::fs::create_dir_all(dir);
                                prune(dir);
                                let _ = resized.to_rgb8().save(&path);
                            }
                        }
                        let rgba = resized.to_rgba8();
                        let accent = extract_vibrant_accent(&rgba);
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        Some((
                            ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()),
                            accent,
                        ))
                    })
                    .await
                    .ok()
                    .flatten();
                    if cached && decoded.is_none() {
                        let _ = tokio::fs::remove_file(cover_path(&url_owned)).await;
                    }
                }
                let _ = tx.send((url_owned, decoded)).await;
            });
        }
        None
    }
}

const MAX_IMAGE_DIMENSION: u32 = 4096;

fn validate_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    if w == 0 || h == 0 || w > MAX_IMAGE_DIMENSION || h > MAX_IMAGE_DIMENSION {
        return None;
    }
    Some((w, h))
}

fn cover_path(url: &str) -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    ytmd_core::AppConfig::data_dir()
        .join("covers")
        .join(format!("{:016x}.jpg", h.finish()))
}
async fn fetch(http: &reqwest::Client, url: &str) -> Option<Vec<u8>> {
    let mut r = http.get(url).send().await.ok()?.error_for_status().ok()?;
    let mut buf = Vec::new();
    while let Some(chunk) = r.chunk().await.ok()? {
        if buf.len() + chunk.len() > 8 * 1024 * 1024 {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    Some(buf)
}
fn prune(dir: &std::path::Path) {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if !COUNT
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .is_multiple_of(32)
    {
        return;
    }
    let Ok(files) = dir.read_dir() else { return };
    let mut files: Vec<_> = files
        .flatten()
        .filter_map(|f| {
            let path = f.path();
            if path.extension()? != "jpg" || path.file_stem()?.to_str()?.len() != 16 {
                return None;
            }
            let meta = f.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), path))
        })
        .collect();
    files.sort_unstable();
    let mut total = 0;
    for (_, size, path) in files.into_iter().rev() {
        total += size;
        if total > 96 * 1024 * 1024 {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn texture_budget_and_clear_discard_stale_results() {
        let ctx = egui::Context::default();
        let mut cache = ImageCache::new(tokio::runtime::Handle::current(), None);
        for i in 0..26 {
            let img = ColorImage::filled([512, 512], Color32::RED);
            cache
                .tx
                .send((i.to_string(), Some((img, Color32::RED))))
                .await
                .unwrap();
            cache.poll(&ctx);
        }
        assert_eq!(cache.usage(), (MAX_TEXTURE_BYTES, 24, 0));
        assert!(!cache.textures.contains_key("0"));
        let tx = cache.tx.clone();
        cache.clear();
        assert!(tx.is_closed());
        assert_eq!(cache.usage(), (0, 0, 0));
    }

    #[test]
    fn rejects_oversized_image_dimensions_before_decoding() {
        // Minimal valid PNG header with 8192x8192 IHDR dimensions.
        let mut oversized_png = Vec::from([
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, // PNG signature
            0x00, 0x00, 0x00, 0x0D, // IHDR length = 13
            b'I', b'H', b'D', b'R',
        ]);
        oversized_png.extend_from_slice(&8192u32.to_be_bytes());
        oversized_png.extend_from_slice(&8192u32.to_be_bytes());
        oversized_png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        assert!(validate_image_dimensions(&oversized_png).is_none());

        // Real 1x1 PNG encoded in memory.
        let mut ok_png = Vec::new();
        image::RgbImage::new(1, 1)
            .write_to(
                &mut std::io::Cursor::new(&mut ok_png),
                image::ImageFormat::Png,
            )
            .unwrap();
        assert_eq!(validate_image_dimensions(&ok_png), Some((1, 1)));
    }
}
