use crate::{
    config::{Binding, Light, Profile, invalid, read_bounded, strip_bom},
    hid::{COLS, ROWS},
    layout::{KEYS, MEDIA, PAUSE, led},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::{collections::BTreeMap, io, path::Path};

const PID: u16 = 0x024e;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Synapse {
    product_id: u16,
    profiles: Vec<ProfileEntry>,
}

#[derive(Deserialize)]
struct ProfileEntry {
    name: String,
    payload: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    brightness: Option<Brightness>,
    #[serde(default)]
    mappings: Vec<Mapping>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Brightness {
    is_enabled: bool,
    value: u8,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mapping {
    #[serde(rename = "inputID")]
    input_id: String,
    input_type: String,
    output_type: String,
    #[serde(default)]
    is_hyper_shift: bool,
    launch_group: Option<Launch>,
    text_block_group: Option<TextBlock>,
}

#[derive(Deserialize)]
struct Launch {
    url: Option<String>,
    path: Option<String>,
}

#[derive(Deserialize)]
struct TextBlock {
    text: String,
}

pub struct ProfileImport {
    pub profiles: Vec<Profile>,
    pub imported: usize,
    pub skipped: usize,
}

pub fn synapse(path: &Path) -> io::Result<ProfileImport> {
    let source: Synapse = json(&read_bounded(path)?, "Synapse 4 export")?;
    if source.product_id != PID {
        return Err(invalid("This Synapse export is for a different device"));
    }
    if source.profiles.is_empty() || source.profiles.len() > 256 {
        return Err(invalid("Expected 1 to 256 Synapse profiles"));
    }
    let mut result = ProfileImport {
        profiles: Vec::new(),
        imported: 0,
        skipped: 0,
    };
    for entry in source.profiles {
        let bytes = STANDARD
            .decode(entry.payload)
            .map_err(|_| invalid("Invalid Synapse 4 profile payload"))?;
        let source: Payload = json(&bytes, "Synapse 4 payload")?;
        let mut p = Profile {
            name: normalize_name(&entry.name),
            ..Profile::default()
        };
        if let Some(b) = source.brightness {
            p.brightness = if b.is_enabled { b.value.min(100) } else { 0 };
        }
        for mapping in source.mappings {
            if !matches!(mapping.input_type.as_str(), "KeyInput" | "DkmInput") {
                result.skipped += 1;
                continue;
            }
            let shifted = mapping.is_hyper_shift;
            if let Some((scan, binding)) = key_id(&mapping.input_id).zip(mapping.binding())
                && binding.validate().is_ok()
            {
                if p.bindings_mut(shifted).insert(scan, binding).is_some() {
                    result.skipped += 1;
                } else {
                    result.imported += 1;
                }
            } else {
                result.skipped += 1;
            }
        }
        result.profiles.push(p);
    }
    Ok(result)
}

impl Mapping {
    fn binding(self) -> Option<Binding> {
        match self.output_type.as_str() {
            "textBlockGroup" => Some(Binding::Text(self.text_block_group?.text)),
            "launchGroup" => {
                let launch = self.launch_group?;
                if let Some(url) = launch.url.filter(|url| !url.is_empty()) {
                    return Some(Binding::Website(url));
                }
                let path = launch.path?;
                if Path::new(&path)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                {
                    Some(Binding::Executable(path))
                } else {
                    Some(Binding::File(path))
                }
            }
            _ => None,
        }
    }
}

fn key_id(key: &str) -> Option<u16> {
    let key = key.strip_prefix("KEY_")?;
    let scan = match key {
        "ESC" | "ESCAPE" => 1,
        "INSERT" => 0x152,
        "DELETE" => 0x153,
        "HOME" => 0x147,
        "END" => 0x14f,
        "PAGE_UP" => 0x149,
        "PAGE_DOWN" => 0x151,
        "ARROW_LEFT" | "LEFT" => 0x14b,
        "ARROW_RIGHT" | "RIGHT" => 0x14d,
        "ARROW_UP" | "UP" => 0x148,
        "ARROW_DOWN" | "DOWN" => 0x150,
        "NUMPAD_0" => 82,
        "NUMPAD_1" => 79,
        "NUMPAD_2" => 80,
        "NUMPAD_3" => 81,
        "NUMPAD_4" => 75,
        "NUMPAD_5" => 76,
        "NUMPAD_6" => 77,
        "NUMPAD_7" => 71,
        "NUMPAD_8" => 72,
        "NUMPAD_9" => 73,
        "NUMPAD_ENTER" => 0x11c,
        "NUMPAD_PERIOD" | "NUMPAD_DECIMAL" => 83,
        "NUMPAD_PLUS" => 78,
        "NUMPAD_DASH" | "NUMPAD_MINUS" => 74,
        "NUMPAD_SLASH" => 0x135,
        "NUMPAD_ASTERISK" => 55,
        "NUMPAD_NUM_LOCK" | "NUM_LOCK" => 69,
        "SCROLL_LOCK" => 70,
        "PRINT_SCREEN" => 0x137,
        "PAUSE" | "PAUSE_BREAK" => PAUSE,
        "BACKSPACE" => 14,
        "TAB" => 15,
        "CAPS_LOCK" => 58,
        "ENTER" => 28,
        "SPACE" => 57,
        "LEFT_SHIFT" | "LSHIFT" => 42,
        "RIGHT_SHIFT" | "RSHIFT" => 54,
        "LEFT_CTRL" | "LCTRL" => 29,
        "RIGHT_CTRL" | "RCTRL" => 0x11d,
        "LEFT_ALT" | "LALT" => 56,
        "RIGHT_ALT" | "RALT" => 0x138,
        "LEFT_WIN" | "LWIN" => 0x15b,
        "MENU" | "APPLICATION" => 0x15d,
        "MEDIA_PLAY_PAUSE" | "PLAY_PAUSE" => MEDIA + 0xb3,
        "VOLUME_UP" => MEDIA + 0xaf,
        "VOLUME_DOWN" => MEDIA + 0xae,
        "GRAVE" | "BACKTICK" => 41,
        "DASH" | "MINUS" => 12,
        "EQUAL" | "EQUALS" => 13,
        "LEFT_BRACKET" => 26,
        "RIGHT_BRACKET" => 27,
        "BACKSLASH" => 43,
        "SEMICOLON" => 39,
        "APOSTROPHE" | "QUOTE" => 40,
        "COMMA" => 51,
        "PERIOD" => 52,
        "SLASH" => 53,
        "EUROPE_2" | "NON_US_BACKSLASH" => 86,
        other if other.starts_with('F') && other.len() <= 3 || other.len() == 1 => {
            KEYS.iter()
                .find(|k| k.label == other && k.x < 14.5 && k.scan != 0)?
                .scan
        }
        _ => return None,
    };
    Some(scan)
}

fn normalize_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
    if clean.trim().is_empty() {
        "Synapse profile".into()
    } else {
        clean.trim().into()
    }
}

#[derive(Deserialize)]
struct Studio {
    version: u32,
    profiles: Vec<Effect>,
}

#[derive(Deserialize)]
struct Effect {
    title: String,
    devices: Vec<StudioDevice>,
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
struct StudioDevice {
    id: String,
    #[serde(rename = "productId")]
    product: u16,
    config: Matrix,
}

#[derive(Deserialize)]
struct Matrix {
    #[serde(rename = "LedMatrix", default)]
    leds: Vec<LedPosition>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LedPosition {
    matrix_pos: [u16; 2],
    device_pos: [u16; 2],
}

#[derive(Deserialize)]
struct Layer {
    name: String,
    #[serde(default)]
    regions: Vec<Region>,
}

#[derive(Deserialize)]
struct Region {
    #[serde(default)]
    params: RegionParams,
    devices: Vec<RegionDevice>,
}

#[derive(Default, Deserialize)]
struct RegionParams {
    color: Option<u32>,
}

#[derive(Deserialize)]
struct RegionDevice {
    id: String,
    leds: Vec<Coordinate>,
}

#[derive(Deserialize)]
struct Coordinate {
    row: u16,
    col: u16,
}

pub struct StudioImport {
    pub name: String,
    pub lights: BTreeMap<u16, Light>,
    pub skipped_layers: usize,
}

pub fn chroma(path: &Path) -> io::Result<Vec<StudioImport>> {
    let studio: Studio = json(&read_bounded(path)?, "Chroma Studio export")?;
    if studio.version != 1 {
        return Err(invalid("Unsupported Chroma Studio export version"));
    }
    let effects: Vec<_> = studio
        .profiles
        .into_iter()
        .filter_map(static_effect)
        .collect();
    if effects.is_empty() {
        return Err(invalid(
            "No static BlackWidow V3 lighting was found in the Chroma export",
        ));
    }
    Ok(effects)
}

fn static_effect(effect: Effect) -> Option<StudioImport> {
    let device = effect.devices.iter().find(|device| device.product == PID)?;
    let positions: BTreeMap<_, _> = device
        .config
        .leds
        .iter()
        .filter_map(|entry| {
            let [row, column] = entry.device_pos;
            (row < ROWS as u16 && column < COLS as u16)
                .then(|| (entry.matrix_pos, led(row, column)))
        })
        .collect();
    let mut result = StudioImport {
        name: normalize_name(&effect.title),
        lights: BTreeMap::new(),
        skipped_layers: 0,
    };
    // Top layer wins when two static regions refer to the same light.
    for layer in effect.layers.into_iter().rev() {
        if layer.name != "static" {
            result.skipped_layers += 1;
            continue;
        }
        for region in layer.regions {
            if let Some(rgb) = region.params.color.filter(|&value| value <= 0xffffff) {
                let [_, r, g, b] = rgb.to_be_bytes();
                for coordinate in region
                    .devices
                    .into_iter()
                    .filter(|d| d.id == device.id)
                    .flat_map(|d| d.leds)
                {
                    if let Some(&led) = positions.get(&[coordinate.row, coordinate.col]) {
                        result.lights.insert(
                            led,
                            Light {
                                color: [r, g, b],
                                brightness: 100,
                            },
                        );
                    }
                }
            }
        }
    }
    (!result.lights.is_empty()).then_some(result)
}

fn json<T: serde::de::DeserializeOwned>(data: &[u8], format: &str) -> io::Result<T> {
    serde_json::from_slice(strip_bom(data))
        .map_err(|error| invalid(format!("Could not read the {format} ({error})")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::Keyboard;

    // Pass the user's files by path so personal assignments stay out of source control.
    #[test]
    #[ignore = "requires paths to local Synapse and Chroma export files"]
    fn supplied_exports() {
        let synapse_file =
            std::env::var_os("OPENKEYBOARD_TEST_SYNAPSE").expect("Synapse sample path");
        let chroma_file = std::env::var_os("OPENKEYBOARD_TEST_CHROMA").expect("Chroma sample path");
        let imported = synapse(Path::new(&synapse_file)).unwrap();
        assert_eq!(
            (imported.profiles.len(), imported.imported, imported.skipped),
            (1, 25, 2)
        );
        assert_eq!(
            imported.profiles[0]
                .bindings
                .values()
                .filter(|b| matches!(b, Binding::Text(_)))
                .count(),
            3
        );
        let mut effects = chroma(Path::new(&chroma_file)).unwrap();
        assert_eq!(effects.len(), 1);
        let effect = effects.remove(0);
        assert_eq!(effect.skipped_layers, 0);
        assert_eq!(effect.lights.len(), 32);
        assert_eq!(effect.lights[&led(2, 15)].color, [0xfe, 0x03, 0]);
        println!(
            "Imported {} assignments and {} individually colored LEDs",
            imported.imported,
            effect.lights.len()
        );
        if std::env::var_os("OPENKEYBOARD_TEST_HID_WRITE").is_some() {
            let keyboard = Keyboard::open().unwrap();
            let color_profile = Profile {
                lights: effect.lights,
                ..Profile::default()
            };
            keyboard.apply_frame(&color_profile.frame(false)).unwrap();
            println!("Keyboard acknowledged the brightness, six matrix rows and frame activation");
        }
    }
}
