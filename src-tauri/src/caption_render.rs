//! Renders caption frames (speaker badge, Minecraft head, word-by-word highlight with
//! pop / slide motion) in Rust and pipes them to ffmpeg. This needs no libass, so it works
//! with any ffmpeg build.
//!
//! Only a horizontal band at the bottom of the frame is drawn; ffmpeg pads it to a full
//! transparent frame (ProRes 4444 overlay) or overlays it on the source video (burn-in).

use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use serde::Deserialize;

use crate::commands::transcribe::Word;
use crate::media;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeakerStyle {
    pub name: String,
    pub color: String,
    pub head_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptionJob {
    pub source: Option<String>,
    pub words: Vec<Word>,
    pub speakers: Vec<SpeakerStyle>,
    /// "pop", "slide" or "none".
    pub motion: String,
    /// 0..100
    pub smoothness: f64,
    pub uppercase: bool,
    pub show_heads: bool,
    /// Only used when there is no source video to take the size from.
    pub vertical: bool,
    /// "overlay" (transparent ProRes 4444 .mov) or "burn" (.mp4 with captions on the video).
    pub mode: String,
    pub dest: String,
}

// ---------------------------------------------------------------------------
// Chunking & timing (mirrors src/lib/captions.ts so preview and export agree)
// ---------------------------------------------------------------------------

pub const MAX_WORDS: usize = 4;
pub const GAP_BREAK: f64 = 0.6;
pub const HOLD: f64 = 0.5;

/// Split words into on-screen phrases: same speaker, at most 4 words, broken at long
/// gaps and at the end of sentences. Returns [start, end) index pairs.
pub fn chunks(words: &[Word]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..=words.len() {
        let split = i == words.len() || {
            let prev = &words[i - 1];
            let w = &words[i];
            i - start >= MAX_WORDS
                || w.speaker != prev.speaker
                || w.start - prev.end > GAP_BREAK
                || prev.text.ends_with(['.', '?', '!'])
        };
        if split {
            if i > start {
                out.push((start, i));
            }
            start = i;
        }
    }
    out
}

/// Animation length in seconds for a smoothness value, and the easing exponent.
pub fn motion_timing(smoothness: f64) -> (f64, f64) {
    let s = smoothness.clamp(0.0, 100.0) / 100.0;
    (0.07 + s * 0.26, 2.0 + s * 4.0)
}

fn ease(p: f64, k: f64) -> f64 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).powf(k)
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn load_font() -> Result<FontVec, String> {
    let candidates = [
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        "/Library/Fonts/Arial Bold.ttf",
        "/System/Library/Fonts/Supplemental/Verdana Bold.ttf",
        "C:\\Windows\\Fonts\\arialbd.ttf",
        "C:\\Windows\\Fonts\\segoeuib.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
        "/usr/share/fonts/liberation-sans/LiberationSans-Bold.ttf",
    ];
    for c in candidates {
        if let Ok(bytes) = std::fs::read(c) {
            if let Ok(f) = FontVec::try_from_vec(bytes) {
                return Ok(f);
            }
        }
    }
    Err("No bold system font found for rendering captions.".into())
}

fn parse_color(hex: &str) -> [f32; 3] {
    let h = hex.trim_start_matches('#');
    let c = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255) as f32 / 255.0;
    [c(0), c(2), c(4)]
}

/// Premultiplied RGBA float canvas for one caption band.
struct Canvas {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
    mask: Vec<f32>,
}

impl Canvas {
    fn new(w: usize, h: usize) -> Self {
        Canvas { w, h, px: vec![[0.0; 4]; w * h], mask: vec![0.0; w * h] }
    }
    fn clear(&mut self) {
        self.px.iter_mut().for_each(|p| *p = [0.0; 4]);
        self.mask.iter_mut().for_each(|m| *m = 0.0);
    }
    fn blend(&mut self, x: i32, y: i32, rgb: [f32; 3], a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return;
        }
        let p = &mut self.px[y as usize * self.w + x as usize];
        let a = a.min(1.0);
        for c in 0..3 {
            p[c] = rgb[c] * a + p[c] * (1.0 - a);
        }
        p[3] = a + p[3] * (1.0 - a);
    }
    fn to_rgba8(&self, out: &mut [u8]) {
        for (i, p) in self.px.iter().enumerate() {
            let a = p[3];
            let o = &mut out[i * 4..i * 4 + 4];
            if a <= 0.0 {
                o.copy_from_slice(&[0, 0, 0, 0]);
            } else {
                o[0] = ((p[0] / a).min(1.0) * 255.0) as u8;
                o[1] = ((p[1] / a).min(1.0) * 255.0) as u8;
                o[2] = ((p[2] / a).min(1.0) * 255.0) as u8;
                o[3] = (a.min(1.0) * 255.0) as u8;
            }
        }
    }
}

fn text_width(font: &FontVec, text: &str, size: f32) -> f32 {
    let sf = font.as_scaled(PxScale::from(size));
    let mut w = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let id = sf.glyph_id(c);
        if let Some(p) = prev {
            w += sf.kern(p, id);
        }
        w += sf.h_advance(id);
        prev = Some(id);
    }
    w
}

/// Rasterize text; `plot(x, y, coverage)` gets called for every touched pixel.
fn draw_text(font: &FontVec, text: &str, size: f32, x: f32, baseline: f32, mut plot: impl FnMut(i32, i32, f32)) {
    let sf = font.as_scaled(PxScale::from(size));
    let mut caret = x;
    let mut prev = None;
    for c in text.chars() {
        let id = sf.glyph_id(c);
        if let Some(p) = prev {
            caret += sf.kern(p, id);
        }
        let g = id.with_scale_and_position(PxScale::from(size), point(caret, baseline));
        caret += sf.h_advance(id);
        prev = Some(id);
        if let Some(o) = font.outline_glyph(g) {
            let b = o.px_bounds();
            o.draw(|gx, gy, cov| plot(b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, cov));
        }
    }
}

/// Grow the coverage mask into an anti-aliased outline of `radius` px (chamfer distance).
fn outline(mask: &[f32], w: usize, h: usize, radius: f32, bbox: (usize, usize, usize, usize)) -> Vec<(usize, f32)> {
    let pad = radius.ceil() as usize + 2;
    let x0 = bbox.0.saturating_sub(pad);
    let y0 = bbox.1.saturating_sub(pad);
    let x1 = (bbox.2 + pad).min(w);
    let y1 = (bbox.3 + pad).min(h);
    let bw = x1 - x0;
    let bh = y1 - y0;
    if bw == 0 || bh == 0 {
        return Vec::new();
    }
    const INF: f32 = 1e9;
    let mut d = vec![INF; bw * bh];
    for y in 0..bh {
        for x in 0..bw {
            if mask[(y + y0) * w + x + x0] >= 0.5 {
                d[y * bw + x] = 0.0;
            }
        }
    }
    // Two-pass 3-4 chamfer transform (distances in units of 1/3 px).
    for y in 0..bh {
        for x in 0..bw {
            let mut v = d[y * bw + x];
            if x > 0 { v = v.min(d[y * bw + x - 1] + 3.0); }
            if y > 0 {
                v = v.min(d[(y - 1) * bw + x] + 3.0);
                if x > 0 { v = v.min(d[(y - 1) * bw + x - 1] + 4.0); }
                if x + 1 < bw { v = v.min(d[(y - 1) * bw + x + 1] + 4.0); }
            }
            d[y * bw + x] = v;
        }
    }
    for y in (0..bh).rev() {
        for x in (0..bw).rev() {
            let mut v = d[y * bw + x];
            if x + 1 < bw { v = v.min(d[y * bw + x + 1] + 3.0); }
            if y + 1 < bh {
                v = v.min(d[(y + 1) * bw + x] + 3.0);
                if x + 1 < bw { v = v.min(d[(y + 1) * bw + x + 1] + 4.0); }
                if x > 0 { v = v.min(d[(y + 1) * bw + x - 1] + 4.0); }
            }
            d[y * bw + x] = v;
        }
    }
    let mut out = Vec::new();
    for y in 0..bh {
        for x in 0..bw {
            let idx = (y + y0) * w + x + x0;
            let a = (radius + 0.5 - d[y * bw + x] / 3.0).clamp(0.0, 1.0).max(mask[idx]);
            if a > 0.0 {
                out.push((idx, a));
            }
        }
    }
    out
}

struct Head {
    size: u32,
    px: Vec<[u8; 4]>,
}

fn load_head(path: &str) -> Option<Head> {
    let img = image::open(path).ok()?.to_rgba8();
    let size = img.width().min(img.height());
    let px = (0..size * size)
        .map(|i| img.get_pixel(i % size, i / size).0)
        .collect();
    Some(Head { size, px })
}

struct Renderer<'a> {
    font: FontVec,
    job: &'a CaptionJob,
    heads: Vec<Option<Head>>,
    colors: Vec<[f32; 3]>,
    texts: Vec<String>,
    w: usize,
    band_h: usize,
    fs: f32,
}

impl Renderer<'_> {
    /// Draw chunk `c` with word `cur` active, `p` = animation progress (0..1).
    fn render(&self, canvas: &mut Canvas, c: (usize, usize), cur: usize, p: f64) {
        canvas.clear();
        let words = &self.job.words[c.0..c.1];
        let speaker = words[0].speaker;
        let color = self.colors.get(speaker).copied().unwrap_or([1.0, 1.0, 1.0]);
        let (_, k) = motion_timing(self.job.smoothness);
        let e = ease(p, k) as f32;

        // Fit the phrase on one line.
        let mut fs = self.fs;
        let space = |fs: f32| fs * 0.3;
        let rest_width = |fs: f32| {
            let ws: f32 = words.iter().enumerate().map(|(i, _)| text_width(&self.font, &self.texts[c.0 + i], fs)).sum();
            ws + space(fs) * (words.len().saturating_sub(1)) as f32
        };
        let max_w = self.w as f32 * 0.9;
        let total = rest_width(fs);
        if total > max_w {
            fs *= max_w / total;
        }
        let total = rest_width(fs);
        let sf = self.font.as_scaled(PxScale::from(fs));
        let line_h = sf.ascent() - sf.descent();
        let baseline = self.band_h as f32 - fs * 0.35 + sf.descent();

        // --- Speaker badge -------------------------------------------------
        let name = self.job.speakers.get(speaker).map(|s| s.name.trim()).unwrap_or("");
        let head = if self.job.show_heads { self.heads.get(speaker).and_then(|h| h.as_ref()) } else { None };
        let show_badge = head.is_some() || (self.job.speakers.len() > 1 && !name.is_empty());
        if show_badge {
            let nfs = self.fs * 0.4;
            let nsf = self.font.as_scaled(PxScale::from(nfs));
            let head_px = (nfs * 1.4).round();
            let pad = nfs * 0.45;
            let gap = if head.is_some() && !name.is_empty() { nfs * 0.45 } else { 0.0 };
            let name_w = if name.is_empty() { 0.0 } else { text_width(&self.font, name, nfs) };
            let inner_w = if head.is_some() { head_px } else { 0.0 } + gap + name_w;
            let bw = inner_w + pad * 2.0;
            let bh = head_px.max(nsf.ascent() - nsf.descent()) + pad * 1.1;
            let bx = (self.w as f32 - bw) / 2.0;
            let by = baseline - line_h - bh - fs * 0.25;
            // Rounded dark plate.
            let r = (bh * 0.18).max(3.0);
            for y in by.floor() as i32..(by + bh).ceil() as i32 {
                for x in bx.floor() as i32..(bx + bw).ceil() as i32 {
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let dx = (bx + r - fx).max(fx - (bx + bw - r)).max(0.0);
                    let dy = (by + r - fy).max(fy - (by + bh - r)).max(0.0);
                    let cov = (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
                        * (fx - bx).clamp(0.0, 1.0)
                        * (bx + bw - fx).clamp(0.0, 1.0)
                        * (fy - by).clamp(0.0, 1.0)
                        * (by + bh - fy).clamp(0.0, 1.0);
                    canvas.blend(x, y, [0.0, 0.0, 0.0], cov * 0.72);
                }
            }
            let mut cx = bx + pad;
            if let Some(h) = head {
                let hy = by + (bh - head_px) / 2.0;
                let n = head_px as i32;
                for yy in 0..n {
                    for xx in 0..n {
                        // Nearest-neighbour keeps the pixel-art look.
                        let sx = (xx as u32 * h.size / n as u32).min(h.size - 1);
                        let sy = (yy as u32 * h.size / n as u32).min(h.size - 1);
                        let s = h.px[(sy * h.size + sx) as usize];
                        canvas.blend(
                            cx as i32 + xx,
                            hy as i32 + yy,
                            [s[0] as f32 / 255.0, s[1] as f32 / 255.0, s[2] as f32 / 255.0],
                            s[3] as f32 / 255.0,
                        );
                    }
                }
                cx += head_px + gap;
            }
            if !name.is_empty() {
                let nb = by + (bh + nsf.ascent() + nsf.descent()) / 2.0;
                draw_text(&self.font, name, nfs, cx, nb, |x, y, cov| canvas.blend(x, y, color, cov));
            }
        }

        // --- Caption words --------------------------------------------------
        struct Placed {
            idx: usize,
            x: f32,
            base: f32,
            size: f32,
            alpha: f32,
            rgb: [f32; 3],
        }
        let mut placed = Vec::new();
        let mut x = (self.w as f32 - total) / 2.0;
        for (i, _) in words.iter().enumerate() {
            let gi = c.0 + i;
            let text = &self.texts[gi];
            let wpx = text_width(&self.font, text, fs);
            let is_cur = gi == cur;
            let mut size = fs;
            let mut base = baseline;
            let mut alpha = 1.0;
            if is_cur && self.job.motion != "none" && p < 1.0 {
                alpha = 0.75 + 0.25 * e;
                if self.job.motion == "pop" {
                    size = fs * (0.88 + 0.12 * e);
                } else {
                    base += fs * 0.1 * (1.0 - e);
                }
            }
            // Scale around the word's centre so neighbours don't move.
            let sx = x + (wpx - text_width(&self.font, text, size)) / 2.0;
            let sb = base - (fs - size) * 0.35;
            placed.push(Placed { idx: gi, x: sx, base: sb, size, alpha, rgb: if is_cur { color } else { [1.0, 1.0, 1.0] } });
            x += wpx + space(fs);
        }

        // Outline + drop shadow from the combined glyph coverage.
        let (w, h) = (canvas.w, canvas.h);
        let mut bbox = (usize::MAX, usize::MAX, 0usize, 0usize);
        for pl in &placed {
            let mask = &mut canvas.mask;
            draw_text(&self.font, &self.texts[pl.idx], pl.size, pl.x, pl.base, |x, y, cov| {
                if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                    let m = &mut mask[y as usize * w + x as usize];
                    *m = (*m + cov).min(1.0);
                    bbox.0 = bbox.0.min(x as usize);
                    bbox.1 = bbox.1.min(y as usize);
                    bbox.2 = bbox.2.max(x as usize + 1);
                    bbox.3 = bbox.3.max(y as usize + 1);
                }
            });
        }
        if bbox.0 == usize::MAX {
            return;
        }
        let ring = outline(&canvas.mask, w, h, (fs * 0.075).max(2.0), bbox);
        let shadow_dy = (fs * 0.07).round() as usize;
        for &(idx, a) in &ring {
            let (x, y) = (idx % w, idx / w + shadow_dy);
            canvas.blend(x as i32, y as i32, [0.0, 0.0, 0.0], a * 0.55);
        }
        for &(idx, a) in &ring {
            canvas.blend((idx % w) as i32, (idx / w) as i32, [0.0, 0.0, 0.0], a);
        }
        for pl in &placed {
            draw_text(&self.font, &self.texts[pl.idx], pl.size, pl.x, pl.base, |x, y, cov| {
                canvas.blend(x, y, pl.rgb, cov * pl.alpha)
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

fn even(v: f64) -> usize {
    ((v / 2.0).round() * 2.0).max(2.0) as usize
}

pub fn export(progress: &dyn Fn(f64), job: CaptionJob) -> Result<(), String> {
    if job.words.is_empty() {
        return Err("There are no captions to export yet.".into());
    }
    let burn = job.mode == "burn";
    let info = match &job.source {
        Some(s) => Some(media::probe(Path::new(s))?),
        None => None,
    };
    let has_video = info.as_ref().map(|i| i.has_video).unwrap_or(false);
    if burn && !has_video {
        return Err("Burning captions in needs a video file.".into());
    }

    let (width, height, fps_num, fps_den) = match &info {
        Some(i) if i.has_video && i.fps_num > 0 => (i.width as usize, i.height as usize, i.fps_num, i.fps_den),
        Some(i) if i.has_video => (i.width as usize, i.height as usize, 30, 1),
        _ if job.vertical => (1080, 1920, 30, 1),
        _ => (1920, 1080, 30, 1),
    };
    let fps = fps_num as f64 / fps_den as f64;
    let last_end = job.words.iter().map(|w| w.end).fold(0.0, f64::max);
    let duration = info.as_ref().map(|i| i.duration).unwrap_or(0.0).max(if burn { 0.0 } else { last_end + 1.0 });
    let total_frames = (duration * fps).ceil() as u64;

    let fs = (height as f32 * 0.065).min(width as f32 * 0.075);
    let band_h = even((fs * 2.9) as f64);
    let margin = if height > width { height as f64 * 0.17 } else { height as f64 * 0.06 };
    let band_y = even((height as f64 - margin - band_h as f64).max(0.0));
    let w = even(width as f64);

    let renderer = Renderer {
        font: load_font()?,
        heads: job.speakers.iter().map(|s| s.head_path.as_deref().and_then(load_head)).collect(),
        colors: job.speakers.iter().map(|s| parse_color(&s.color)).collect(),
        texts: job.words.iter().map(|wd| if job.uppercase { wd.text.to_uppercase() } else { wd.text.clone() }).collect(),
        job: &job,
        w,
        band_h,
        fs,
    };

    // ffmpeg: frames come in on stdin as raw RGBA.
    let mut cmd = media::ffmpeg_cmd()?;
    cmd.arg("-v").arg("error");
    if burn {
        cmd.arg("-i").arg(job.source.as_deref().unwrap_or_default());
    }
    cmd.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
        .arg(format!("{w}x{band_h}"))
        .arg("-framerate")
        .arg(format!("{fps_num}/{fps_den}"))
        .args(["-i", "pipe:0"]);
    if burn {
        let enc = crate::commands::convert::h264_encoder_name();
        cmd.arg("-filter_complex")
            .arg(format!("[0:v][1:v]overlay=0:{band_y}:eof_action=pass[v]"))
            .args(["-map", "[v]", "-map", "0:a?", "-c:v", enc, "-pix_fmt", "yuv420p"]);
        if enc == "libx264" {
            cmd.args(["-crf", "19", "-preset", "fast"]);
        } else {
            let bps = (width.max(640) as f64 * height.max(360) as f64 * fps * 0.12) as u64;
            cmd.args(["-b:v", &bps.clamp(2_000_000, 80_000_000).to_string()]);
        }
        cmd.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]);
    } else {
        cmd.arg("-vf")
            .arg(format!("pad={w}:{}:0:{band_y}:color=black@0,format=yuva444p10le", even(height as f64)))
            .args(["-c:v", "prores_ks", "-profile:v", "4", "-alpha_bits", "16", "-vendor", "apl0"]);
    }
    cmd.arg(&job.dest).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("Could not start ffmpeg: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("ffmpeg input unavailable")?;
    let mut stderr = child.stderr.take();
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });

    let chunk_list = chunks(&job.words);
    let (anim, _) = motion_timing(job.smoothness);
    let mut canvas = Canvas::new(w, band_h);
    let mut frame = vec![0u8; w * band_h * 4];
    let blank = vec![0u8; w * band_h * 4];
    let mut last_key: Option<(usize, usize, i64)> = None;
    let mut ci = 0usize;
    let mut write_err = None;

    for f in 0..total_frames {
        let t = f as f64 / fps;
        while ci < chunk_list.len() && chunk_end(&job.words, &chunk_list, ci) <= t {
            ci += 1;
        }
        let active = chunk_list.get(ci).filter(|c| job.words[c.0].start <= t);
        let data: &[u8] = match active {
            None => {
                last_key = None;
                &blank
            }
            Some(&c) => {
                let cur = (c.0..c.1).rev().find(|&i| job.words[i].start <= t).unwrap_or(c.0);
                let p = if job.motion == "none" { 1.0 } else { ((t - job.words[cur].start) / anim).min(1.0) };
                // Animation frames are keyed by frame number; settled frames are reused.
                let step = if p >= 1.0 { -1 } else { f as i64 };
                let key = (c.0, cur, step);
                if last_key != Some(key) {
                    renderer.render(&mut canvas, c, cur, p);
                    canvas.to_rgba8(&mut frame);
                    last_key = Some(key);
                }
                &frame
            }
        };
        if let Err(e) = stdin.write_all(data) {
            write_err = Some(e.to_string());
            break;
        }
        if f % 30 == 0 {
            progress((f as f64 / total_frames as f64 * 99.0).floor());
        }
    }
    drop(stdin);
    let status = child.wait().map_err(|e| e.to_string())?;
    let errors = err_thread.join().unwrap_or_default();
    if !status.success() || write_err.is_some() {
        let _ = std::fs::remove_file(&job.dest);
        let msg = errors.lines().filter(|l| !l.trim().is_empty()).last().map(String::from).or(write_err);
        return Err(msg.unwrap_or_else(|| "Export failed.".into()));
    }
    progress(100.0);
    Ok(())
}

fn chunk_end(words: &[Word], list: &[(usize, usize)], i: usize) -> f64 {
    let (_, e) = list[i];
    let hold = words[e - 1].end + HOLD;
    match list.get(i + 1) {
        Some(&(ns, _)) => hold.min(words[ns].start),
        None => hold,
    }
}

/// Renders one phrase to a PNG; used by the tests to check drawing without ffmpeg.
#[cfg(test)]
pub fn render_preview_png(job: &CaptionJob, chunk_index: usize, out: &Path) -> Result<(), String> {
    let list = chunks(&job.words);
    let c = *list.get(chunk_index).ok_or("no such phrase")?;
    let (w, h) = (1920usize, 1080usize);
    let fs = (h as f32 * 0.065).min(w as f32 * 0.075);
    let band_h = even((fs * 2.9) as f64);
    let renderer = Renderer {
        font: load_font()?,
        heads: job.speakers.iter().map(|s| s.head_path.as_deref().and_then(load_head)).collect(),
        colors: job.speakers.iter().map(|s| parse_color(&s.color)).collect(),
        texts: job.words.iter().map(|wd| if job.uppercase { wd.text.to_uppercase() } else { wd.text.clone() }).collect(),
        job,
        w,
        band_h,
        fs,
    };
    let mut canvas = Canvas::new(w, band_h);
    renderer.render(&mut canvas, c, c.0 + (c.1 - c.0) / 2, 1.0);
    let mut buf = vec![0u8; w * band_h * 4];
    canvas.to_rgba8(&mut buf);
    image::save_buffer(out, &buf, w as u32, band_h as u32, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, start: f64, speaker: usize) -> Word {
        Word { text: text.into(), start, end: start + 0.3, speaker }
    }

    #[test]
    fn chunks_break_on_speaker_size_gap_and_sentence() {
        let words = vec![
            w("Wait,", 0.0, 0), w("did", 0.3, 0), w("you", 0.6, 0), w("just", 0.9, 0), w("craft", 1.2, 0),
            w("that?", 1.5, 0), w("I", 1.8, 0),
            w("misclicked", 2.1, 1), w("again", 4.0, 1),
        ];
        assert_eq!(chunks(&words), vec![(0, 4), (4, 6), (6, 7), (7, 8), (8, 9)]);
    }

    #[test]
    fn renders_a_frame_when_a_font_is_available() {
        if load_font().is_err() {
            return; // headless CI without fonts
        }
        let job = CaptionJob {
            source: None,
            words: vec![w("Hello", 0.0, 0), w("there", 0.3, 0)],
            speakers: vec![
                SpeakerStyle { name: "Speaker 1".into(), color: "#38BDF8".into(), head_path: None },
                SpeakerStyle { name: "Speaker 2".into(), color: "#F472B6".into(), head_path: None },
            ],
            motion: "pop".into(),
            smoothness: 65.0,
            uppercase: false,
            show_heads: true,
            vertical: false,
            mode: "overlay".into(),
            dest: String::new(),
        };
        let out = std::env::temp_dir().join("cutforge-caption-test.png");
        render_preview_png(&job, 0, &out).unwrap();
        assert!(out.metadata().unwrap().len() > 1000);
    }
}
