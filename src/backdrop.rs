use crate::config::Color;
use std::{
    mem::size_of,
    ptr::null,
    sync::mpsc::{self, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    Graphics::Gdi::*,
    System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
        TIMER_ALL_ACCESS, WaitForSingleObject,
    },
};

const PERIODS: [f32; 2] = [10., -12.5];
// The dark conic gradient stops from marton.top, clockwise from the top.
const STOPS: [Color; 7] = [
    [0x6d, 0x2f, 0x47],
    [0x76, 0x45, 0x3f],
    [0x65, 0x55, 0x35],
    [0x36, 0x58, 0x48],
    [0x31, 0x5b, 0x6d],
    [0x4c, 0x3e, 0x68],
    [0x6d, 0x2f, 0x47],
];

type Pixel = [f32; 4];

pub struct FrameClock {
    signal: mpsc::Sender<bool>,
    enabled: bool,
}

impl FrameClock {
    pub fn new(window: HWND) -> Option<Self> {
        let window = window as usize;
        let (signal, events) = mpsc::channel::<bool>();
        thread::Builder::new()
            .name("keyweft-animation".into())
            .spawn(move || {
                let timer = unsafe {
                    CreateWaitableTimerExW(
                        null(),
                        null(),
                        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                        TIMER_ALL_ACCESS,
                    )
                };
                let interval = Duration::from_nanos(16_666_667);
                'worker: while let Ok(enabled) = events.recv() {
                    if !enabled {
                        continue;
                    }
                    let mut next = Instant::now();
                    loop {
                        match events.try_recv() {
                            Ok(false) => break,
                            Err(TryRecvError::Disconnected) => break 'worker,
                            _ => (),
                        }
                        unsafe { InvalidateRect(window as HWND, null(), 0) };
                        let now = Instant::now();
                        next += interval;
                        if next <= now {
                            next = now + interval;
                        }
                        let delay = next - now;
                        let due = -((delay.as_nanos() / 100).max(1) as i64);
                        if !timer.is_null()
                            && unsafe { SetWaitableTimer(timer, &due, 0, None, null(), 0) } != 0
                        {
                            unsafe { WaitForSingleObject(timer, 100) };
                        } else {
                            thread::sleep(delay);
                        }
                    }
                }
                if !timer.is_null() {
                    unsafe { CloseHandle(timer) };
                }
            })
            .ok()?;
        Some(Self {
            signal,
            enabled: false,
        })
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            let _ = self.signal.send(enabled);
            self.enabled = enabled;
        }
    }
}

pub struct Backdrop {
    epoch: Instant,
    last_frame: Option<(i32, i32, u32, u64, Color)>,
    size: [usize; 2],
    padding: usize,
    layers: [Vec<Pixel>; 2],
    scratch: Vec<Pixel>,
    bitmap: Vec<u32>,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            last_frame: None,
            size: [0; 2],
            padding: 0,
            layers: [Vec::new(), Vec::new()],
            scratch: Vec::new(),
            bitmap: Vec::new(),
        }
    }
}

impl Backdrop {
    pub fn draw(
        &mut self,
        dc: HDC,
        width: i32,
        height: i32,
        scale: f32,
        base: Color,
        animate: bool,
    ) {
        let tick = if animate {
            self.epoch.elapsed().as_millis() as u64 % 50_000
        } else {
            0
        };
        let frame = (width, height, scale.to_bits(), tick, base);
        if self.last_frame != Some(frame) {
            let seconds = tick as f32 * 0.001;
            self.render(width, height, scale, seconds, base);
            self.last_frame = Some(frame);
        }
        let [w, h] = self.size.map(|n| n as i32);
        let margin = self.padding as i32;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        unsafe {
            SetStretchBltMode(dc, HALFTONE);
            SetBrushOrgEx(dc, 0, 0, std::ptr::null_mut());
            StretchDIBits(
                dc,
                0,
                0,
                width,
                height,
                margin,
                margin,
                w - 2 * margin,
                h - 2 * margin,
                self.bitmap.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }

    fn render(&mut self, width: i32, height: i32, scale: f32, seconds: f32, base: Color) {
        // The large, blurred gradients can be drawn on a small bitmap and scaled with GDI.
        let ratio = 140. / width.max(height) as f32;
        let view_width = (width as f32 * ratio).round().max(1.);
        let view_height = (height as f32 * ratio).round().max(1.);
        // Three box passes approximate the portfolio's 50px Gaussian blur.
        let radius = (50. * scale * ratio).round().max(1.) as usize;
        self.padding = radius * 3;
        let w = view_width as usize + 2 * self.padding;
        let h = view_height as usize + 2 * self.padding;
        self.size = [w, h];
        let count = w * h;
        self.scratch.resize(count, [0.; 4]);
        self.bitmap.resize(count, 0);
        for (i, layer) in self.layers.iter_mut().enumerate() {
            layer.resize(count, [0.; 4]);
            let angle = (seconds / PERIODS[i]).rem_euclid(1.) * std::f32::consts::TAU;
            let (sin, cos) = angle.sin_cos();
            let overscan = [1., 0.9][i];
            for (index, pixel) in layer.iter_mut().enumerate() {
                let x = index % w;
                let y = index / w;
                let dx = x as f32 + 0.5 - w as f32 / 2.;
                let dy = y as f32 + 0.5 - h as f32 / 2.;
                let rx = dx * cos + dy * sin;
                let ry = dy * cos - dx * sin;
                *pixel = if rx.abs() <= view_width * overscan && ry.abs() <= view_height * overscan
                {
                    pattern(rx, ry)
                } else {
                    [0.; 4]
                };
            }
            for _ in 0..3 {
                blur(layer, &mut self.scratch, w, h, radius, 1, w);
                blur(&self.scratch, layer, h, w, radius, w, 1);
            }
        }
        let tint = [
            f32::from(base[0]) - 13.,
            f32::from(base[1]) - 16.,
            f32::from(base[2]) - 20.,
        ];
        let farthest = view_width.hypot(view_height) / 2.;
        for (i, pixel) in self.bitmap.iter_mut().enumerate() {
            let x = i % w;
            let y = i / w;
            let dx = x as f32 + 0.5 - w as f32 / 2.;
            let dy = y as f32 + 0.5 - h as f32 / 2.;
            let diagonal = ((dx + dy) / (view_width + view_height) + 0.5).clamp(0., 1.);
            let radial = (dx.hypot(dy) / farthest).min(1.);
            let overlay = [83., 148., 185.];
            let start = [10., 17., 24.];
            let end = [23., 16., 27.];
            let mut rgb = [0; 3];
            for channel in 0..3 {
                let base =
                    start[channel] + (end[channel] - start[channel]) * diagonal + tint[channel];
                let base = base * (0.88 - 0.46 * radial) + overlay[channel] * 0.12 * (1. - radial);
                let first =
                    base * (1. - self.layers[0][i][3] * 0.48) + self.layers[0][i][channel] * 0.48;
                let second =
                    first * (1. - self.layers[1][i][3] * 0.32) + self.layers[1][i][channel] * 0.32;
                rgb[channel] = second.round().clamp(0., 255.) as u8;
            }
            *pixel = u32::from_le_bytes([rgb[2], rgb[1], rgb[0], 0]);
        }
    }
}

fn pattern(x: f32, y: f32) -> Pixel {
    let fraction = (x.atan2(-y) / std::f32::consts::TAU).rem_euclid(1.) * 6.;
    let index = (fraction as usize).min(5);
    let mix = fraction - index as f32;
    let [r, g, b] = std::array::from_fn(|channel| {
        let a = STOPS[index][channel] as f32;
        a + (STOPS[index + 1][channel] as f32 - a) * mix
    });
    [r, g, b, 1.]
}

// Walk rows or columns with the same rolling window, preserving premultiplied alpha.
fn blur(
    src: &[Pixel],
    dst: &mut [Pixel],
    len: usize,
    lines: usize,
    radius: usize,
    along: usize,
    across: usize,
) {
    let norm = ((radius * 2 + 1) as f32).recip();
    for line in 0..lines {
        let start = line * across;
        let mut sum = src[start].map(|channel| channel * (radius + 1) as f32);
        for i in 1..=radius {
            let pixel = src[start + i.min(len - 1) * along];
            for (sum, component) in sum.iter_mut().zip(pixel) {
                *sum += component;
            }
        }
        for i in 0..len {
            dst[start + i * along] = sum.map(|channel| channel * norm);
            let add = src[start + (i + radius + 1).min(len - 1) * along];
            let sub = src[start + i.saturating_sub(radius) * along];
            for j in 0..4 {
                sum[j] += add[j] - sub[j];
            }
        }
    }
}
