use crate::{
    config::{Binding, Color, PALETTE_NAMES, Theme},
    dialogs::colorref,
    layout::{BOARD_WIDTH, KEYS},
    ui::{Action, App, Field, Page},
    wide,
};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::{
        Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
        Gdi::*,
    },
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

const BG: usize = 0;
const PANEL: usize = 1;
const DECK: usize = 2;
const KEY: usize = 3;
const KEY_TEXT: usize = 4;
const BUTTON: usize = 5;
const BORDER: usize = 6;
const ACCENT: usize = 7;
const ON_ACCENT: usize = 8;
const TEXT: usize = 9;
const MUTED: usize = 10;
const ALERT: usize = 11;
const MARGIN: f32 = 29.;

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

#[derive(Clone, Copy)]
enum Face {
    Title,
    Section,
    Body,
    Small,
    Key,
}

struct Canvas<'a> {
    dc: HDC,
    scale: f32,
    width: f32,
    height: f32,
    theme: &'a Theme,
    fonts: [HFONT; 5],
    hits: Vec<Hit>,
    hover: Option<Action>,
    focus: Option<Action>,
}

pub fn scale(window: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(window) };
    if dpi == 0 { 1. } else { dpi as f32 / 96. }
}

pub fn font(family: &str, size: i32, weight: i32) -> HFONT {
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
            CLEARTYPE_QUALITY.into(),
            DEFAULT_PITCH.into(),
            wide(family).as_ptr(),
        )
    }
}

impl Canvas<'_> {
    fn swatch(&self, index: usize) -> Color {
        self.theme.colors[index]
    }

    fn surface(&self, r: BoxRect, fill: Color, outline: Color, radius: f32) {
        let r = r.px(self.scale);
        let rounding = (radius * self.scale).round() as i32;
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

    fn fill(&self, r: BoxRect, color: Color) {
        self.surface(r, color, color, 0.);
    }

    fn dot(&self, r: BoxRect, color: Color) {
        self.surface(r, color, color, r.2);
    }

    fn text(&self, r: BoxRect, value: &str, face: Face, color: usize, align: u32) {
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

    fn left(&self, r: BoxRect, value: &str, face: Face, color: usize) {
        self.text(r, value, face, color, DT_LEFT);
    }

    fn button(&mut self, r: BoxRect, value: &str, action: Action, primary: bool) {
        let hover = self.hover == Some(action);
        let fill = if primary {
            self.swatch(ACCENT)
        } else if hover {
            mix(self.swatch(BUTTON), self.swatch(ACCENT), 14)
        } else {
            self.swatch(BUTTON)
        };
        let outline = if primary || self.focus == Some(action) || hover {
            self.swatch(ACCENT)
        } else {
            self.swatch(BORDER)
        };
        self.surface(r, fill, outline, 10.);
        self.text(
            BoxRect(r.0 + 8., r.1, r.2 - 16., r.3),
            value,
            Face::Body,
            if primary { ON_ACCENT } else { TEXT },
            DT_CENTER,
        );
        self.hits.push(Hit {
            rect: r.px(self.scale),
            action,
        });
    }

    fn card(&self, r: BoxRect) {
        self.surface(r, self.swatch(PANEL), self.swatch(BORDER), 16.);
    }
}

fn mix(base: Color, tint: Color, percent: u16) -> Color {
    std::array::from_fn(|i| {
        ((u16::from(base[i]) * (100 - percent) + u16::from(tint[i]) * percent) / 100) as u8
    })
}

pub fn paint(app: &mut App, window: HWND, dc: HDC) {
    let mut rect = RECT::default();
    let scale = scale(window);
    unsafe {
        GetClientRect(window, &mut rect);
        if rect.right == 0 || rect.bottom == 0 {
            return;
        }
        let memory = CreateCompatibleDC(dc);
        if memory.is_null() {
            return;
        }
        let bitmap = CreateCompatibleBitmap(dc, rect.right, rect.bottom);
        if bitmap.is_null() {
            DeleteDC(memory);
            return;
        }
        let previous = SelectObject(memory, bitmap);
        let fonts =
            [(28., 650), (19., 620), (14., 520), (13., 400), (12., 620)].map(|(size, weight)| {
                font(
                    &app.config.theme.font,
                    (size * scale).round() as i32,
                    weight,
                )
            });
        let mut painter = Canvas {
            dc: memory,
            scale,
            width: rect.right as f32 / scale,
            height: rect.bottom as f32 / scale,
            theme: &app.config.theme,
            fonts,
            hits: Vec::new(),
            hover: app.hover,
            focus: app.keyboard_focus,
        };
        painter.fill(
            BoxRect(0., 0., painter.width, painter.height),
            painter.swatch(BG),
        );
        header(&mut painter, app);
        match app.page {
            Page::Keyboard => keyboard(&mut painter, app),
            Page::Profiles => profiles(&mut painter, app),
            Page::Appearance => appearance(&mut painter, app),
        }
        footer(&painter, app);
        if let Some(editor) = &app.editor {
            editor_overlay(&mut painter, editor.field, app);
        }
        app.hits = painter.hits;
        BitBlt(dc, 0, 0, rect.right, rect.bottom, memory, 0, 0, SRCCOPY);
        for font in fonts {
            DeleteObject(font);
        }
        SelectObject(memory, previous);
        DeleteObject(bitmap);
        DeleteDC(memory);
    }
}

fn header(p: &mut Canvas<'_>, app: &App) {
    p.surface(
        BoxRect(MARGIN, 24., 44., 44.),
        p.swatch(ACCENT),
        p.swatch(ACCENT),
        13.,
    );
    let x = MARGIN + 9.;
    let glyph = p.swatch(ON_ACCENT);
    for row in 0..3 {
        for column in 0..4 {
            p.surface(
                BoxRect(x + column as f32 * 7., 35. + row as f32 * 7., 5., 5.),
                glyph,
                glyph,
                2.,
            );
        }
    }
    p.left(
        BoxRect(MARGIN + 57., 20., 350., 34.),
        "KeyWeft",
        Face::Title,
        TEXT,
    );
    p.left(
        BoxRect(MARGIN + 58., 56., 350., 18.),
        "Razer BlackWidow V3",
        Face::Small,
        MUTED,
    );
    let status_width = 269.;
    let status_x = p.width - MARGIN - status_width;
    p.card(BoxRect(status_x, 23., status_width, 49.));
    p.dot(
        BoxRect(status_x + 14., 38., 8., 8.),
        p.swatch(if app.connected { ACCENT } else { ALERT }),
    );
    p.left(
        BoxRect(status_x + 32., 30., status_width - 44., 19.),
        &app.hardware,
        Face::Body,
        TEXT,
    );
    p.left(
        BoxRect(status_x + 32., 50., status_width - 44., 13.),
        &app.firmware,
        Face::Small,
        MUTED,
    );
    p.fill(
        BoxRect(MARGIN, 120., p.width - MARGIN * 2., 1.),
        p.swatch(BORDER),
    );
    for (index, (page, label)) in [
        (Page::Keyboard, "Keyboard"),
        (Page::Profiles, "Profiles"),
        (Page::Appearance, "Appearance"),
    ]
    .into_iter()
    .enumerate()
    {
        let action = Action::Page(page);
        let r = BoxRect(MARGIN + index as f32 * 116., 85., 108., 36.);
        let active = app.page == page;
        if active || p.hover == Some(action) || p.focus == Some(action) {
            let fill = mix(
                p.swatch(PANEL),
                p.swatch(ACCENT),
                if active { 9 } else { 5 },
            );
            p.surface(r, fill, fill, 8.);
        }
        p.text(
            r,
            label,
            Face::Body,
            if active { ACCENT } else { MUTED },
            DT_CENTER,
        );
        if active || p.focus == Some(action) {
            p.fill(
                BoxRect(r.0 + 12., r.1 + r.3 - 2., r.2 - 24., 2.),
                p.swatch(ACCENT),
            );
        }
        p.hits.push(Hit {
            rect: r.px(p.scale),
            action,
        });
    }
}

fn keyboard(p: &mut Canvas<'_>, app: &App) {
    let profile = app.config.active();
    let right = p.width - MARGIN;
    p.left(
        BoxRect(MARGIN, 142., 66., 37.),
        "Profile",
        Face::Small,
        MUTED,
    );
    p.button(
        BoxRect(MARGIN + 62., 142., 231., 37.),
        &format!("{}  ▾", profile.name),
        Action::SelectProfile,
        false,
    );
    p.button(
        BoxRect(MARGIN + 303., 142., 128., 37.),
        if app.shifted {
            "Hypershift ▪"
        } else {
            "Standard ▾"
        },
        Action::ToggleHypershift,
        app.shifted,
    );
    let hold_key = match profile.hypershift.trigger {
        Some(0x11d) => "Right Ctrl",
        Some(29) => "Left Ctrl",
        Some(scan) => KEYS
            .iter()
            .find(|key| key.scan == scan)
            .map_or("", |key| key.label),
        None => "Off",
    };
    p.button(
        BoxRect(MARGIN + 439., 142., 142., 37.),
        &format!("Hold: {hold_key} ▾"),
        Action::HypershiftKey,
        false,
    );
    p.button(
        BoxRect(right - 203., 142., 203., 37.),
        &format!("Layer brightness  {}%", profile.brightness(app.shifted)),
        Action::ProfileBrightness,
        false,
    );

    let top = 195.;
    let unit = ((p.width - MARGIN * 2. - 44.) / BOARD_WIDTH)
        .min((p.height - top - 165.) / 6.96)
        .max(17.);
    let deck_height = unit * 6.96 + 22.;
    let deck = BoxRect(MARGIN, top, p.width - MARGIN * 2., deck_height);
    p.surface(deck, p.swatch(DECK), p.swatch(BORDER), 20.);
    let origin = (p.width - unit * BOARD_WIDTH) / 2.;
    for (index, key) in KEYS.iter().enumerate() {
        let row_gap = if key.y >= 1. { 0.27 } else { 0. };
        let r = BoxRect(
            origin + key.x * unit,
            top + 13. + (key.y + row_gap) * unit,
            key.width * unit - 4.,
            key.height * unit - 4.,
        );
        let light = profile
            .light(key.led, app.shifted)
            .map(|light| light.effective(profile.brightness(app.shifted)));
        let base = p.swatch(KEY);
        let fill = light
            .filter(|rgb| *rgb != [0, 0, 0])
            .map_or(base, |rgb| mix(base, rgb, 22));
        let action = Action::SelectKey(index);
        let border = if app.selected == index || p.focus == Some(action) || p.hover == Some(action)
        {
            p.swatch(ACCENT)
        } else {
            p.swatch(BORDER)
        };
        if key.scan == 28 {
            let upper = BoxRect(
                origin + 13.5 * unit,
                top + 13. + 2.27 * unit,
                unit - 4.,
                unit - 4.,
            );
            p.surface(upper, fill, border, 9.);
            p.hits.push(Hit {
                rect: upper.px(p.scale),
                action,
            });
        }
        p.surface(r, fill, border, 9.);
        let name = if key.scan == 28 {
            "↵"
        } else if key.scan == 14 && unit < 40. {
            "⌫"
        } else {
            key.label
        };
        p.text(
            BoxRect(r.0 + 1., r.1, r.2 - 2., r.3 - 1.),
            name,
            Face::Key,
            KEY_TEXT,
            DT_CENTER,
        );
        if let Some(rgb) = light {
            p.surface(
                BoxRect(r.0 + r.2 * 0.22, r.1 + r.3 - 5., r.2 * 0.56, 2.),
                rgb,
                rgb,
                2.,
            );
        }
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
    p.card(BoxRect(MARGIN, y, p.width - MARGIN * 2., 86.));
    let key = app.key();
    let light = profile.light(key.led, app.shifted);
    p.left(
        BoxRect(MARGIN + 15., y + 13., 112., 25.),
        key.label,
        Face::Section,
        TEXT,
    );
    p.left(
        BoxRect(MARGIN + 15., y + 43., 106., 25.),
        if app.shifted {
            "Hypershift layer"
        } else {
            "Standard layer"
        },
        Face::Small,
        MUTED,
    );
    let lighting_x = MARGIN + 133.;
    p.fill(
        BoxRect(lighting_x - 12., y + 14., 1., 58.),
        p.swatch(BORDER),
    );
    p.left(
        BoxRect(lighting_x, y + 10., 230., 23.),
        "Lighting",
        Face::Small,
        MUTED,
    );
    p.button(
        BoxRect(lighting_x, y + 35., 125., 37.),
        &light.map_or_else(
            || "Set color".into(),
            |l| format!("#{:02X}{:02X}{:02X}", l.color[0], l.color[1], l.color[2]),
        ),
        Action::SetLightColor,
        false,
    );
    p.button(
        BoxRect(lighting_x + 132., y + 35., 103., 37.),
        &format!("{}%  light", light.map_or(100, |l| l.brightness)),
        Action::SetLightBrightness,
        false,
    );
    let assignment_x = lighting_x + 264.;
    p.fill(
        BoxRect(assignment_x - 13., y + 14., 1., 58.),
        p.swatch(BORDER),
    );
    let details_width = (right - assignment_x - 166.).max(40.);
    p.left(
        BoxRect(assignment_x, y + 10., details_width, 23.),
        "Assignment",
        Face::Small,
        MUTED,
    );
    let binding = profile.bindings(app.shifted).get(&key.scan);
    let hold = profile.hypershift.hold_key() == Some(key.scan);
    let details = if key.scan == 0 {
        "Lighting only".into()
    } else if hold {
        "Hypershift hold key".into()
    } else if let Some(binding) = binding {
        match binding {
            Binding::Text(value) => format!("Text · {} characters", value.chars().count()),
            _ => format!("{} · {}", binding.label(), binding.value()),
        }
    } else if app.shifted {
        "Uses Standard assignment".into()
    } else {
        "Default key behavior".into()
    };
    p.left(
        BoxRect(assignment_x, y + 35., details_width, 37.),
        &details,
        Face::Body,
        TEXT,
    );
    if key.scan != 0 && !hold {
        p.button(
            BoxRect(right - 151., y + 35., 134., 37.),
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

fn profiles(p: &mut Canvas<'_>, app: &App) {
    let x = MARGIN;
    let width = p.width - 2. * MARGIN;
    let right = x + width;
    p.card(BoxRect(x, 143., width, 115.));
    p.left(
        BoxRect(x + 19., 156., 300., 26.),
        "Keyboard profiles",
        Face::Section,
        TEXT,
    );
    p.left(
        BoxRect(x + 20., 188., width - 58., 20.),
        &format!(
            "{} saved · Changes save automatically",
            app.config.profiles.len()
        ),
        Face::Small,
        MUTED,
    );
    p.button(
        BoxRect(x + 20., 214., 265., 33.),
        &format!("{}  ▾", app.config.active().name),
        Action::SelectProfile,
        false,
    );
    p.button(
        BoxRect(right - 236., 203., 99., 39.),
        "Rename",
        Action::Rename,
        false,
    );
    p.button(
        BoxRect(right - 128., 203., 108., 39.),
        "New profile",
        Action::New,
        true,
    );

    p.card(BoxRect(x, 274., width, 158.));
    p.left(
        BoxRect(x + 19., 287., 270., 28.),
        "Backups",
        Face::Section,
        TEXT,
    );
    p.left(
        BoxRect(x + 20., 320., 400., 20.),
        "Automatic backup folder",
        Face::Body,
        TEXT,
    );
    let folder = app
        .config
        .backup_folder
        .as_ref()
        .map(|path| path.to_string_lossy());
    p.left(
        BoxRect(x + 20., 343., width - 185., 22.),
        folder
            .as_deref()
            .unwrap_or("Choose a folder for a complete snapshot after each saved change."),
        Face::Small,
        MUTED,
    );
    p.button(
        BoxRect(right - 151., 324., 131., 38.),
        "Choose folder",
        Action::BackupFolder,
        false,
    );
    p.fill(BoxRect(x + 20., 373., width - 40., 1.), p.swatch(BORDER));
    p.button(
        BoxRect(x + 20., 386., 154., 33.),
        "Back up now",
        Action::Backup,
        false,
    );
    p.button(
        BoxRect(x + 182., 386., 154., 33.),
        "Restore backup",
        Action::Restore,
        false,
    );

    p.card(BoxRect(x, 448., width, 123.));
    p.left(
        BoxRect(x + 19., 461., 400., 28.),
        "Razer imports",
        Face::Section,
        TEXT,
    );
    p.left(BoxRect(x + 20., 495., width - 45., 20.), "Import Synapse 4 assignments as a profile, or add Chroma Studio static colors to the active profile.", Face::Small, MUTED);
    p.button(
        BoxRect(x + 20., 526., 183., 32.),
        "Import Synapse 4",
        Action::Synapse,
        false,
    );
    p.button(
        BoxRect(x + 211., 526., 183., 32.),
        "Import Chroma lighting",
        Action::Chroma,
        false,
    );
}

fn appearance(p: &mut Canvas<'_>, app: &App) {
    let width = p.width - MARGIN * 2.;
    p.left(
        BoxRect(MARGIN, 146., 340., 31.),
        "Interface colors",
        Face::Section,
        TEXT,
    );
    p.button(
        BoxRect(p.width - MARGIN - 130., 143., 130., 36.),
        "Restore defaults",
        Action::ResetTheme,
        false,
    );
    let cell = (width - 24.) / 3.;
    for (i, label) in PALETTE_NAMES.iter().enumerate() {
        let x = MARGIN + (i % 3) as f32 * (cell + 12.);
        let y = 193. + (i / 3) as f32 * 73.;
        let r = BoxRect(x, y, cell, 61.);
        let action = Action::ThemeColor(i);
        let border = if p.hover == Some(action) || p.focus == Some(action) {
            ACCENT
        } else {
            BORDER
        };
        p.surface(r, p.swatch(PANEL), p.swatch(border), 13.);
        let rgb = p.swatch(i);
        p.surface(
            BoxRect(x + 12., y + 12., 36., 36.),
            rgb,
            p.swatch(BORDER),
            8.,
        );
        p.left(
            BoxRect(x + 58., y + 7., cell - 68., 24.),
            label,
            Face::Body,
            TEXT,
        );
        p.left(
            BoxRect(x + 58., y + 32., cell - 68., 21.),
            &format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]),
            Face::Small,
            MUTED,
        );
        p.hits.push(Hit {
            rect: r.px(p.scale),
            action,
        });
    }
    p.card(BoxRect(MARGIN, 497., width, 69.));
    p.left(
        BoxRect(MARGIN + 17., 506., 260., 24.),
        "Interface font",
        Face::Body,
        TEXT,
    );
    p.left(
        BoxRect(MARGIN + 17., 534., width - 160., 21.),
        &app.config.theme.font,
        Face::Small,
        MUTED,
    );
    p.button(
        BoxRect(MARGIN + width - 123., 514., 105., 37.),
        "Change font",
        Action::Font,
        false,
    );
}

fn footer(p: &Canvas<'_>, app: &App) {
    let y = p.height - 37.;
    p.fill(
        BoxRect(MARGIN, y, p.width - MARGIN * 2., 1.),
        p.swatch(BORDER),
    );
    let message = if app.notice.is_empty() {
        if app.config.backup_folder.is_some() {
            "Changes saved with automatic backups"
        } else {
            "Changes saved locally"
        }
    } else {
        &app.notice
    };
    p.left(
        BoxRect(MARGIN, y + 4., p.width - MARGIN * 2., 28.),
        message,
        Face::Small,
        if app.error { ALERT } else { MUTED },
    );
}

fn editor_box(w: f32, h: f32, field: Field) -> BoxRect {
    let size = if matches!(field, Field::Text) {
        282.
    } else {
        192.
    };
    BoxRect((w - 466.) / 2., (h - size) / 2., 466., size)
}

fn input_box(panel: BoxRect, field: Field) -> BoxRect {
    BoxRect(
        panel.0 + 19.,
        panel.1 + 80.,
        panel.2 - 38.,
        if matches!(field, Field::Text) {
            124.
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
    p.fill(
        BoxRect(0., 0., p.width, p.height),
        mix(p.swatch(BG), p.swatch(DECK), 72),
    );
    let panel = editor_box(p.width, p.height, field);
    p.surface(panel, p.swatch(PANEL), p.swatch(ACCENT), 18.);
    p.left(
        BoxRect(panel.0 + 19., panel.1 + 13., panel.2 - 38., 29.),
        field.title(),
        Face::Section,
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
        Face::Small,
        if app.error { ALERT } else { MUTED },
    );
    p.surface(
        input_box(panel, field),
        p.swatch(BUTTON),
        p.swatch(BORDER),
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

pub fn title_bar(window: HWND) {
    let dark = 1i32;
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const i32).cast(),
            4,
        )
    };
}

pub fn app_icon() -> Option<HICON> {
    let mut pixels = [0u32; 32 * 32];
    let mut mask = [0xffu8; 128];
    for y in 4..28 {
        for x in 3..29 {
            let inset = if (7..25).contains(&y) { 0 } else { 3 };
            if x < 3 + inset || x >= 29 - inset {
                continue;
            }
            let key = (9..=22).contains(&y)
                && (y - 9) % 5 < 3
                && (7..=25).contains(&x)
                && (x - 7) % 5 < 3;
            pixels[y * 32 + x] = if key { 0xff102b31 } else { 0xff73e0ce };
            mask[y * 4 + x / 8] &= !(0x80 >> (x % 8));
        }
    }
    let icon = unsafe {
        CreateIcon(
            null_mut(),
            32,
            32,
            1,
            32,
            mask.as_ptr(),
            pixels.as_ptr().cast(),
        )
    };
    (!icon.is_null()).then_some(icon)
}
