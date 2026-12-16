mod moontide;

use crate::telemetry::TelemetrySnapshot;
use crate::usb_display::{FRAME_BYTES, FRAME_HEIGHT, FRAME_WIDTH};
use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use image::codecs::gif::GifDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, GenericImageView};
use std::fs::File;
use std::io::{BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const PIXEL_COUNT: usize = (FRAME_WIDTH * FRAME_HEIGHT) as usize;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Builtin,
    Image,
    Gif,
    Video,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BuiltinTheme {
    Glacier,
    Daylight,
    Sky,
    Mint,
    Aurora,
    Precision,
 Moontide,
}

impl BuiltinTheme {
    pub fn is_light(self) -> bool {
        matches!(self, Self::Glacier | Self::Daylight | Self::Sky | Self::Mint)
    }
}

impl Default for BuiltinTheme {
    fn default() -> Self {
        Self::Glacier
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DisplayConfig {
    pub media_kind: MediaKind,
    pub builtin_theme: BuiltinTheme,
    pub media_path: Option<String>,
    pub fps: u32, // 0 = Static, 15, 24, 30
    pub brightness: u8,
    pub pushing: bool,
    pub swap_rb: bool,
    pub show_cpu_temp: bool,
    pub show_cpu_usage: bool,
    pub show_cpu_power: bool,
    pub show_cpu_freq: bool,
    pub show_gpu_temp: bool,
 pub show_gpu_hotspot: bool,
    pub show_gpu_usage: bool,
    pub show_gpu_power: bool,
    pub show_gpu_freq: bool,
    pub show_ram_usage: bool,
    pub show_clock: bool,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            media_kind: MediaKind::Builtin,
            builtin_theme: BuiltinTheme::Glacier,
            media_path: None,
            fps: 24,
            brightness: 88,
            pushing: true,
            swap_rb: true,
            show_cpu_temp: true,
            show_cpu_usage: true,
            show_cpu_power: false,
            show_cpu_freq: false,
            show_gpu_temp: true,
 show_gpu_hotspot: false,
            show_gpu_usage: false,
            show_gpu_power: false,
            show_gpu_freq: false,
            show_ram_usage: false,
            show_clock: true,
        }
    }

}

/// Pre-decoded frame store in compact RGB565 (460 KB/frame — 50% less RAM than RGBA).
pub struct DecodedMedia {
    pub frames_rgb565: Vec<Vec<u16>>,
}

pub struct FrameCompositor {
    frames_rgb565: Vec<Vec<u16>>,
    frame_index: usize,
    font: Option<FontArc>,
    /// Reusable working RGB565 pixel buffer (zero per-frame heap allocation)
    work_pixels: Vec<u16>,
    /// Reusable wire byte buffer (460,800 bytes)
    out_bytes: Vec<u8>,
}

impl FrameCompositor {
    pub fn new(initial_theme: &BuiltinTheme) -> Self {
        let font = load_system_font();
        let frames = vec![generate_builtin_theme(initial_theme)];
        Self {
            frames_rgb565: frames,
            frame_index: 0,
            font,
            work_pixels: vec![0u16; PIXEL_COUNT],
            out_bytes: vec![0u8; FRAME_BYTES],
        }
    }

    pub fn replace_media(&mut self, decoded: DecodedMedia) {
        self.frames_rgb565 = decoded.frames_rgb565;
        self.frame_index = 0;
    }

    pub fn frame_count(&self) -> usize {
        self.frames_rgb565.len()
    }

    /// Return a lightweight 240x240 RGBA8 preview directly from already-decoded RGB565 RAM frames.
    /// Zero FFmpeg overhead, zero browser video hardware decoding (0% Video Decode GPU usage).
    pub fn current_preview_rgba240(&self) -> Vec<u8> {
 let idx = self.frame_index.min(self.frames_rgb565.len().saturating_sub(1));
 Self::preview_rgba240(self.frames_rgb565.get(idx).map_or(&[], Vec::as_slice))
 }

 /// Compose before brightness and R/B conversion, independent of panel state.
 pub fn moontide_preview(&self, cfg: &DisplayConfig, t: &TelemetrySnapshot) -> Vec<u8> {
 let mut pixels = moontide::background().to_vec();
 moontide::draw(&mut pixels, self.font.as_ref(), cfg, t);
 Self::preview_rgba240(&pixels)
 }

 fn preview_rgba240(src: &[u16]) -> Vec<u8> {
 const PW: usize =240;
 const PH: usize =240;
 let mut rgba = vec![0u8; PW * PH *4];
        if src.len() < PIXEL_COUNT {
            return rgba;
        }
        let w = FRAME_WIDTH as usize;
        for py in 0..PH {
            let sy = py * 2;
            let row_off = sy * w;
            let dst_row = py * PW * 4;
            for px_x in 0..PW {
                let px = src[row_off + px_x * 2];
                let r5 = ((px >> 11) & 0x1F) as u8;
                let g6 = ((px >> 5) & 0x3F) as u8;
                let b5 = (px & 0x1F) as u8;
                let di = dst_row + px_x * 4;
                rgba[di] = (r5 << 3) | (r5 >> 2);
                rgba[di + 1] = (g6 << 2) | (g6 >> 4);
                rgba[di + 2] = (b5 << 3) | (b5 >> 2);
                rgba[di + 3] = 255;
            }
        }
        rgba
    }

 /// AL125 keeps the entire square canvas, with no side gutters.
 pub fn render_panel(
 &mut self, cfg: &DisplayConfig, telemetry: &TelemetrySnapshot,
 advance: bool, air: bool, output: &mut Vec<u8>,
 ) {
 use crate::usb_display::AIR_SIDE;
 if !air {
 let pixels = self.render_next_rgb565(cfg, telemetry, advance);
 output.clear();
 output.extend_from_slice(pixels);
 return;
 }
 let mut local = cfg.clone();
 local.swap_rb = !cfg.swap_rb;
 let pixels = self.render_next_rgb565(&local, telemetry, advance);
 output.resize(AIR_SIDE * AIR_SIDE *2, 0);
 for (src, row) in pixels.chunks_exact(FRAME_WIDTH as usize *2).step_by(2)
 .zip(output.chunks_exact_mut(AIR_SIDE *2)) {
 for (pixel, dst) in src.chunks_exact(4).zip(row.chunks_exact_mut(2)) {
 dst.copy_from_slice(&pixel[..2]);
 }
 }
 }

 /// Compose next frame directly in RGB565 with zero per-frame allocations and integer LUT brightness.
    pub fn render_next_rgb565(
        &mut self,
        cfg: &DisplayConfig,
        telemetry: &TelemetrySnapshot,
        advance_frame: bool,
    ) -> &[u8] {
        if self.frames_rgb565.is_empty() {
            self.frames_rgb565 = vec![generate_builtin_theme(&cfg.builtin_theme)];
        }
        if advance_frame && self.frames_rgb565.len() > 1 {
            self.frame_index = (self.frame_index + 1) % self.frames_rgb565.len();
        } else if self.frame_index >= self.frames_rgb565.len() {
            self.frame_index = 0;
        }

        let src = &self.frames_rgb565[self.frame_index];
        self.work_pixels.copy_from_slice(src);

        let is_light_hud = cfg.media_kind == MediaKind::Builtin && cfg.builtin_theme.is_light();
        self.draw_hud(cfg, telemetry, is_light_hud);

        // Apply brightness + optional RB channel swap via precomputed integer LUT (zero float ops per pixel)
        let b = cfg.brightness.min(100) as u32;
        let mut r_lut = [0u16; 32];
        let mut g_lut = [0u16; 64];
        let mut b_lut = [0u16; 32];
        for i in 0..32 {
            r_lut[i] = ((i as u32 * b + 50) / 100).min(31) as u16;
            b_lut[i] = r_lut[i];
        }
        for i in 0..64 {
            g_lut[i] = ((i as u32 * b + 50) / 100).min(63) as u16;
        }

        if cfg.swap_rb {
            for (i, &px) in self.work_pixels.iter().enumerate() {
                let r = r_lut[((px >> 11) & 0x1F) as usize];
                let g = g_lut[((px >> 5) & 0x3F) as usize];
                let bl = b_lut[(px & 0x1F) as usize];
                let out_px = (bl << 11) | (g << 5) | r;
                let bytes = out_px.to_le_bytes();
                self.out_bytes[i * 2] = bytes[0];
                self.out_bytes[i * 2 + 1] = bytes[1];
            }
        } else if cfg.brightness >= 100 {
            for (i, &px) in self.work_pixels.iter().enumerate() {
                let bytes = px.to_le_bytes();
                self.out_bytes[i * 2] = bytes[0];
                self.out_bytes[i * 2 + 1] = bytes[1];
            }
        } else {
            for (i, &px) in self.work_pixels.iter().enumerate() {
                let r = r_lut[((px >> 11) & 0x1F) as usize];
                let g = g_lut[((px >> 5) & 0x3F) as usize];
                let bl = b_lut[(px & 0x1F) as usize];
                let out_px = (r << 11) | (g << 5) | bl;
                let bytes = out_px.to_le_bytes();
                self.out_bytes[i * 2] = bytes[0];
                self.out_bytes[i * 2 + 1] = bytes[1];
            }
        }

        &self.out_bytes
    }

    fn draw_hud(&mut self, cfg: &DisplayConfig, t: &TelemetrySnapshot, light_mode: bool) {
 if cfg.media_kind == MediaKind::Builtin && cfg.builtin_theme == BuiltinTheme::Moontide {
 moontide::draw(&mut self.work_pixels, self.font.as_ref(), cfg, t);
 return;
 }
        let Some(font) = self.font.clone() else {
            return;
        };

        let (pill_bg, cpu_col, gpu_col, ram_col, sub_col, clock_col, date_col) = if light_mode {
            (
                [255u8, 255, 255, 218],
                [2u8, 132, 199, 255],   // Sky 600
                [5u8, 150, 105, 255],   // Emerald 600
                [99u8, 102, 241, 255],  // Indigo 500
                [51u8, 65, 85, 255],    // Slate 700
                [15u8, 23, 42, 255],    // Slate 900
                [71u8, 85, 105, 255],   // Slate 600
            )
        } else {
            (
                [10u8, 15, 26, 194],
                [56u8, 189, 248, 255],  // Sky 400
                [52u8, 211, 153, 255],  // Emerald 400
                [167u8, 139, 250, 255], // Violet 400
                [203u8, 213, 225, 255], // Slate 300
                [248u8, 250, 252, 255], // Slate 50
                [148u8, 163, 184, 255], // Slate 400
            )
        };

        // Top-left: adaptive CPU pill (1-line or compact 2-line when power/freq enabled)
        let mut cpu_l1 = Vec::new();
        if cfg.show_cpu_temp {
            cpu_l1.push(t.cpu_temp.map(|v| format!("{v}°C")).unwrap_or_else(|| "--°C".to_string()));
        }
        if cfg.show_cpu_usage {
            cpu_l1.push(format!("{}%", t.cpu_usage));
        }
        let mut cpu_l2 = Vec::new();
        if cfg.show_cpu_power {
            cpu_l2.push(t.cpu_power_w.map(|v| format!("{v}W")).unwrap_or_else(|| "--W".to_string()));
        }
        if cfg.show_cpu_freq {
            cpu_l2.push(t.cpu_freq_ghz.map(|v| format!("{v:.2}G")).unwrap_or_else(|| "--G".to_string()));
        }
        if !cpu_l1.is_empty() || !cpu_l2.is_empty() {
            let main_scale = PxScale::from(22.0);
            let sub_scale = PxScale::from(19.0);
            if !cpu_l1.is_empty() && !cpu_l2.is_empty() {
                let s1 = format!("CPU {}", cpu_l1.join(" · "));
                let s2 = cpu_l2.join(" · ");
                let w1 = measure_text_width(&font, main_scale, &s1);
                let w2 = measure_text_width(&font, sub_scale, &s2);
                let pw = (w1.max(w2).ceil() as u32 + 26).clamp(118, 216);
                blend_rounded_rect_565(&mut self.work_pixels, 20, 20, pw, 72, 14, pill_bg);
                draw_text_565(&mut self.work_pixels, &font, main_scale, &s1, 20.0 + (pw as f32 - w1) * 0.5, 29.0, cpu_col);
                draw_text_565(&mut self.work_pixels, &font, sub_scale, &s2, 20.0 + (pw as f32 - w2) * 0.5, 59.0, sub_col);
            } else {
                let s1 = if !cpu_l1.is_empty() {
                    format!("CPU {}", cpu_l1.join(" · "))
                } else {
                    format!("CPU {}", cpu_l2.join(" · "))
                };
                let w1 = measure_text_width(&font, main_scale, &s1);
                let pw = (w1.ceil() as u32 + 26).clamp(112, 216);
                blend_rounded_rect_565(&mut self.work_pixels, 20, 22, pw, 44, 14, pill_bg);
                draw_text_565(&mut self.work_pixels, &font, main_scale, &s1, 20.0 + (pw as f32 - w1) * 0.5, 32.0, cpu_col);
            }
        }

        // Top-right: adaptive GPU pill (1-line or compact 2-line when power/freq enabled)
        let mut gpu_l1 = Vec::new();
        if cfg.show_gpu_temp {
            gpu_l1.push(t.gpu_temp.map(|v| format!("{v}°C")).unwrap_or_else(|| "--°C".to_string()));
        }
        if cfg.show_gpu_usage {
            gpu_l1.push(t.gpu_usage.map(|v| format!("{v}%")).unwrap_or_else(|| "--%".to_string()));
        }
 if cfg.show_gpu_hotspot {
 gpu_l1.push(hotspot_label(t.gpu_hotspot));
 }
        let mut gpu_l2 = Vec::new();
        if cfg.show_gpu_power {
            gpu_l2.push(t.gpu_power_w.map(|v| format!("{v}W")).unwrap_or_else(|| "--W".to_string()));
        }
        if cfg.show_gpu_freq {
            gpu_l2.push(t.gpu_freq_mhz.map(|v| format!("{v}M")).unwrap_or_else(|| "--M".to_string()));
        }
        if !gpu_l1.is_empty() || !gpu_l2.is_empty() {
            let main_scale = PxScale::from(22.0);
            let sub_scale = PxScale::from(19.0);
            if !gpu_l1.is_empty() && !gpu_l2.is_empty() {
                let s1 = format!("GPU {}", gpu_l1.join(" · "));
 let main_scale = fit_scale(&font, &s1, main_scale.x, 196.0);
                let s2 = gpu_l2.join(" · ");
                let w1 = measure_text_width(&font, main_scale, &s1);
                let w2 = measure_text_width(&font, sub_scale, &s2);
                let pw = (w1.max(w2).ceil() as u32 + 26).clamp(118, 216);
                let x0 = FRAME_WIDTH - 20 - pw;
                blend_rounded_rect_565(&mut self.work_pixels, x0, 20, pw, 72, 14, pill_bg);
                draw_text_565(&mut self.work_pixels, &font, main_scale, &s1, x0 as f32 + (pw as f32 - w1) * 0.5, 29.0, gpu_col);
                draw_text_565(&mut self.work_pixels, &font, sub_scale, &s2, x0 as f32 + (pw as f32 - w2) * 0.5, 59.0, sub_col);
            } else {
                let s1 = if !gpu_l1.is_empty() {
                    format!("GPU {}", gpu_l1.join(" · "))
                } else {
                    format!("GPU {}", gpu_l2.join(" · "))
                };
 let main_scale = fit_scale(&font, &s1, main_scale.x, 196.0);
                let w1 = measure_text_width(&font, main_scale, &s1);
                let pw = (w1.ceil() as u32 + 26).clamp(112, 216);
                let x0 = FRAME_WIDTH - 20 - pw;
                blend_rounded_rect_565(&mut self.work_pixels, x0, 22, pw, 44, 14, pill_bg);
                draw_text_565(&mut self.work_pixels, &font, main_scale, &s1, x0 as f32 + (pw as f32 - w1) * 0.5, 32.0, gpu_col);
            }
        }

        // Center-stage clock (with live ticking second hand / 60s sweeping arc) for Builtin themes + optional bottom RAM pill
        if cfg.media_kind == MediaKind::Builtin {
            if cfg.show_clock {
                self.draw_builtin_clock(&font, cfg.builtin_theme, t);
            }
            if cfg.show_ram_usage {
                let label = format!("RAM {}%", t.ram_usage);
                let scale = PxScale::from(21.0);
                let rw = measure_text_width(&font, scale, &label);
                let pw = (rw.ceil() as u32 + 28).clamp(114, 196);
                let x0 = (FRAME_WIDTH - pw) / 2;
                let y0 = FRAME_HEIGHT - 56;
                blend_rounded_rect_565(&mut self.work_pixels, x0, y0, pw, 38, 13, pill_bg);
                draw_text_565(&mut self.work_pixels, &font, scale, &label, x0 as f32 + (pw as f32 - rw) * 0.5, (y0 + 8) as f32, ram_col);
            }
        } else {
            // Custom Video/GIF/Image: bottom pill(s) — clock & optional RAM side-by-side
            match (cfg.show_clock, cfg.show_ram_usage) {
                (true, true) => {
                    let clock_scale = PxScale::from(38.0);
                    let cw = measure_text_width(&font, clock_scale, &t.clock);
                    let c_pw = (cw.ceil() as u32 + 36).clamp(138, 196);

                    let ram_label = format!("RAM {}%", t.ram_usage);
                    let ram_scale = PxScale::from(24.0);
                    let rw = measure_text_width(&font, ram_scale, &ram_label);
                    let r_pw = (rw.ceil() as u32 + 28).clamp(118, 176);

                    let gap = 12u32;
                    let total_w = c_pw + gap + r_pw;
                    let start_x = (FRAME_WIDTH.saturating_sub(total_w)) / 2;
                    let y0 = FRAME_HEIGHT - 78;

                    blend_rounded_rect_565(&mut self.work_pixels, start_x, y0, c_pw, 54, 16, pill_bg);
                    draw_text_565(&mut self.work_pixels, &font, clock_scale, &t.clock, start_x as f32 + (c_pw as f32 - cw) * 0.5, (y0 + 8) as f32, clock_col);

                    let rx0 = start_x + c_pw + gap;
                    blend_rounded_rect_565(&mut self.work_pixels, rx0, y0, r_pw, 54, 16, pill_bg);
                    draw_text_565(&mut self.work_pixels, &font, ram_scale, &ram_label, rx0 as f32 + (r_pw as f32 - rw) * 0.5, (y0 + 15) as f32, ram_col);
                }
                (true, false) => {
                    let clock_scale = PxScale::from(42.0);
                    let cw = measure_text_width(&font, clock_scale, &t.clock);
                    let pw = (cw.ceil() as u32 + 44).clamp(152, 240);
                    let x0 = (FRAME_WIDTH - pw) / 2;
                    blend_rounded_rect_565(&mut self.work_pixels, x0, FRAME_HEIGHT - 84, pw, 60, 18, pill_bg);
                    let cx = (FRAME_WIDTH as f32 - cw) * 0.5;
                    draw_text_565(&mut self.work_pixels, &font, clock_scale, &t.clock, cx, (FRAME_HEIGHT - 75) as f32, clock_col);
                }
                (false, true) => {
                    let ram_label = format!("RAM {}%", t.ram_usage);
                    let ram_scale = PxScale::from(24.0);
                    let rw = measure_text_width(&font, ram_scale, &ram_label);
                    let pw = (rw.ceil() as u32 + 34).clamp(128, 200);
                    let x0 = (FRAME_WIDTH - pw) / 2;
                    let y0 = FRAME_HEIGHT - 70;
                    blend_rounded_rect_565(&mut self.work_pixels, x0, y0, pw, 46, 15, pill_bg);
                    draw_text_565(&mut self.work_pixels, &font, ram_scale, &ram_label, x0 as f32 + (pw as f32 - rw) * 0.5, (y0 + 11) as f32, ram_col);
                }
                (false, false) => {}
            }
        }
    }

    /// Draw crisp high-visibility 480x480 clock face with live ticking second hand or 60-second sweeping arc.
    fn draw_builtin_clock(&mut self, font: &FontArc, theme: BuiltinTheme, t: &TelemetrySnapshot) {
        let cx = 240.0f32;
        let cy = 256.0f32;
        let sec = (t.second % 60) as f32;
        let min = (t.minute % 60) as f32 + sec / 60.0;
        let hr = (t.hour % 12) as f32 + min / 60.0;

        let sec_ang = (sec / 60.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let min_ang = (min / 60.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let hr_ang = (hr / 12.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;

        match theme {
 BuiltinTheme::Moontide => {}// Drawn with the landscape HUD.
            BuiltinTheme::Glacier | BuiltinTheme::Mint | BuiltinTheme::Precision => {
                // High-contrast analog watch face with bold hour/minute hands, vivid ticking second hand, and digital HH:MM:SS
                let (hr_col, min_col, sec_col, pivot_in, date_col, dig_col, dig_bg) = match theme {
                    BuiltinTheme::Glacier => (
                        [15u8, 23, 42, 255],    // Slate 900
                        [30u8, 41, 59, 255],    // Slate 800
                        [249u8, 115, 22, 255],  // Vivid Orange second hand
                        [255u8, 255, 255, 255],
                        [71u8, 85, 105, 255],
                        [2u8, 132, 199, 255],
                        [241u8, 245, 249, 235],
                    ),
                    BuiltinTheme::Mint => (
                        [6u8, 78, 59, 255],     // Emerald 900
                        [15u8, 118, 110, 255],  // Teal 700
                        [16u8, 185, 129, 255],  // Vivid Emerald second hand
                        [255u8, 255, 255, 255],
                        [15u8, 118, 110, 220],
                        [5u8, 150, 105, 255],
                        [236u8, 253, 245, 235],
                    ),
                    _ => (
                        [248u8, 250, 252, 255], // White hour hand
                        [203u8, 213, 225, 255], // Silver minute hand
                        [239u8, 68, 68, 255],   // Racing Red second hand
                        [15u8, 23, 42, 255],
                        [148u8, 163, 184, 255],
                        [56u8, 189, 248, 255],
                        [15u8, 23, 42, 210],
                    ),
                };

                // Date label cleanly in upper half of dial (above pivot)
                let date_scale = PxScale::from(20.0);
                let dw = measure_text_width(font, date_scale, &t.date_str);
                draw_text_565(&mut self.work_pixels, font, date_scale, &t.date_str, cx - dw * 0.5, cy - 82.0, date_col);

                // Crisp digital HH:MM:SS pill in lower half of dial
                let dig_scale = PxScale::from(24.0);
                let tw = measure_text_width(font, dig_scale, &t.clock_sec);
                let pw = (tw.ceil() as u32 + 24).clamp(116, 168);
                let px0 = (cx as u32).saturating_sub(pw / 2);
                let py0 = (cy + 48.0) as u32;
                blend_rounded_rect_565(&mut self.work_pixels, px0, py0, pw, 34, 10, dig_bg);
                draw_text_565(&mut self.work_pixels, font, dig_scale, &t.clock_sec, cx - tw * 0.5, (py0 + 5) as f32, dig_col);

                // Hour hand (thick, unmistakable at 480x480)
                draw_capsule_line_565(
                    &mut self.work_pixels,
                    cx - hr_ang.cos() * 16.0,
                    cy - hr_ang.sin() * 16.0,
                    cx + hr_ang.cos() * 76.0,
                    cy + hr_ang.sin() * 76.0,
                    5.2,
                    hr_col,
                );
                // Minute hand
                draw_capsule_line_565(
                    &mut self.work_pixels,
                    cx - min_ang.cos() * 20.0,
                    cy - min_ang.sin() * 20.0,
                    cx + min_ang.cos() * 114.0,
                    cy + min_ang.sin() * 114.0,
                    3.6,
                    min_col,
                );
                // Vivid ticking second hand + counterweight tail
                draw_capsule_line_565(
                    &mut self.work_pixels,
                    cx - sec_ang.cos() * 28.0,
                    cy - sec_ang.sin() * 28.0,
                    cx + sec_ang.cos() * 128.0,
                    cy + sec_ang.sin() * 128.0,
                    1.9,
                    sec_col,
                );
                // Center pivot cap
                fill_circle_565(&mut self.work_pixels, cx, cy, 8.5, sec_col);
                fill_circle_565(&mut self.work_pixels, cx, cy, 3.6, pivot_in);
            }
            BuiltinTheme::Daylight | BuiltinTheme::Sky | BuiltinTheme::Aurora => {
                // High-legibility large digital clock + live 60-second sweeping ring + bold :SS readout
                let (ring_col, dot_col, clock_col, sec_col, date_col) = match theme {
                    BuiltinTheme::Daylight => (
                        [239u8, 68, 68, 255],   // Swiss Red arc
                        [220u8, 38, 38, 255],
                        [15u8, 23, 42, 255],    // Deep Black digits
                        [239u8, 68, 68, 255],   // Red :SS
                        [100u8, 116, 139, 255],
                    ),
                    BuiltinTheme::Sky => (
                        [2u8, 132, 199, 255],   // Sky 600 arc
                        [14u8, 165, 233, 255],
                        [12u8, 74, 110, 255],   // Deep Ocean digits
                        [2u8, 132, 199, 255],   // Sky :SS
                        [71u8, 85, 105, 255],
                    ),
                    _ => (
                        [34u8, 211, 238, 255],  // Luminous Cyan arc
                        [224u8, 242, 254, 255],
                        [248u8, 250, 252, 255], // Crisp White digits
                        [34u8, 211, 238, 255],  // Cyan :SS
                        [148u8, 163, 184, 255],
                    ),
                };

                // Sweeping 60-second progress arc along r=156 (starts at 12 o'clock)
                let sweep = ((sec + 1.0) / 60.0) * std::f32::consts::TAU;
                draw_ring_arc_565(
                    &mut self.work_pixels,
                    cx,
                    cy,
                    156.0,
                    5.2,
                    -std::f32::consts::FRAC_PI_2,
                    sweep,
                    ring_col,
                );
                // Prominent live ticking orb at the exact current second position
                let tip_x = cx + sec_ang.cos() * 156.0;
                let tip_y = cy + sec_ang.sin() * 156.0;
                fill_circle_565(&mut self.work_pixels, tip_x, tip_y, 9.0, dot_col);
                fill_circle_565(&mut self.work_pixels, tip_x, tip_y, 3.8, [255, 255, 255, 255]);

                // Giant legible HH:MM
                let clock_scale = PxScale::from(88.0);
                let cw = measure_text_width(font, clock_scale, &t.clock);
                draw_text_565(&mut self.work_pixels, font, clock_scale, &t.clock, cx - cw * 0.5, cy - 64.0, clock_col);

                // Bold live :SS readout right below HH:MM
                let sec_str = format!(":{:02}", t.second % 60);
                let sec_scale = PxScale::from(36.0);
                let sw = measure_text_width(font, sec_scale, &sec_str);
                draw_text_565(&mut self.work_pixels, font, sec_scale, &sec_str, cx - sw * 0.5, cy + 28.0, sec_col);

                // Crisp date underneath
                let date_scale = PxScale::from(21.0);
                let dw = measure_text_width(font, date_scale, &t.date_str);
                draw_text_565(&mut self.work_pixels, font, date_scale, &t.date_str, cx - dw * 0.5, cy + 74.0, date_col);
            }
        }
    }
}

/// Lock-free media decoding function — safe to run on background threads without blocking UI or USB push.
pub fn decode_media_frames(
    kind: &MediaKind,
    theme: &BuiltinTheme,
    path: Option<&str>,
    target_fps: u32,
) -> Result<DecodedMedia, String> {
    let detected = match path {
        Some(p) if *kind != MediaKind::Builtin => detect_media_kind(p),
        _ => kind.clone(),
    };

    match detected {
        MediaKind::Builtin => Ok(DecodedMedia {
            frames_rgb565: vec![generate_builtin_theme(theme)],
        }),
        MediaKind::Image => {
            let p = path.ok_or("未提供图片路径")?;
            let img = image::open(p).map_err(|e| format!("无法打开图片: {e}"))?;
            let frame = resize_cover_480_to_rgb565(&img);
            Ok(DecodedMedia {
                frames_rgb565: vec![frame],
            })
        }
        MediaKind::Gif => {
            let p = path.ok_or("未提供 GIF 路径")?;
            let file = File::open(p).map_err(|e| format!("无法打开 GIF: {e}"))?;
            let decoder = GifDecoder::new(BufReader::new(file))
                .map_err(|e| format!("GIF 解码失败: {e}"))?;
            let frames = decoder
                .into_frames()
                .collect_frames()
                .map_err(|e| format!("GIF 帧读取失败: {e}"))?;

            let limit = if target_fps == 0 { 1 } else { 300 };
            let mut out = Vec::with_capacity(frames.len().min(limit));
            for f in frames.into_iter().take(limit) {
                let dyn_img = DynamicImage::ImageRgba8(f.into_buffer());
                out.push(resize_cover_480_to_rgb565(&dyn_img));
            }
            if out.is_empty() {
                return Err("GIF 中没有有效帧".to_string());
            }
            Ok(DecodedMedia { frames_rgb565: out })
        }
        MediaKind::Video => {
            let p = path.ok_or("未提供视频路径")?;
            let max_frames = if target_fps == 0 { 1 } else if target_fps >= 60 { 360 } else { 240 };
            let fps = if target_fps == 0 { 1 } else { target_fps.clamp(10, 60) };
            let frames = decode_video_with_ffmpeg(p, fps, max_frames)?;
            Ok(DecodedMedia { frames_rgb565: frames })
        }
    }

}

pub fn detect_media_kind(path: &str) -> MediaKind {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "gif" => MediaKind::Gif,
        "png" | "jpg" | "jpeg" | "webp" | "bmp" => MediaKind::Image,
        _ => MediaKind::Video,
    }
}

/// Generate crisp 480x480 procedural themes (4 bright light faces + 2 high-contrast dark faces).
fn generate_builtin_theme(theme: &BuiltinTheme) -> Vec<u16> {
    let mut pixels = vec![0u16; PIXEL_COUNT];
    let w = FRAME_WIDTH as f32;
    let h = FRAME_HEIGHT as f32;
    let cx = 240.0f32;
    let cy = 256.0f32;

    match theme {
        BuiltinTheme::Glacier => {
            // Crisp bright ice-white studio backdrop + pure white analog dial face
            for y in 0..FRAME_HEIGHT {
                for x in 0..FRAME_WIDTH {
                    let u = x as f32 / w;
                    let v = y as f32 / h;
                    let t = (u * 0.35 + v * 0.65).clamp(0.0, 1.0);
                    let r = 244.0 - t * 24.0;
                    let g = 249.0 - t * 14.0;
                    let b = 255.0 - t * 6.0;
                    pixels[(y * FRAME_WIDTH + x) as usize] = pack_rgb565(r as u8, g as u8, b as u8);
                }
            }
            // Crisp pure-white raised dial face + bold ocean-blue rim + 12 bold hour ticks
            fill_circle_565(&mut pixels, cx, cy, 160.0, [203, 213, 225, 255]);
            fill_circle_565(&mut pixels, cx, cy, 156.0, [255, 255, 255, 255]);
            draw_watch_ticks_565(&mut pixels, cx, cy, 148.0, [15, 23, 42, 240], [100, 116, 139, 150], [2, 132, 199, 255]);
        }
        BuiltinTheme::Daylight => {
            // Warm Swiss gallery white + subtle precision 60s track ring
            for y in 0..FRAME_HEIGHT {
                for x in 0..FRAME_WIDTH {
                    let v = y as f32 / h;
                    let r = 253.0 - v * 10.0;
                    let g = 252.0 - v * 12.0;
                    let b = 248.0 - v * 16.0;
                    pixels[(y * FRAME_WIDTH + x) as usize] = pack_rgb565(r as u8, g as u8, b as u8);
                }
            }
            fill_circle_565(&mut pixels, cx, cy, 162.0, [255, 255, 255, 230]);
            draw_ring_arc_565(&mut pixels, cx, cy, 156.0, 5.2, 0.0, std::f32::consts::TAU, [226, 232, 240, 255]);
            for i in 0..12 {
                let a = (i as f32 / 12.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let tx = cx + a.cos() * 138.0;
                let ty = cy + a.sin() * 138.0;
                fill_circle_565(&mut pixels, tx, ty, if i % 3 == 0 { 3.5 } else { 2.2 }, [148, 163, 184, 220]);
            }
        }
        BuiltinTheme::Sky => {
            // Luminous sky-blue-to-white airy gradient + crisp sky track ring
            for y in 0..FRAME_HEIGHT {
                for x in 0..FRAME_WIDTH {
                    let u = x as f32 / w;
                    let v = y as f32 / h;
                    let t = (u * 0.25 + v * 0.75).clamp(0.0, 1.0);
                    let r = 207.0 + t * 44.0;
                    let g = 235.0 + t * 18.0;
                    let b = 254.0;
                    pixels[(y * FRAME_WIDTH + x) as usize] = pack_rgb565(r.min(255.0) as u8, g.min(255.0) as u8, b as u8);
                }
            }
            fill_circle_565(&mut pixels, cx, cy, 162.0, [255, 255, 255, 236]);
            draw_ring_arc_565(&mut pixels, cx, cy, 156.0, 5.2, 0.0, std::f32::consts::TAU, [186, 230, 253, 255]);
            for i in 0..12 {
                let a = (i as f32 / 12.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let tx = cx + a.cos() * 138.0;
                let ty = cy + a.sin() * 138.0;
                fill_circle_565(&mut pixels, tx, ty, if i % 3 == 0 { 3.6 } else { 2.2 }, [56, 189, 248, 220]);
            }
        }
        BuiltinTheme::Mint => {
            // Fresh pale mint-ceramic bright backdrop + pure white watch face + forest-teal ticks
            for y in 0..FRAME_HEIGHT {
                for x in 0..FRAME_WIDTH {
                    let u = x as f32 / w;
                    let v = y as f32 / h;
                    let t = (u * 0.35 + v * 0.65).clamp(0.0, 1.0);
                    let r = 236.0 - t * 28.0;
                    let g = 253.0 - t * 10.0;
                    let b = 245.0 - t * 18.0;
                    pixels[(y * FRAME_WIDTH + x) as usize] = pack_rgb565(r as u8, g as u8, b as u8);
                }
            }
            fill_circle_565(&mut pixels, cx, cy, 160.0, [167, 243, 208, 255]);
            fill_circle_565(&mut pixels, cx, cy, 156.0, [255, 255, 255, 255]);
            draw_watch_ticks_565(&mut pixels, cx, cy, 148.0, [6, 78, 59, 240], [110, 175, 150, 160], [16, 185, 129, 255]);
        }
        BuiltinTheme::Aurora => {
            // Smooth silk aurora ribbons on deep midnight slate + luminous track ring
            for y in 0..FRAME_HEIGHT {
                for x in 0..FRAME_WIDTH {
                    let u = x as f32 / w;
                    let v = y as f32 / h;
                    let wave1 = (u * 4.2 + v * 1.4).sin() * 0.16 + 0.42;
                    let band1 = (-((v - wave1) * 5.2).powi(2)).exp();
                    let wave2 = (u * 3.1 - v * 1.1 + 1.8).cos() * 0.14 + 0.60;
                    let band2 = (-((v - wave2) * 4.5).powi(2)).exp();
                    let dx = u - 0.5;
                    let dy = v - 0.5;
                    let vig = (1.0 - (dx * dx + dy * dy).sqrt() * 0.65).clamp(0.45, 1.0);
                    let r = (10.0 + band1 * 22.0 + band2 * 95.0) * vig;
                    let g = (18.0 + band1 * 185.0 + band2 * 105.0) * vig;
                    let b = (36.0 + band1 * 210.0 + band2 * 225.0) * vig;
                    pixels[(y * FRAME_WIDTH + x) as usize] = pack_rgb565(
                        r.clamp(0.0, 255.0) as u8,
                        g.clamp(0.0, 255.0) as u8,
                        b.clamp(0.0, 255.0) as u8,
                    );
                }
            }
            fill_circle_565(&mut pixels, cx, cy, 162.0, [10, 18, 34, 150]);
            draw_ring_arc_565(&mut pixels, cx, cy, 156.0, 5.2, 0.0, std::f32::consts::TAU, [51, 65, 85, 200]);
        }
 BuiltinTheme::Moontide => pixels.copy_from_slice(moontide::background()),
        BuiltinTheme::Precision => {
            // High-contrast obsidian luxury chronograph + bold luminous watch indices
            for y in 0..FRAME_HEIGHT {
                for x in 0..FRAME_WIDTH {
                    let dx = x as f32 - cx;
                    let dy = y as f32 - cy;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let radial = (1.0 - (dist / 290.0).min(1.0)).powf(1.5);
                    let r = 13.0 + radial * 18.0;
                    let g = 18.0 + radial * 24.0;
                    let b = 28.0 + radial * 32.0;
                    pixels[(y * FRAME_WIDTH + x) as usize] = pack_rgb565(r as u8, g as u8, b as u8);
                }
            }
            fill_circle_565(&mut pixels, cx, cy, 160.0, [51, 65, 85, 255]);
            fill_circle_565(&mut pixels, cx, cy, 156.0, [15, 23, 42, 255]);
            draw_watch_ticks_565(&mut pixels, cx, cy, 148.0, [241, 245, 249, 245], [100, 116, 139, 175], [56, 189, 248, 255]);
        }
    }

    pixels
}

fn draw_watch_ticks_565(
    pixels: &mut [u16],
    cx: f32,
    cy: f32,
    r_outer: f32,
    major_col: [u8; 4],
    minor_col: [u8; 4],
    cardinal_col: [u8; 4],
) {
    for i in 0..60 {
        let a = (i as f32 / 60.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let is_cardinal = i % 15 == 0;
        let is_major = i % 5 == 0;
        let (r_in, hw, col) = if is_cardinal {
            (r_outer - 20.0, 3.4, cardinal_col)
        } else if is_major {
            (r_outer - 15.0, 2.3, major_col)
        } else {
            (r_outer - 7.0, 1.0, minor_col)
        };
        draw_capsule_line_565(
            pixels,
            cx + a.cos() * r_in,
            cy + a.sin() * r_in,
            cx + a.cos() * r_outer,
            cy + a.sin() * r_outer,
            hw,
            col,
        );
    }
}

fn load_system_font() -> Option<FontArc> {
    let candidates = [
        r"C:\Windows\Fonts\segoeuib.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\consolab.ttf",
        r"C:\Windows\Fonts\arialbd.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ];
    for p in candidates {
        if Path::new(p).exists() {
            if let Ok(bytes) = std::fs::read(p) {
                if let Ok(font) = FontArc::try_from_vec(bytes) {
                    return Some(font);
                }
            }
        }
    }
    None
}

fn resize_cover_480_to_rgb565(img: &DynamicImage) -> Vec<u16> {
    let (w, h) = img.dimensions();
    let target = FRAME_WIDTH;
    let scale = (target as f32 / w as f32).max(target as f32 / h as f32);
    let new_w = (w as f32 * scale).round().max(target as f32) as u32;
    let new_h = (h as f32 * scale).round().max(target as f32) as u32;
    let resized = img.resize_exact(new_w, new_h, FilterType::Triangle);
    let crop_x = (new_w.saturating_sub(target)) / 2;
    let crop_y = (new_h.saturating_sub(target)) / 2;
    let cropped = resized.crop_imm(crop_x, crop_y, target, target).to_rgb8();

    let mut out = Vec::with_capacity(PIXEL_COUNT);
    for px in cropped.as_raw().chunks_exact(3) {
        out.push(pack_rgb565(px[0], px[1], px[2]));
    }
    out
}

fn decode_video_with_ffmpeg(path: &str, fps: u32, max_frames: usize) -> Result<Vec<Vec<u16>>, String> {
    let ffmpeg_bin = if Path::new(r"C:\tools\ffmpeg\bin\ffmpeg.exe").exists() {
        r"C:\tools\ffmpeg\bin\ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    let vf = format!(
        "fps={fps},scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}",
        w = FRAME_WIDTH,
        h = FRAME_HEIGHT
    );

    let mut child = Command::new(ffmpeg_bin)
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            path,
            "-vf",
            &vf,
            "-frames:v",
            &max_frames.to_string(),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb565le",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 ffmpeg: {e}"))?;

    let mut raw = Vec::new();
    if let Some(mut stdout) = child.stdout.take() {
        stdout
            .read_to_end(&mut raw)
            .map_err(|e| format!("读取 ffmpeg 输出失败: {e}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("等待 ffmpeg 失败: {e}"))?;

    if !output.status.success() && raw.is_empty() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("ffmpeg 解码错误: {err}"));
    }

    let frames: Vec<Vec<u16>> = raw
        .chunks_exact(FRAME_BYTES)
        .map(|chunk| {
            let mut f = Vec::with_capacity(PIXEL_COUNT);
            for pair in chunk.chunks_exact(2) {
                f.push(u16::from_le_bytes([pair[0], pair[1]]));
            }
            f
        })
        .collect();

    if frames.is_empty() {
        return Err("未能从视频中解码出有效帧".to_string());
    }
    Ok(frames)
}

#[inline]
fn pack_rgb565(r: u8, g: u8, b: u8) -> u16 {
    (((r as u16) & 0xF8) << 8) | (((g as u16) & 0xFC) << 3) | ((b as u16) >> 3)
}

#[inline]
fn blend_pixel_565(dst: &mut u16, sr: u8, sg: u8, sb: u8, alpha: u16) {
    if alpha == 0 {
        return;
    }
    if alpha >= 255 {
        *dst = pack_rgb565(sr, sg, sb);
        return;
    }
    let px = *dst;
    let dr = (((px >> 11) & 0x1F) * 255 / 31) as u16;
    let dg = (((px >> 5) & 0x3F) * 255 / 63) as u16;
    let db = ((px & 0x1F) * 255 / 31) as u16;
    let inv = 255 - alpha;
    let r = ((sr as u16 * alpha + dr * inv) / 255) as u8;
    let g = ((sg as u16 * alpha + dg * inv) / 255) as u8;
    let b = ((sb as u16 * alpha + db * inv) / 255) as u8;
    *dst = pack_rgb565(r, g, b);
}

fn fill_circle_565(pixels: &mut [u16], cx: f32, cy: f32, radius: f32, rgba: [u8; 4]) {
    let min_x = ((cx - radius - 1.5).floor() as i32).max(0);
    let max_x = ((cx + radius + 1.5).ceil() as i32).min(FRAME_WIDTH as i32 - 1);
    let min_y = ((cy - radius - 1.5).floor() as i32).max(0);
    let max_y = ((cy + radius + 1.5).ceil() as i32).min(FRAME_HEIGHT as i32 - 1);
    let base_a = rgba[3] as f32;
    for y in min_y..=max_y {
        let dy = y as f32 + 0.5 - cy;
        let row_off = (y as u32 * FRAME_WIDTH) as usize;
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (radius + 0.7 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let a = (cov * base_a).round() as u16;
                blend_pixel_565(&mut pixels[row_off + x as usize], rgba[0], rgba[1], rgba[2], a);
            }
        }
    }
}

fn draw_capsule_line_565(
    pixels: &mut [u16],
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    half_width: f32,
    rgba: [u8; 4],
) {
    let min_x = (x0.min(x1) - half_width - 1.5).floor().max(0.0) as i32;
    let max_x = (x0.max(x1) + half_width + 1.5).ceil().min(FRAME_WIDTH as f32 - 1.0) as i32;
    let min_y = (y0.min(y1) - half_width - 1.5).floor().max(0.0) as i32;
    let max_y = (y0.max(y1) + half_width + 1.5).ceil().min(FRAME_HEIGHT as f32 - 1.0) as i32;
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len_sq = (vx * vx + vy * vy).max(1e-6);
    let base_a = rgba[3] as f32;

    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        let row_off = (y as u32 * FRAME_WIDTH) as usize;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let t = (((px - x0) * vx + (py - y0) * vy) / len_sq).clamp(0.0, 1.0);
            let dx = px - (x0 + t * vx);
            let dy = py - (y0 + t * vy);
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (half_width + 0.75 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let a = (cov * base_a).round() as u16;
                blend_pixel_565(&mut pixels[row_off + x as usize], rgba[0], rgba[1], rgba[2], a);
            }
        }
    }
}

fn draw_ring_arc_565(
    pixels: &mut [u16],
    cx: f32,
    cy: f32,
    radius: f32,
    half_width: f32,
    start_angle: f32,
    sweep_angle: f32,
    rgba: [u8; 4],
) {
    let outer = radius + half_width + 1.5;
    let min_x = (cx - outer).floor().max(0.0) as i32;
    let max_x = (cx + outer).ceil().min(FRAME_WIDTH as f32 - 1.0) as i32;
    let min_y = (cy - outer).floor().max(0.0) as i32;
    let max_y = (cy + outer).ceil().min(FRAME_HEIGHT as f32 - 1.0) as i32;
    let base_a = rgba[3] as f32;
    let full = sweep_angle >= std::f32::consts::TAU - 0.001;

    for y in min_y..=max_y {
        let dy = y as f32 + 0.5 - cy;
        let row_off = (y as u32 * FRAME_WIDTH) as usize;
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let radial_cov = (half_width + 0.75 - (dist - radius).abs()).clamp(0.0, 1.0);
            if radial_cov <= 0.0 {
                continue;
            }
            if !full {
                let ang = (dy.atan2(dx) - start_angle).rem_euclid(std::f32::consts::TAU);
                if ang > sweep_angle {
                    continue;
                }
            }
            let a = (radial_cov * base_a).round() as u16;
            blend_pixel_565(&mut pixels[row_off + x as usize], rgba[0], rgba[1], rgba[2], a);
        }
    }
}

fn blend_rounded_rect_565(pixels: &mut [u16], x0: u32, y0: u32, w: u32, h: u32, radius: u32, rgba: [u8; 4]) {
    let alpha = rgba[3] as u16;
    let r_sq = (radius * radius) as i32;

    for dy in 0..h {
        let py = y0 + dy;
        if py >= FRAME_HEIGHT {
            continue;
        }
        let row_off = (py * FRAME_WIDTH) as usize;
        for dx in 0..w {
            let px = x0 + dx;
            if px >= FRAME_WIDTH {
                continue;
            }
            let cx = if dx < radius {
                Some(radius as i32 - dx as i32)
            } else if dx >= w - radius {
                Some(dx as i32 - (w - radius - 1) as i32)
            } else {
                None
            };
            let cy = if dy < radius {
                Some(radius as i32 - dy as i32)
            } else if dy >= h - radius {
                Some(dy as i32 - (h - radius - 1) as i32)
            } else {
                None
            };
            if let (Some(rx), Some(ry)) = (cx, cy) {
                if rx * rx + ry * ry > r_sq {
                    continue;
                }
            }
            blend_pixel_565(&mut pixels[row_off + px as usize], rgba[0], rgba[1], rgba[2], alpha);
        }
    }

}

fn hotspot_label(temp: Option<u32>) -> String {
 temp.map_or_else(|| "HOT --°C".into(), |v| format!("HOT{v}°C"))
}

fn fit_scale(font: &FontArc, text: &str, size: f32, width: f32) -> PxScale {
 let measured = measure_text_width(font, PxScale::from(size), text);
 PxScale::from(size * (width/ measured.max(width)))
}

fn measure_text_width(font: &FontArc, scale: PxScale, text: &str) -> f32 {
    let scaled = font.as_scaled(scale);
    let mut total_w = 0.0f32;
    let mut prev = None;
    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            total_w += scaled.kern(p, gid);
        }
        total_w += scaled.h_advance(gid);
        prev = Some(gid);
    }
    total_w
}

fn draw_text_565(
    pixels: &mut [u16],
    font: &FontArc,
    scale: PxScale,
    text: &str,
    mut x_cursor: f32,
    y_top: f32,
    rgba: [u8; 4],
) {
    let scaled = font.as_scaled(scale);
    let baseline = y_top + scaled.ascent();
    let mut prev = None;
    let base_alpha = rgba[3] as f32;

    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            x_cursor += scaled.kern(p, gid);
        }
        let glyph = gid.with_scale_and_position(scale, ab_glyph::point(x_cursor, baseline));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                if px >= 0 && py >= 0 && px < FRAME_WIDTH as i32 && py < FRAME_HEIGHT as i32 {
                    let a = (cov * base_alpha).round().clamp(0.0, 255.0) as u16;
                    let idx = (py as u32 * FRAME_WIDTH + px as u32) as usize;
                    blend_pixel_565(&mut pixels[idx], rgba[0], rgba[1], rgba[2], a);
                }
            });
        }
        x_cursor += scaled.h_advance(gid);
        prev = Some(gid);
    }
}
