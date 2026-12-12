# KeyWeft

A portable, offline Windows controller for the wired Razer BlackWidow V3 (USB 1532:024E). KeyWeft is written in Rust and uses Win32 for the interface, tray icon, and input. It sends lighting commands directly to the keyboard through the Windows HID driver.

![KeyWeft showing the BlackWidow V3 keyboard, per-key colors, and assignment controls](assets/KeyWeft-screenshot.png)

## Memory use

On the developer’s PC, KeyWeft 1.1.0 uses about **14 MB of RAM** (private working set) while idle in the tray. On the same PC, Razer Synapse and Chroma were observed using about **200–300 MB combined**. That’s roughly **93–95% less RAM** for KeyWeft on this setup.

## Run

Launch `KeyWeft.exe` from a writable folder on 64-bit Windows 10 or 11. The app creates `KeyWeft.json` alongside the executable on the first saved change. Keep that file with the executable when moving your profiles.

- Select a key on the **Keyboard** tab to set its RGB color, brightness, and assignment. A key can open a website, launch an executable, open a file through its registered Windows app, or insert text.
- Use the **Standard / Hypershift** toggle to edit the second layer. In another app, hold **Right Ctrl** to activate the configured Hypershift colors, brightness, and assignments for the active profile. Release it to return to Standard. Unchanged keys inherit their Standard settings. To change the hold key, select a key on the **Keyboard** tab, then open the **Hypershift** menu in **Settings**.
- In **Settings**, create, rename, and switch profiles. Changes save automatically. Closing the window keeps the current assignments active in the tray. Use **Exit KeyWeft** in the tray menu to quit.
- **Back up now** exports all profiles and interface settings. **Restore backup** restores them from an KeyWeft JSON file. After you choose an automatic backup folder, each saved change writes a fresh, complete snapshot with a UTC timestamp. A save is rejected if its automatic backup cannot be written.
- **Import Synapse 4** opens a `.synapse4` keyboard export. It creates profiles with supported Standard and Hypershift assignments and saved brightness. Select the imported profile to activate its assignments.
- **Import Chroma lighting** reads static per-key colors from a `.ChromaEffects` export and applies them to the layer currently selected in the editor. Select the intended profile and layer before importing.
- Under **Appearance** in **Settings**, customize the background, panels, dialog backdrop, keycaps and labels, buttons, borders, accent, text, alert colors, and interface font. Windows system dialogs and menus use the Windows theme.

## Hardware and Windows behavior

- The keyboard layout uses the Spanish ISO legends and matrix mapping from the supplied BlackWidow V3 export. The logo is an LED zone. Fn supports lighting. It has no standalone standard Windows scan code for assignments. The two directions of the volume roller share one RGB zone.
- Per-key brightness scales each key’s RGB channels in software. Lighting writes are volatile and are reapplied when KeyWeft reconnects. Close other lighting controllers if they overwrite the selected lighting.
- Windows supplies the physical scan codes for key assignments through a desktop-wide keyboard hook. While the BlackWidow is connected, matching keys on other attached keyboards also trigger assignments. Assignments are suspended in KeyWeft’s own windows to make editing possible. Secure desktops and higher-privilege applications can restrict text injection.
- The importer supports the supplied Synapse 4 and Chroma Studio export formats. Synapse-specific disabled keys, macros, and animated effects are skipped. Assigned text and launch paths are stored in the local profile and backups.

## Build and verify

Install the Rust MSVC toolchain and the Windows C++ build tools on the build machine, then run:

```powershell
cargo build --locked --release
cargo test --locked
```

The build produces `target/release/KeyWeft.exe` with the C runtime linked statically. The executable uses Windows system DLLs. Launching a website hands the URL to the default browser. KeyWeft itself makes no network requests.

For the read-only HID check on a connected BlackWidow V3:

```powershell
cargo test --locked connected_keyboard -- --ignored --nocapture
```

The report format and the HID collection for 1532:024E follow the published implementations. [OpenRazer keyboard driver](https://github.com/openrazer/openrazer/blob/master/driver/razerkbd_driver.c) · [OpenRazer report encoders](https://github.com/openrazer/openrazer/blob/master/driver/razerchromacommon.c) · [OpenRGB device detector](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerControllerDetect.cpp)

KeyWeft is available under GPL-2.0-or-later. See [LICENSE](LICENSE). The bundled Inter typeface is available under the [SIL Open Font License](assets/fonts/OFL-Inter.txt).

