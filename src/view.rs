use crate::{
    config::{
        ANIMATED_BASE, Background, BackgroundMode, Color, PALETTE_NAMES, THEME_PRESETS, Theme,
    },
    dialogs::colorref,
    layout::{BOARD_WIDTH, KEYS},
    ui::{Action, App, AssignmentType, COPY_TOAST_DURATION, COPY_TOAST_MOTION, Field, Page},
    wide,
};
use std::{io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, POINT, RECT},
    Graphics::{
        Dwm::{
            DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DwmSetWindowAttribute,
        },
        Gdi::*,
    },
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

const PANEL: usize = 1;
const MODAL: usize = 2;
const KEY: usize = 3;
const KEY_TEXT: usize = 4;
const BUTTON: usize = 5;
const ACCENT: usize = 7;
const ON_ACCENT: usize = 8;
const TEXT: usize = 9;
const MUTED: usize = 10;
const ALERT: usize = 11;
const MARGIN: f32 = 29.;
const KEY_GAP: f32 = 4.;
const PANEL_OPACITY: u8 = 140; // 55% alpha
const SETTINGS_ROW_GAP: f32 = 12.;
const SETTINGS_COLUMN_GAP: f32 = 13.;

#[derive(Clone, Copy)]
enum TextRole {
    Heading,
    Body,
    Secondary,
    Key,
    Button,
    PrimaryButton,
    Navigation,
    Status,
}

const TEXT_STYLES: [(f32, i32); 8] = [
    (19., 700),
    (14., 400),
    (12., 400),
    (13., 500),
    (14., 400),
    (14., 600),
    (14., 600),
    (12., 400),
];

pub struct Hit {
    pub rect: RECT,
    pub action: Action,
}

#[derive(Clone, Copy)]
struct BoxRect(f32, f32, f32, f32);

impl BoxRect {
    fn px(self, scale: f32) -> RECT {
        let Self(x, y, width, height) = self;
        RECT {
            left: (x * scale).round() as i32,
            top: (y * scale).round() as i32,
            right: ((x + width) * scale).round() as i32,
            bottom: ((y + height) * scale).round() as i32,
        }
    }

    fn inset(self, offset: f32) -> Self {
        Self(
            self.0 + offset,
            self.1 + offset,
            self.2 - offset * 2.,
            self.3 - offset * 2.,
        )
    }
}

struct Canvas<'a> {
    dc: HDC,
    blend: HDC,
    scale: f32,
    width: f32,
    height: f32,
    theme: &'a Theme,
    fonts: [HFONT; TEXT_STYLES.len()],
    hits: Vec<Hit>,
    hover: Option<Action>,
    focus: Option<Action>,
}

pub fn scale(window: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(window) };
    if dpi == 0 { 1. } else { dpi as f32 / 96. }
}

fn font(family: &str, size: i32, weight: i32) -> HFONT {
    let family = match (family, weight) {
        ("Inter", 500) => "Inter Medium",
        ("Inter", 600) => "Inter SemiBold",
        _ => family,
    };
    unsafe {
        CreateFontW(
            -size,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            OUT_DEFAULT_PRECIS.into(),
            CLIP_DEFAULT_PRECIS.into(),
            ANTIALIASED_QUALITY.into(),
            DEFAULT_PITCH.into(),
            wide(family).as_ptr(),
        )
    }
}

pub struct InterFonts(Vec<HANDLE>);

impl InterFonts {
    pub fn load() -> io::Result<Self> {
        let files: [&[u8]; 4] = [
            include_bytes!("../assets/fonts/Inter-400.ttf"),
            include_bytes!("../assets/fonts/Inter-500.ttf"),
            include_bytes!("../assets/fonts/Inter-600.ttf"),
            include_bytes!("../assets/fonts/Inter-700.ttf"),
        ];
        let mut fonts = Self(Vec::with_capacity(files.len()));
        for bytes in files {
            let mut count = 0;
            let handle = unsafe {
                AddFontMemResourceEx(
                    bytes.as_ptr().cast(),
                    bytes.len() as u32,
                    std::ptr::null(),
                    &raw mut count,
                )
            };
            if handle.is_null() {
                return Err(io::Error::other(
                    "Windows could not load the bundled Inter typeface",
                ));
            }
            fonts.0.push(handle);
        }
        Ok(fonts)
    }
}

impl Drop for InterFonts {
    fn drop(&mut self) {
        for &handle in &self.0 {
            unsafe { RemoveFontMemResourceEx(handle) };
        }
    }
}

impl Canvas<'_> {
    fn swatch(&self, index: usize) -> Color {
        self.theme.colors[index]
    }

    fn surface(&self, r: BoxRect, fill: Color, outline: Color, radius: f32) {
        let radius = radius.min(r.2.min(r.3) / 2.);
        let r = r.px(self.scale);
        let rounding = (2. * radius * self.scale).round() as i32;
        unsafe {
            let old_pen = SelectObject(self.dc, GetStockObject(DC_PEN));
            let old_brush = SelectObject(self.dc, GetStockObject(DC_BRUSH));
            SetDCPenColor(self.dc, colorref(outline));
            SetDCBrushColor(self.dc, colorref(fill));
            if rounding == 0 {
                Rectangle(self.dc, r.left, r.top, r.right, r.bottom);
            } else {
                RoundRect(
                    self.dc, r.left, r.top, r.right, r.bottom, rounding, rounding,
                );
            }
            SelectObject(self.dc, old_pen);
            SelectObject(self.dc, old_brush);
        }
    }

    fn glass(&self, r: BoxRect, color: Color, opacity: u8, radius: f32) {
        let radius = radius.min(r.2.min(r.3) / 2.);
        if self.blend.is_null() {
            self.surface(r, color, color, radius);
            return;
        }
        let r = r.px(self.scale);
        let diameter = (2. * radius * self.scale).round() as i32;
        unsafe {
            let clip = if diameter > 0 {
                CreateRoundRectRgn(r.left, r.top, r.right + 1, r.bottom + 1, diameter, diameter)
            } else {
                CreateRectRgn(r.left, r.top, r.right, r.bottom)
            };
            if clip.is_null() {
                return;
            }
            SetPixelV(self.blend, 0, 0, colorref(color));
            SelectClipRgn(self.dc, clip);
            GdiAlphaBlend(
                self.dc,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                self.blend,
                0,
                0,
                1,
                1,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: opacity,
                    AlphaFormat: 0,
                },
            );
            SelectClipRgn(self.dc, null_mut());
            DeleteObject(clip);
        }
    }

    fn outline(&self, r: BoxRect, color: Color, radius: f32) {
        let radius = radius.min(r.2.min(r.3) / 2.);
        let r = r.px(self.scale);
        let diameter = (2. * radius * self.scale).round() as i32;
        unsafe {
            let pen = SelectObject(self.dc, GetStockObject(DC_PEN));
            let brush = SelectObject(self.dc, GetStockObject(NULL_BRUSH));
            SetDCPenColor(self.dc, colorref(color));
            if diameter == 0 {
                Rectangle(self.dc, r.left, r.top, r.right, r.bottom);
            } else {
                RoundRect(
                    self.dc, r.left, r.top, r.right, r.bottom, diameter, diameter,
                );
            }
            SelectObject(self.dc, pen);
            SelectObject(self.dc, brush);
        }
    }

    fn dot(&self, r: BoxRect, color: Color) {
        self.surface(r, color, color, r.2);
    }

    fn stroke<const N: usize>(&self, points: [(f32, f32); N], color: Color) {
        let points = points.map(|(x, y)| POINT {
            x: (x * self.scale).round() as i32,
            y: (y * self.scale).round() as i32,
        });
        unsafe {
            let pen = SelectObject(self.dc, GetStockObject(DC_PEN));
            SetDCPenColor(self.dc, colorref(color));
            Polyline(self.dc, points.as_ptr(), points.len() as i32);
            SelectObject(self.dc, pen);
        }
    }

    fn enter_key(&self, x: f32, top: f32, unit: f32, fill: Color, outline: Color) {
        // The ISO Enter is a single stepped keycap. The lower section is indented
        // to leave room for the neighboring key to its left.
        let left = x + 13.5 * unit;
        let right = x + 14.5 * unit - KEY_GAP;
        let step = x + 13.75 * unit;
        // Put the step between rows, clear of the Ç key's top edge.
        let middle = top + unit - KEY_GAP / 2.;
        let bottom = top + 2. * unit - KEY_GAP;
        let points = [
            (left, top),
            (right, top),
            (right, bottom),
            (step, bottom),
            (step, middle),
            (left, middle),
        ];
        unsafe {
            let pen = SelectObject(self.dc, GetStockObject(DC_PEN));
            let brush = SelectObject(self.dc, GetStockObject(DC_BRUSH));
            SetDCPenColor(self.dc, colorref(fill));
            SetDCBrushColor(self.dc, colorref(fill));
            let pixels = points.map(|(x, y)| POINT {
                x: (x * self.scale).round() as i32,
                y: (y * self.scale).round() as i32,
            });
            Polygon(self.dc, pixels.as_ptr(), pixels.len() as i32);
            SelectObject(self.dc, pen);
            SelectObject(self.dc, brush);
        }
        self.stroke(
            [
                (left, top),
                (right, top),
                (right, bottom),
                (step, bottom),
                (step, middle),
                (left, middle),
                (left, top),
            ],
            outline,
        );
    }

    fn text(&self, r: BoxRect, value: &str, face: TextRole, color: usize, align: u32) {
        if value.is_empty() {
            return;
        }
        let mut r = r.px(self.scale);
        let value = wide(value);
        unsafe {
            let previous = SelectObject(self.dc, self.fonts[face as usize]);
            SetBkMode(self.dc, TRANSPARENT as i32);
            SetTextColor(self.dc, colorref(self.swatch(color)));
            DrawTextW(
                self.dc,
                value.as_ptr(),
                value.len() as i32 - 1,
                &mut r,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(self.dc, previous);
        }
    }

    fn left(&self, r: BoxRect, value: &str, face: TextRole, color: usize) {
        self.text(r, value, face, color, DT_LEFT);
    }

    fn button(&mut self, r: BoxRect, value: &str, action: Action, primary: bool) {
        let hover = self.hover == Some(action);
        let focus = self.focus == Some(action);
        let radius = 4.;
        if primary {
            self.surface(r, self.swatch(ACCENT), self.swatch(ACCENT), radius);
        } else {
            self.glass(r, self.swatch(BUTTON), 100, radius);
            if hover || focus {
                self.glass(r, self.swatch(ACCENT), 33, radius);
            }
        }
        if focus {
            self.outline(r.inset(-2.), self.swatch(ACCENT), focus_radius(radius));
        }
        self.text(
            BoxRect(r.0 + 8., r.1, r.2 - 16., r.3),
            value,
            if primary {
                TextRole::PrimaryButton
            } else {
                TextRole::Button
            },
            if primary { ON_ACCENT } else { TEXT },
            DT_CENTER,
        );
        self.hits.push(Hit {
            rect: r.px(self.scale),
            action,
        });
    }

    fn card(&self, r: BoxRect, radius: f32) {
        self.glass(r, self.swatch(PANEL), PANEL_OPACITY, radius);
        self.outline(r, mix(self.swatch(PANEL), self.swatch(TEXT), 28), radius);
    }
}

fn focus_radius(radius: f32) -> f32 {
    if radius == 0. { 0. } else { radius + 2. }
}

fn mix(base: Color, tint: Color, percent: u16) -> Color {
    std::array::from_fn(|i| {
        ((u16::from(base[i]) * (100 - percent) + u16::from(tint[i]) * percent) / 100) as u8
    })
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    original: HGDIOBJ,
    pixels: *mut u32,
}

impl Surface {
    fn new(reference: HDC, width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(reference);
            if dc.is_null() {
                return None;
            }
            let mut pixels = null_mut();
            let bitmap =
                CreateDIBSection(reference, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            let original = if bitmap.is_null() {
                null_mut()
            } else {
                SelectObject(dc, bitmap)
            };
            if original.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                original,
                pixels: pixels.cast(),
            })
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.original);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

struct Layers {
    size: (i32, i32, u32),
    frame: Surface,
    controls: Surface,
    brush: Surface,
}

impl Layers {
    fn new(reference: HDC, size: (i32, i32, u32)) -> Option<Self> {
        let (width, height, _) = size;
        Some(Self {
            size,
            frame: Surface::new(reference, width, height)?,
            controls: Surface::new(reference, width, height)?,
            brush: Surface::new(reference, 1, 1)?,
        })
    }

    fn rebuild_controls(&mut self, app: &App, width: i32, height: i32, scale: f32) -> Vec<Hit> {
        let count = width as usize * height as usize;
        unsafe {
            GdiFlush();
            self.controls.pixels.write_bytes(0, count);
            self.frame.pixels.write_bytes(255, count);
        }
        let fonts = create_fonts(scale);
        let hits = draw_controls(
            app,
            self.controls.dc,
            self.brush.dc,
            width,
            height,
            scale,
            fonts,
        );
        draw_controls(
            app,
            self.frame.dc,
            self.brush.dc,
            width,
            height,
            scale,
            fonts,
        );
        unsafe {
            for font in fonts {
                DeleteObject(font);
            }
            GdiFlush();
            let dark = std::slice::from_raw_parts_mut(self.controls.pixels, count);
            let light = std::slice::from_raw_parts(self.frame.pixels, count);
            // Recover alpha from the same controls drawn over black and white.
            // The color over black is already premultiplied for GdiAlphaBlend.
            for (dark, light) in dark.iter_mut().zip(light) {
                let [b, g, r, _] = dark.to_le_bytes();
                let [lb, lg, lr, _] = light.to_le_bytes();
                let transparent = lb
                    .saturating_sub(b)
                    .min(lg.saturating_sub(g))
                    .min(lr.saturating_sub(r));
                *dark = u32::from_le_bytes([b, g, r, 255 - transparent]);
            }
        }
        hits
    }
}

#[derive(Default)]
pub struct RenderCache(Option<Layers>);

fn paint_static_background(dc: HDC, width: i32, height: i32, background: &Background) {
    let mut color = background.solid;
    if background.mode == BackgroundMode::Gradient {
        let vertex = |x, y, [r, g, b]: Color| TRIVERTEX {
            x,
            y,
            Red: u16::from(r) << 8,
            Green: u16::from(g) << 8,
            Blue: u16::from(b) << 8,
            Alpha: 0,
        };
        let vertices = [
            vertex(0, 0, background.gradient[0]),
            vertex(width, height, background.gradient[1]),
        ];
        let mesh = GRADIENT_RECT {
            UpperLeft: 0,
            LowerRight: 1,
        };
        if unsafe {
            GdiGradientFill(
                dc,
                vertices.as_ptr(),
                vertices.len() as u32,
                (&raw const mesh).cast(),
                1,
                GRADIENT_FILL_RECT_V,
            )
        } != 0
        {
            return;
        }
        color = background.gradient[0];
    }
    unsafe {
        SetDCBrushColor(dc, colorref(color));
        FillRect(
            dc,
            &RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            },
            GetStockObject(DC_BRUSH),
        );
    }
}

pub fn paint(app: &mut App, window: HWND, dc: HDC) {
    let mut rect = RECT::default();
    unsafe { GetClientRect(window, &mut rect) };
    let (width, height) = (rect.right, rect.bottom);
    if width <= 0 || height <= 0 {
        return;
    }
    let scale = scale(window);
    let size = (width, height, scale.to_bits());
    let mut drawing = std::mem::take(&mut app.drawing);
    if drawing.0.as_ref().is_none_or(|layers| layers.size != size) {
        drawing.0 = Layers::new(dc, size);
        app.controls_dirty.set(true);
    }
    let base = app.config.theme.colors[ANIMATED_BASE];
    let background = &app.config.background;
    if let Some(layers) = drawing.0.as_mut() {
        if app.controls_dirty.replace(false) {
            app.hits = layers.rebuild_controls(app, width, height, scale);
        }
        unsafe {
            if background.mode == BackgroundMode::Animated {
                // Finish GDI access to the DIB before updating its pixels directly.
                GdiFlush();
                let pixels = std::slice::from_raw_parts_mut(
                    layers.frame.pixels,
                    width as usize * height as usize,
                );
                app.backdrop.rasterize(pixels, width, height, scale, base);
            } else {
                paint_static_background(layers.frame.dc, width, height, background);
            }
            GdiAlphaBlend(
                layers.frame.dc,
                0,
                0,
                width,
                height,
                layers.controls.dc,
                0,
                0,
                width,
                height,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                },
            );
            BitBlt(dc, 0, 0, width, height, layers.frame.dc, 0, 0, SRCCOPY);
        }
    } else {
        if background.mode == BackgroundMode::Animated {
            app.backdrop.draw(dc, width, height, scale, base);
        } else {
            paint_static_background(dc, width, height, background);
        }
        let fonts = create_fonts(scale);
        app.hits = draw_controls(app, dc, null_mut(), width, height, scale, fonts);
        unsafe {
            for font in fonts {
                DeleteObject(font);
            }
        }
    }
    app.drawing = drawing;
}

fn create_fonts(scale: f32) -> [HFONT; TEXT_STYLES.len()] {
    TEXT_STYLES.map(|(size, weight)| font("Inter", (size * scale).round() as i32, weight))
}

pub fn input_font(scale: f32) -> HFONT {
    font("Inter", (18. * scale).round() as i32, 400)
}

fn draw_controls(
    app: &App,
    dc: HDC,
    blend: HDC,
    width: i32,
    height: i32,
    scale: f32,
    fonts: [HFONT; TEXT_STYLES.len()],
) -> Vec<Hit> {
    let mut painter = Canvas {
        dc,
        blend,
        scale,
        width: width as f32 / scale,
        height: height as f32 / scale,
        theme: &app.config.theme,
        fonts,
        hits: Vec::new(),
        hover: app.hover,
        focus: app.keyboard_focus,
    };
    header(&mut painter, app);
    match app.page {
        Page::Keyboard => keyboard(&mut painter, app),
        Page::Settings => settings(&mut painter, app),
    }
    footer(&painter, app);
    if let Some(editor) = &app.editor {
        editor_overlay(&mut painter, editor.field, app);
    }
    window_controls(&mut painter);
    painter.hits
}

fn navigation_bounds(width: f32) -> BoxRect {
    BoxRect((width - 246.) / 2., 22., 246., 54.)
}

fn control_bounds(width: f32) -> BoxRect {
    BoxRect(width - 89., 10., 78., 28.)
}

pub fn drag_area(window: HWND, client_width: i32, point: POINT) -> bool {
    let scale = scale(window);
    let width = client_width as f32 / scale;
    if point.y < 0 || point.y >= (78. * scale).round() as i32 {
        return false;
    }
    ![navigation_bounds(width), control_bounds(width)]
        .into_iter()
        .any(|area| {
            let area = area.px(scale);
            point.x >= area.left
                && point.x < area.right
                && point.y >= area.top
                && point.y < area.bottom
        })
}

fn window_controls(p: &mut Canvas<'_>) {
    let bounds = control_bounds(p.width);
    for (index, (action, fill, glyph)) in [
        (Action::ExpandWindow, [40, 200, 64], [12, 72, 23]),
        (Action::MinimizeWindow, [254, 188, 46], [93, 59, 9]),
        (Action::CloseWindow, [255, 95, 87], [98, 21, 21]),
    ]
    .into_iter()
    .enumerate()
    {
        let r = BoxRect(bounds.0 + index as f32 * 26., bounds.1, 26., bounds.3);
        let (x, y) = (r.0 + r.2 / 2., r.1 + r.3 / 2.);
        let button = BoxRect(x - 8.8, y - 8.8, 17.6, 17.6);
        let focused = p.focus == Some(action);
        let hovered = p.hover == Some(action);
        let color = if hovered {
            mix(fill, [255; 3], 23)
        } else {
            fill
        };
        p.surface(button, color, color, 4.);
        if focused {
            p.outline(button.inset(-3.), p.swatch(TEXT), 6.);
        }
        match action {
            Action::ExpandWindow => {
                p.stroke([(x - 3., y + 3.), (x + 3., y - 3.)], glyph);
                p.stroke(
                    [(x + 0.5, y - 3.), (x + 3., y - 3.), (x + 3., y - 0.5)],
                    glyph,
                );
                p.stroke(
                    [(x - 3., y + 0.5), (x - 3., y + 3.), (x - 0.5, y + 3.)],
                    glyph,
                );
            }
            Action::MinimizeWindow => p.stroke([(x - 3.5, y), (x + 3.5, y)], glyph),
            Action::CloseWindow => {
                p.stroke([(x - 3., y - 3.), (x + 3., y + 3.)], glyph);
                p.stroke([(x - 3., y + 3.), (x + 3., y - 3.)], glyph);
            }
            _ => (),
        }
        p.hits.push(Hit {
            rect: r.px(p.scale),
            action,
        });
    }
}

fn header(p: &mut Canvas<'_>, app: &App) {
    let nav = navigation_bounds(p.width);
    let panel = mix(p.swatch(PANEL), p.swatch(BUTTON), 34);
    p.surface(nav, panel, panel, 4.);
    for (index, (page, label)) in [(Page::Keyboard, "Keyboard"), (Page::Settings, "Settings")]
        .into_iter()
        .enumerate()
    {
        let action = Action::Page(page);
        let r = BoxRect(nav.0 + 8. + index as f32 * 116., nav.1 + 8., 114., 38.);
        let active = app.page == page;
        let focus = p.focus == Some(action);
        let hover = p.hover == Some(action);
        if active || hover {
            let tint = if active { 43 } else { 18 };
            let fill = mix(panel, p.swatch(ACCENT), tint);
            p.surface(r, fill, fill, 0.);
        }
        if focus {
            p.outline(r.inset(-2.), p.swatch(TEXT), 0.);
        }
        p.text(r, label, TextRole::Navigation, TEXT, DT_CENTER);
        p.hits.push(Hit {
            rect: r.px(p.scale),
            action,
        });
    }
}

fn keyboard(p: &mut Canvas<'_>, app: &App) {
    let profile = app.config.active();
    let right = p.width - MARGIN;
    p.button(
        BoxRect(MARGIN, 97., 231., 37.),
        &format!("{}  ▾", profile.name),
        Action::SelectProfile,
        false,
    );
    p.button(
        BoxRect(MARGIN + 241., 97., 128., 37.),
        if app.shifted {
            "Hypershift ▪"
        } else {
            "Standard ▾"
        },
        Action::ToggleHypershift,
        app.shifted,
    );
    p.button(
        BoxRect(right - 203., 97., 203., 37.),
        &format!("Layer brightness  {}%", profile.brightness(app.shifted)),
        Action::ProfileBrightness,
        false,
    );

    let top = 159.;
    let unit = ((p.width - MARGIN * 2. - 16.) / BOARD_WIDTH)
        .min((p.height - top - 165.) / 6.96)
        .max(17.);
    let deck_height = unit * 6.96 + 22.;
    let origin = (p.width - unit * BOARD_WIDTH) / 2.;
    for (index, key) in KEYS.iter().enumerate() {
        let row_gap = if key.y >= 1. { 0.27 } else { 0. };
        let r = BoxRect(
            origin + key.x * unit,
            top + 13. + (key.y + row_gap) * unit,
            key.width * unit - KEY_GAP,
            key.height * unit - KEY_GAP,
        );
        let light = profile
            .light(key.led, app.shifted)
            .map(|light| light.effective(profile.brightness(app.shifted)));
        let base = p.swatch(KEY);
        let mut fill = light
            .filter(|rgb| *rgb != [0, 0, 0])
            .map_or(base, |rgb| mix(base, rgb, 19));
        let action = Action::SelectKey(index);
        if app.selected == index || p.hover == Some(action) {
            fill = mix(fill, p.swatch(ACCENT), 24);
        }
        if key.scan == 28 {
            let upper = BoxRect(
                origin + 13.5 * unit,
                top + 13. + 2.27 * unit,
                unit - KEY_GAP,
                unit - KEY_GAP / 2.,
            );
            let outline = if p.focus == Some(action) {
                p.swatch(TEXT)
            } else {
                fill
            };
            p.enter_key(origin, upper.1, unit, fill, outline);
            p.hits.push(Hit {
                rect: upper.px(p.scale),
                action,
            });
        } else {
            let radius = 1.;
            p.surface(r, fill, fill, radius);
            if p.focus == Some(action) {
                p.outline(r.inset(-2.), p.swatch(TEXT), focus_radius(radius));
            }
        }
        let name = if key.scan == 28 {
            "↵"
        } else if key.scan == 14 {
            "⌫"
        } else {
            key.label
        };
        p.text(
            BoxRect(r.0 + 1., r.1, r.2 - 2., r.3 - 1.),
            name,
            TextRole::Key,
            KEY_TEXT,
            DT_CENTER,
        );
        if profile.bindings(app.shifted).contains_key(&key.scan)
            || profile.hypershift.hold_key() == Some(key.scan)
        {
            p.dot(BoxRect(r.0 + r.2 - 8., r.1 + 4., 4., 4.), p.swatch(ACCENT));
        }
        p.hits.push(Hit {
            rect: r.px(p.scale),
            action,
        });
    }
    let y = top + deck_height + 13.;
    let bar_width = 574.;
    let bar_x = (p.width - bar_width) / 2.;
    p.card(BoxRect(bar_x, y, bar_width, 68.), 3.);
    let key = app.key();
    let light = profile.light(key.led, app.shifted);
    p.left(
        BoxRect(bar_x + 15., y + 15., 112., 37.),
        key.label,
        TextRole::Heading,
        TEXT,
    );
    let lighting_x = bar_x + 133.;
    p.button(
        BoxRect(lighting_x, y + 15., 125., 37.),
        &light.map_or_else(
            || "Set color".into(),
            |l| format!("#{:02X}{:02X}{:02X}", l.color[0], l.color[1], l.color[2]),
        ),
        Action::SetLightColor,
        false,
    );
    p.button(
        BoxRect(lighting_x + 132., y + 15., 103., 37.),
        &format!("{}%  light", light.map_or(100, |l| l.brightness)),
        Action::SetLightBrightness,
        false,
    );
    let assignment_x = lighting_x + 264.;
    let binding = profile.bindings(app.shifted).get(&key.scan);
    let hold = profile.hypershift.hold_key() == Some(key.scan);
    if key.scan != 0 && !hold {
        p.button(
            BoxRect(assignment_x, y + 15., 162., 37.),
            if binding.is_some() {
                "Edit assignment"
            } else {
                "Assign key"
            },
            Action::Assignment,
            true,
        );
    }
}

fn settings(p: &mut Canvas<'_>, app: &App) {
    let width = p.width - 2. * MARGIN;
    let left = (width * 0.42).min(442.);
    profiles(p, app, MARGIN, left);
    let columns = SETTINGS_COLUMN_GAP;
    theme_settings(p, app, MARGIN + left + columns, width - left - columns);
    background_settings(p, app, MARGIN, width);
    if app.editor.is_none()
        && let Some(started) = app.copy_toast
    {
        copy_feedback(p, started.elapsed());
    }
}

fn background_settings(p: &mut Canvas<'_>, app: &App, x: f32, width: f32) {
    let top = 503.;
    p.card(BoxRect(x, top, width, 84.), 3.);
    let left = x + 17.;
    p.left(
        BoxRect(left, top + 6., 180., 26.),
        "Background",
        TextRole::Heading,
        TEXT,
    );
    let background = &app.config.background;
    for (index, (mode, label)) in [
        (BackgroundMode::Animated, "Animated"),
        (BackgroundMode::Solid, "Single color"),
        (BackgroundMode::Gradient, "Gradient"),
    ]
    .into_iter()
    .enumerate()
    {
        p.button(
            BoxRect(left + index as f32 * 112., top + 39., 104., 29.),
            label,
            Action::BackgroundMode(mode),
            background.mode == mode,
        );
    }
    let color_x = left + 350.;
    let cell = ((width - 384.) / 2.).min(184.);
    match background.mode {
        BackgroundMode::Animated => color_setting(
            p,
            BoxRect(color_x, top + 30., cell, 45.),
            PALETTE_NAMES[ANIMATED_BASE],
            p.swatch(ANIMATED_BASE),
            Action::ThemeColor(ANIMATED_BASE),
        ),
        BackgroundMode::Solid => color_setting(
            p,
            BoxRect(color_x, top + 30., cell, 45.),
            "Background color",
            background.solid,
            Action::SolidColor,
        ),
        BackgroundMode::Gradient => {
            for (index, label) in ["Top color", "Bottom color"].into_iter().enumerate() {
                color_setting(
                    p,
                    BoxRect(color_x + index as f32 * cell, top + 30., cell, 45.),
                    label,
                    background.gradient[index],
                    Action::GradientColor(index),
                );
            }
        }
    }
}

fn profiles(p: &mut Canvas<'_>, app: &App, x: f32, width: f32) {
    let profile = 101.;
    let hypershift = profile + 105. + SETTINGS_ROW_GAP;
    let backups = hypershift + 52. + SETTINGS_ROW_GAP;
    let imports = backups + 116. + SETTINGS_ROW_GAP;
    p.card(BoxRect(x, profile, width, 105.), 4.);
    p.card(BoxRect(x, hypershift, width, 52.), 4.);
    p.card(BoxRect(x, backups, width, imports + 81. - backups), 4.);

    let inner = x + 17.;
    let right = x + width - 17.;
    let half = (right - inner - 8.) / 2.;
    p.left(
        BoxRect(inner, profile + 9., 130., 24.),
        "Profiles",
        TextRole::Heading,
        TEXT,
    );
    p.button(
        BoxRect(inner, profile + 36., right - inner, 28.),
        &format!("{}  ▾", app.config.active().name),
        Action::SelectProfile,
        false,
    );
    p.button(
        BoxRect(inner, profile + 70., half, 26.),
        "Rename",
        Action::Rename,
        false,
    );
    p.button(
        BoxRect(right - half, profile + 70., half, 26.),
        "New profile",
        Action::New,
        true,
    );

    p.left(
        BoxRect(inner, hypershift + 8., 125., 25.),
        "Hypershift",
        TextRole::Heading,
        TEXT,
    );
    let hold_key = match app.config.active().hypershift.trigger {
        Some(0x11d) => "Right Ctrl",
        Some(29) => "Left Ctrl",
        Some(scan) => KEYS
            .iter()
            .find(|key| key.scan == scan)
            .map_or("", |key| key.label),
        None => "Off",
    };

    p.button(
        BoxRect(right - 138., hypershift + 7., 138., 29.),
        &format!("{hold_key}  ▾"),
        Action::HypershiftKey,
        false,
    );
    p.left(
        BoxRect(inner, backups + 8., 120., 25.),
        "Backups",
        TextRole::Heading,
        TEXT,
    );
    p.button(
        BoxRect(right - 133., backups + 9., 133., 28.),
        "Choose folder",
        Action::BackupFolder,
        false,
    );
    if let Some(folder) = &app.config.backup_folder {
        let row = BoxRect(inner, backups + 40., right - inner, 25.);
        p.left(row, &folder.to_string_lossy(), TextRole::Secondary, MUTED);
        if p.focus == Some(Action::CopyBackupPath) {
            p.outline(row.inset(-2.), p.swatch(ACCENT), 0.);
        }
        p.hits.push(Hit {
            rect: row.px(p.scale),
            action: Action::CopyBackupPath,
        });
    }
    p.button(
        BoxRect(inner, backups + 72., half, 29.),
        "Back up now",
        Action::Backup,
        false,
    );
    p.button(
        BoxRect(right - half, backups + 72., half, 29.),
        "Restore backup",
        Action::Restore,
        false,
    );

    p.left(
        BoxRect(inner, imports + 8., 180., 25.),
        "Razer imports",
        TextRole::Heading,
        TEXT,
    );
    p.button(
        BoxRect(inner, imports + 38., half, 29.),
        "Import Synapse 4",
        Action::Synapse,
        false,
    );
    p.button(
        BoxRect(right - half, imports + 38., half, 29.),
        "Import Chroma",
        Action::Chroma,
        false,
    );
}

fn theme_settings(p: &mut Canvas<'_>, app: &App, x: f32, width: f32) {
    p.card(BoxRect(x, 101., width, 390.), 2.);
    let left = x + 17.;
    let right = x + width - 17.;
    let theme_name = THEME_PRESETS
        .iter()
        .find(|preset| preset.matches(&app.config.theme))
        .map_or("Choose theme", |preset| preset.name);
    p.button(
        BoxRect(left, 110., 166., 29.),
        &format!("{theme_name}  ▾"),
        Action::SelectTheme,
        false,
    );
    p.button(
        BoxRect(right - 133., 110., 133., 29.),
        "Restore defaults",
        Action::ResetTheme,
        false,
    );
    let cell = (right - left - 9.) / 2.;
    for (i, label) in PALETTE_NAMES.iter().enumerate().skip(1) {
        let slot = i - 1;
        let x = left + (slot % 2) as f32 * (cell + 9.);
        let y = 149. + (slot / 2) as f32 * 51.;
        color_setting(
            p,
            BoxRect(x, y, cell, 45.),
            label,
            p.swatch(i),
            Action::ThemeColor(i),
        );
    }
}

fn color_setting(p: &mut Canvas<'_>, r: BoxRect, label: &str, rgb: Color, action: Action) {
    let BoxRect(x, y, width, height) = r;
    if p.hover == Some(action) || p.focus == Some(action) {
        p.glass(r, p.swatch(ACCENT), 33, 10.);
        if p.focus == Some(action) {
            p.outline(r.inset(-2.), p.swatch(TEXT), 12.);
        }
    }
    p.surface(BoxRect(x + 5., y + 7., 30., 30.), rgb, rgb, 7.);
    p.left(
        BoxRect(x + 43., y, width - 46., height),
        label,
        TextRole::Body,
        TEXT,
    );
    p.hits.push(Hit {
        rect: r.px(p.scale),
        action,
    });
}

fn copy_feedback(p: &Canvas<'_>, elapsed: std::time::Duration) {
    let remaining = COPY_TOAST_DURATION.saturating_sub(elapsed);
    if remaining.is_zero() {
        return;
    }
    let Some(anchor) = p
        .hits
        .iter()
        .find(|hit| hit.action == Action::CopyBackupPath)
    else {
        return;
    };
    let progress = elapsed.min(remaining).as_secs_f32() / COPY_TOAST_MOTION.as_secs_f32();
    let slide = 8. * (1. - progress.min(1.)).powi(2);
    let width = 122.;
    let x = (anchor.rect.left + anchor.rect.right) as f32 / (2. * p.scale) - width / 2.;
    let y = anchor.rect.top as f32 / p.scale - 31. + slide;
    let bounds = BoxRect(x, y, width, 29.);
    p.surface(bounds, p.swatch(ACCENT), p.swatch(ACCENT), 6.);
    p.text(
        bounds,
        "Path copied",
        TextRole::Status,
        ON_ACCENT,
        DT_CENTER,
    );
}

fn footer(p: &Canvas<'_>, app: &App) {
    if app.notice.is_empty() {
        return;
    }
    let y = p.height - 37.;
    p.left(
        BoxRect(MARGIN, y + 4., p.width - MARGIN * 2., 28.),
        &app.notice,
        TextRole::Status,
        if app.error { ALERT } else { MUTED },
    );
}

fn editor_box(w: f32, h: f32, field: Field) -> BoxRect {
    let size = if matches!(field, Field::Assignment) {
        324.
    } else {
        192.
    };
    BoxRect((w - 466.) / 2., (h - size) / 2., 466., size)
}

fn input_box(panel: BoxRect, field: Field) -> BoxRect {
    BoxRect(
        panel.0 + 19.,
        panel.1
            + if matches!(field, Field::Assignment) {
                140.
            } else {
                80.
            },
        panel.2 - 38.,
        if matches!(field, Field::Assignment) {
            104.
        } else {
            34.
        },
    )
}

pub fn editor_input(window: HWND, field: Field) -> RECT {
    let mut rect = RECT::default();
    unsafe { GetClientRect(window, &mut rect) };
    let zoom = scale(window);
    input_box(
        editor_box(rect.right as f32 / zoom, rect.bottom as f32 / zoom, field),
        field,
    )
    .inset(3.)
    .px(zoom)
}

fn editor_overlay(p: &mut Canvas<'_>, field: Field, app: &App) {
    p.hits.clear();
    p.glass(BoxRect(0., 0., p.width, p.height), p.swatch(MODAL), 170, 0.);
    let panel = editor_box(p.width, p.height, field);
    p.card(panel, 3.);
    p.left(
        BoxRect(panel.0 + 19., panel.1 + 13., panel.2 - 38., 29.),
        field.title(),
        TextRole::Heading,
        TEXT,
    );
    let message = if app.error && !app.notice.is_empty() {
        &app.notice
    } else {
        field.help()
    };
    p.left(
        BoxRect(panel.0 + 19., panel.1 + 46., panel.2 - 38., 23.),
        message,
        TextRole::Secondary,
        if app.error { ALERT } else { MUTED },
    );
    if let Field::Assignment = field {
        let kind = app
            .editor
            .as_ref()
            .map(|editor| editor.assignment_type)
            .unwrap_or(AssignmentType::Website);
        let x = panel.0 + 19.;
        let width = (panel.2 - 38. - 18.) / 4.;
        for (index, option) in [
            AssignmentType::Website,
            AssignmentType::Executable,
            AssignmentType::File,
            AssignmentType::Text,
        ]
        .into_iter()
        .enumerate()
        {
            p.button(
                BoxRect(x + index as f32 * (width + 6.), panel.1 + 78., width, 34.),
                option.label(),
                Action::AssignmentType(option),
                option == kind,
            );
        }
        let title = match kind {
            AssignmentType::Website => "Website address",
            AssignmentType::Executable => "Executable path",
            AssignmentType::File => "File path",
            AssignmentType::Text => "Text to insert",
        };
        p.left(
            BoxRect(x, panel.1 + 115., 250., 22.),
            title,
            TextRole::Secondary,
            MUTED,
        );
        if matches!(kind, AssignmentType::Executable | AssignmentType::File) {
            p.button(
                BoxRect(panel.0 + panel.2 - 103., panel.1 + 110., 84., 27.),
                "Browse",
                Action::AssignmentBrowse,
                false,
            );
        }
        if app
            .config
            .active()
            .bindings(app.shifted)
            .contains_key(&app.key().scan)
        {
            p.button(
                BoxRect(x, panel.1 + panel.3 - 54., 35., 36.),
                "×",
                Action::AssignmentDelete,
                false,
            );
            p.left(
                BoxRect(x + 43., panel.1 + panel.3 - 54., 112., 36.),
                "Remove",
                TextRole::Secondary,
                MUTED,
            );
        }
    }
    p.surface(
        input_box(panel, field),
        p.swatch(BUTTON),
        p.swatch(BUTTON),
        8.,
    );
    let right = panel.0 + panel.2 - 19.;
    p.button(
        BoxRect(right - 182., panel.1 + panel.3 - 54., 84., 36.),
        "Cancel",
        Action::CancelEdit,
        false,
    );
    p.button(
        BoxRect(right - 90., panel.1 + panel.3 - 54., 90., 36.),
        "Save",
        Action::SaveEdit,
        true,
    );
}

pub fn set_window_appearance(window: HWND) {
    let dark = 1i32;
    let no_border = DWMWA_COLOR_NONE;
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const i32).cast(),
            4,
        );
        DwmSetWindowAttribute(
            window,
            DWMWA_BORDER_COLOR as u32,
            (&no_border as *const u32).cast(),
            4,
        );
    };
}
