//! A moonlit woodcut. Only the lettering and the shooting star change each second.
use super::{
    draw_capsule_line_565 as line, draw_text_565, fill_circle_565 as disc, fit_scale,
    hotspot_label, measure_text_width, pack_rgb565, DisplayConfig, FontArc, TelemetrySnapshot,
    FRAME_WIDTH, PIXEL_COUNT,
};
use std::sync::OnceLock;

const MOON: (f32, f32) = (240., 167.);
const HORIZON: usize = 268;
const CREAM: [u8; 4] = [255, 245, 206, 255];
const INK: [u8; 4] = [9, 19, 55, 255];

pub(super) fn background() -> &'static [u16] {
    static SCENE: OnceLock<Vec<u16>> = OnceLock::new();
    SCENE.get_or_init(landscape)
}

fn landscape() -> Vec<u16> {
    // Deterministic grain breaks up RGB565 banding without flickering on refresh.
    let mut seed = 8731u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216.0
    };
    let mut pixels = vec![0; PIXEL_COUNT];
    for (y, row) in pixels.chunks_exact_mut(FRAME_WIDTH as usize).enumerate() {
        for (x, pixel) in row.iter_mut().enumerate() {
            let grain = 8.0 * (random() - 0.5);
            let dx = x as f32 - MOON.0;
            let r = dx.hypot(y as f32 - MOON.1);
            let phase = y as f32 / HORIZON as f32;
            let (red, green, blue) = if y >= HORIZON {
                let depth = (y - HORIZON) as f32;
                let light = (1.0 - depth / 113.0).max(0.0).powi(2);
                let path = light * (1.0 - dx.abs() / 145.0).max(0.0);
                (
                    6.0 + 15.0 * light + 87.0 * path,
                    16.0 + 87.0 * light + 122.0 * path,
                    41.0 + 113.0 * light + 62.0 * path,
                )
            } else if r < 130.0 {
                (255.0, 255.0 - 33.0 * phase, 233.0 - 95.0 * phase)
            } else {
                let halo = (1.0 - (r - 130.0) / 88.0).max(0.0).powi(2);
                let sky = phase * phase;
                (
                    13.0 + 54.0 * halo + 19.0 * sky,
                    18.0 + 85.0 * halo + 150.0 * sky,
                    62.0 + 83.0 * halo + 164.0 * sky,
                )
            };
            *pixel = pack_rgb565(
                (red + grain) as u8,
                (green + grain) as u8,
                (blue + grain) as u8,
            );
        }
    }
    let p = &mut pixels;
    for _ in 0..195 {
        let (x, y) = (random() * 480.0, random() * 214.0);
        if (x - MOON.0).hypot(y - MOON.1) > 145.0 {
            disc(p, x, y, 0.6 + random() * 1.4, [198, 240, 255, 200]);
        }
    }
    for (x, y) in [
        (51., 82.),
        (106., 34.),
        (390., 69.),
        (449., 131.),
        (76., 148.),
    ] {
        sparkle(p, x, y, 6.0);
    }
    ridge(
        p,
        &[
            130, 169, 146, 185, 204, 224, 195, 220, 189, 136, 166, 113, 145,
        ],
        [64, 179, 189],
    );
    ridge(
        p,
        &[
            161, 117, 171, 186, 227, 209, 237, 230, 199, 212, 163, 187, 135,
        ],
        [28, 121, 153],
    );
    ridge(
        p,
        &[
            167, 193, 181, 219, 236, 259, 246, 254, 225, 209, 220, 172, 156,
        ],
        [20, 72, 117],
    );
    ridge(
        p,
        &[
            185, 214, 217, 239, 253, 269, 281, 270, 250, 239, 213, 228, 191,
        ],
        [8, 36, 76],
    );
    for _ in 0..320 {
        let y = random() * 90.0;
        let x = random() * 480.0;
        let a = (1.0 - y / 90.0) * 135.0;
        line(
            p,
            x,
            269.0 + y,
            x + random() * 38.0,
            269.0 + y,
            0.8,
            [71, 219, 235, a as u8],
        );
    }
    for i in 0..58 {
        let t = i as f32 / 58.0;
        let y = 269.0 + 87.0 * t;
        let x = 240.0 + (random() - 0.5) * (137.0 - 77.0 * t);
        let span = (8.0 + 55.0 * random()) * (1.0 - 0.86 * t);
        line(
            p,
            x - span,
            y,
            x + span,
            y,
            1.1,
            [255, 234, 169, (245.0 - 153.0 * t) as u8],
        );
    }
    // Lateen sail, mast, hull and a broken reflection.
    for i in 0..52 {
        let t = i as f32 / 52.0;
        let y = 259.0 + i as f32;
        let edge = 300.0 - 34.0 * t + 7.0 * (t * std::f32::consts::PI).sin();
        line(p, edge, y, 300.0, y, 0.7, CREAM);
        line(p, 305.0, y, 305.0 + 19.0 * t, y, 0.7, [255, 146, 81, 255]);
    }
    line(p, 302., 255., 302., 316., 1.6, INK);
    for i in 0..10 {
        let y = 314.0 + i as f32;
        let inset = i as f32 * 1.16;
        line(p, 254. + inset, y, 341. - inset, y, 0.9, INK);
    }
    line(p, 266., 329., 324., 329., 1.4, [7, 22, 54, 224]);
    line(p, 284., 335., 307., 335., 1.0, [255, 178, 110, 169]);
    pixels
}

fn ridge(p: &mut [u16], peaks: &[i32; 13], color: [u8; 3]) {
    for x in 0..FRAME_WIDTH as usize {
        let i = x / 40;
        let u = x as i32 % 40;
        let top = (peaks[i] * (40 - u) + peaks[i + 1] * u) / 40;
        let rock = (x as f32 * 0.31).sin() * 2.0 + (x as f32 * 0.95).sin();
        for y in (top + rock as i32) as usize..HORIZON {
            let shade = ((HORIZON - y) as f32 * 0.28) as u8;
            p[y * FRAME_WIDTH as usize + x] =
                pack_rgb565(color[0], color[1] + shade, color[2] + shade);
        }
    }
}

fn sparkle(p: &mut [u16], x: f32, y: f32, size: f32) {
    line(p, x - size, y, x + size, y, 1.0, CREAM);
    line(p, x, y - size, x, y + size, 1.0, CREAM);
    disc(p, x, y, size * 0.4, CREAM);
}

fn meteor(p: &mut [u16], second: u32) {
    let point = |step: f32| {
        let angle = step * std::f32::consts::TAU / 60.0;
        (MOON.0 + 149.0 * angle.sin(), MOON.1 - 149.0 * angle.cos())
    };
    for i in (0..45).rev() {
        let t = i as f32 / 45.0;
        let (x, y) = point(second as f32 - 5.0 * t);
        disc(
            p,
            x,
            y,
            3.5 - 3.0 * t,
            [255, 155, 80, (255.0 * (1.0 - t)) as u8],
        );
    }
    let (x, y) = point(second as f32);
    disc(p, x, y, 12.0, [255, 127, 46, 75]);
    disc(p, x, y, 7.0, [255, 135, 57, 255]);
    sparkle(p, x, y, 10.0);
}

pub(super) fn draw(
    p: &mut [u16],
    font: Option<&FontArc>,
    cfg: &DisplayConfig,
    t: &TelemetrySnapshot,
) {
    if cfg.show_clock {
        meteor(p, t.second);
    }
    let Some(font) = font else { return };
    if cfg.show_clock {
        for (text, top, size, width) in [(&t.clock, 91., 98., 221.), (&t.date_str, 60., 25., 146.)]
        {
            let scale = fit_scale(font, text, size, width);
            let x = MOON.0 - measure_text_width(font, scale, text) / 2.0;
            draw_text_565(p, font, scale, text, x, top, INK);
        }
    }
    let value = |v: Option<u32>, unit: &str| {
        v.map_or_else(|| format!("--{unit}"), |v| format!("{v}{unit}"))
    };
    let mut cpu = Vec::new();
    if cfg.show_cpu_temp {
        cpu.push(value(t.cpu_temp, "°C"));
    }
    if cfg.show_cpu_usage {
        cpu.push(value(Some(t.cpu_usage), "%"));
    }
    if cfg.show_cpu_power {
        cpu.push(value(t.cpu_power_w, "W"));
    }
    if cfg.show_cpu_freq {
        cpu.push(
            t.cpu_freq_ghz
                .map_or_else(|| "--G".into(), |v| format!("{v:.2}G")),
        );
    }
    let mut gpu = Vec::new();
    if cfg.show_gpu_temp {
        gpu.push(value(t.gpu_temp, "°C"));
    }
    if cfg.show_gpu_hotspot {
        gpu.push(hotspot_label(t.gpu_hotspot));
    }
    if cfg.show_gpu_usage {
        gpu.push(value(t.gpu_usage, "%"));
    }
    if cfg.show_gpu_power {
        gpu.push(value(t.gpu_power_w, "W"));
    }
    if cfg.show_gpu_freq {
        gpu.push(value(t.gpu_freq_mhz, "M"));
    }
    let mut ram = Vec::new();
    if cfg.show_ram_usage {
        ram.push(value(Some(t.ram_usage), "%"));
    }
    let rows = [
        ("CPU", cpu, [94, 225, 255, 255]),
        ("GPU", gpu, [255, 180, 106, 255]),
        ("RAM", ram, [124, 240, 200, 255]),
    ];
    let count = rows
        .iter()
        .filter(|(_, values, _)| !values.is_empty())
        .count();
    let step = if count == 3 { 38.0 } else { 48.0 };
    let mut y = 411.0 - step * (count as f32 - 1.0) / 2.0;
    for (label, values, tint) in rows {
        if values.is_empty() {
            continue;
        }
        let text = values.join(" ");
        let scale = fit_scale(font, &text, step - 2.0, 336.0);
        let label_scale = fit_scale(font, label, 29., 60.);
        draw_text_565(
            p,
            font,
            label_scale,
            label,
            30.,
            y - label_scale.y / 2.,
            tint,
        );
        let x = 450.0 - measure_text_width(font, scale, &text);
        draw_text_565(p, font, scale, &text, x, y - scale.y / 2., CREAM);
        for px in (102..(x as usize).saturating_sub(12)).step_by(8) {
            disc(p, px as f32, y + 2.0, 1.35, [69, 137, 173, 185]);
        }
        y += step;
    }
}
