use super::*;
use crate::{
    config::{Binding, THEME_PRESETS, Theme, can_hold},
    dialogs::Files,
    import,
};
use windows_sys::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETMARGINS, EM_SETSEL};

impl App {
    pub(super) fn action(&mut self, action: Action) {
        if self.editor.is_some()
            && !matches!(
                action,
                Action::SaveEdit
                    | Action::CancelEdit
                    | Action::AssignmentType(_)
                    | Action::AssignmentBrowse
                    | Action::AssignmentDelete
                    | Action::ExpandWindow
                    | Action::MinimizeWindow
                    | Action::CloseWindow
            )
        {
            return;
        }
        let key = self.key();
        match action {
            Action::ExpandWindow => unsafe {
                let command = if IsZoomed(self.window) != 0 {
                    SC_RESTORE
                } else {
                    SC_MAXIMIZE
                };
                PostMessageW(self.window, WM_SYSCOMMAND, command as usize, 0);
            },
            Action::MinimizeWindow => unsafe {
                PostMessageW(self.window, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
            },
            Action::CloseWindow => unsafe {
                PostMessageW(self.window, WM_CLOSE, 0, 0);
            },
            Action::Page(page) => {
                self.page = page;
                self.hover = None;
            }
            Action::SelectKey(index) => self.selected = index,
            Action::SelectProfile => self.select_profile(),
            Action::ToggleHypershift => self.shifted = !self.shifted,
            Action::HypershiftKey => self.hypershift_key(),
            Action::New => self.start_edit(Field::Create, ""),
            Action::Rename => self.start_edit(Field::Rename, &self.config.active().name.clone()),
            Action::SetLightColor => {
                let mut next = self.config.clone();
                let initial = next
                    .active()
                    .light(key.led, self.shifted)
                    .copied()
                    .unwrap_or_default();
                let light = next
                    .active_mut()
                    .lights_mut(self.shifted)
                    .entry(key.led)
                    .or_insert(initial);
                if let Some(color) =
                    dialogs::color(self.window, light.color, &mut self.custom_colors)
                {
                    light.color = color;
                    self.commit(next, "");
                }
            }
            Action::SetLightBrightness => {
                let brightness = self
                    .config
                    .active()
                    .light(key.led, self.shifted)
                    .map_or(100, |l| l.brightness);
                self.start_edit(Field::KeyBrightness, &brightness.to_string());
            }
            Action::ProfileBrightness => self.start_edit(
                Field::ProfileBrightness,
                &self.config.active().brightness(self.shifted).to_string(),
            ),
            Action::Assignment if key.scan != 0 => self.assignment(key.scan),
            Action::AssignmentType(kind) => self.change_assignment_type(kind),
            Action::AssignmentBrowse => self.browse_assignment(),
            Action::AssignmentDelete => self.delete_assignment(),
            Action::Assignment => (),
            Action::BackupFolder => {
                match dialogs::folder(self.window, self.config.backup_folder.as_deref()) {
                    Ok(Some(folder)) if self.config.backup_folder.as_ref() != Some(&folder) => {
                        let mut next = self.config.clone();
                        next.backup_folder = Some(folder);
                        self.commit(next, "Automatic backup folder saved");
                    }
                    Ok(_) => {}
                    Err(error) => {
                        self.set_notice(format!("Could not choose a folder. {error}"), true)
                    }
                }
            }
            Action::CopyBackupPath => {
                if let Some(folder) = &self.config.backup_folder {
                    if dialogs::copy_text(self.window, folder) {
                        self.copy_toast = Some(Instant::now());
                        unsafe { SetTimer(self.window, COPY_TIMER, 16, None) };
                    } else {
                        self.set_notice("Clipboard unavailable", true);
                    }
                }
            }
            Action::Backup => self.manual_backup(),
            Action::Restore => self.restore(),
            Action::Synapse => self.synapse(),
            Action::Chroma => self.chroma(),
            Action::BackgroundMode(mode) => {
                let mut next = self.config.clone();
                next.background.mode = mode;
                self.commit(next, "");
            }
            Action::SolidColor | Action::GradientColor(_) => {
                let mut next = self.config.clone();
                let color = match action {
                    Action::GradientColor(index) => &mut next.background.gradient[index],
                    _ => &mut next.background.solid,
                };
                if let Some(selected) = dialogs::color(self.window, *color, &mut self.custom_colors)
                {
                    *color = selected;
                    self.commit(next, "Background color saved");
                }
            }
            Action::SelectTheme => self.select_theme(),
            Action::ThemeColor(index) => {
                let mut next = self.config.clone();
                if let Some(color) = dialogs::color(
                    self.window,
                    next.theme.colors[index],
                    &mut self.custom_colors,
                ) {
                    next.theme.colors[index] = color;
                    self.commit(next, "Interface colors saved");
                }
            }
            Action::ResetTheme => {
                let mut next = self.config.clone();
                next.theme = Theme::default();
                self.commit(next, "Default appearance restored");
            }
            Action::SaveEdit => self.save_edit(),
            Action::CancelEdit => self.end_edit(),
        }
        self.worker_status();
        self.invalidate();
    }

    fn choose_file(&mut self, files: Files, save: bool) -> Option<PathBuf> {
        match dialogs::file(self.window, files, save) {
            Ok(path) => path,
            Err(error) => {
                self.set_notice(error, true);
                None
            }
        }
    }

    fn confirm(&self, message: &str) -> bool {
        unsafe {
            MessageBoxW(
                self.window,
                wide(message).as_ptr(),
                wide("KeyWeft").as_ptr(),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            ) == IDYES
        }
    }

    fn select_theme(&mut self) {
        let command = dialogs::menu(
            self.window,
            THEME_PRESETS.iter().enumerate().map(|(index, preset)| {
                let prefix = if preset.matches(&self.config.theme) {
                    "✓  "
                } else {
                    ""
                };
                (index as u32 + 1, format!("{prefix}{}", preset.name))
            }),
        );
        if let Some(preset) = command
            .checked_sub(1)
            .and_then(|index| THEME_PRESETS.get(index as usize))
        {
            let mut next = self.config.clone();
            preset.apply(&mut next.theme);
            self.commit(next, format!("{} applied", preset.name));
        }
    }

    fn select_profile(&mut self) {
        let command = dialogs::menu(
            self.window,
            self.config
                .profiles
                .iter()
                .enumerate()
                .map(|(index, profile)| {
                    let prefix = if self.config.active == index {
                        "✓  "
                    } else {
                        ""
                    };
                    (index as u32 + 1, format!("{prefix}{}", profile.name))
                }),
        );
        if command > 0 {
            let mut next = self.config.clone();
            next.active = command as usize - 1;
            self.commit(next, "Profile switched");
        }
    }

    fn assignment(&mut self, scan: u16) {
        let binding = self
            .config
            .active()
            .bindings(self.shifted)
            .get(&scan)
            .cloned();
        self.start_edit(
            Field::Assignment,
            binding.as_ref().map_or("", Binding::value),
        );
        if let Some(editor) = &mut self.editor {
            let kind = binding
                .as_ref()
                .map_or(AssignmentType::Website, AssignmentType::from_binding);
            editor.assignment_type = kind;
            editor.drafts[kind as usize] =
                binding.map_or_else(String::new, |binding| binding.value().to_owned());
        }
    }

    fn editor_text(&self) -> String {
        let Some(editor) = &self.editor else {
            return String::new();
        };
        let mut buffer = vec![0u16; 8193];
        let size =
            unsafe { GetWindowTextW(editor.control, buffer.as_mut_ptr(), buffer.len() as i32) }
                as usize;
        String::from_utf16_lossy(&buffer[..size]).replace("\r\n", "\n")
    }

    fn change_assignment_type(&mut self, kind: AssignmentType) {
        let text = self.editor_text();
        if let Some(editor) = &mut self.editor {
            editor.drafts[editor.assignment_type as usize] = text;
            editor.assignment_type = kind;
            let value = editor.drafts[kind as usize].replace('\n', "\r\n");
            unsafe {
                SetWindowTextW(editor.control, wide(value).as_ptr());
            }
        }
        self.error = false;
    }

    fn browse_assignment(&mut self) {
        let kind = match self.editor.as_ref() {
            Some(editor) => editor.assignment_type,
            None => return,
        };
        let files = match kind {
            AssignmentType::Executable => Files::Executable,
            AssignmentType::File => Files::Any,
            _ => return,
        };
        if let Some(path) = self.choose_file(files, false)
            && let Some(editor) = &self.editor
        {
            unsafe {
                SetWindowTextW(editor.control, wide(path.as_os_str()).as_ptr());
            }
        }
    }

    fn delete_assignment(&mut self) {
        let mut next = self.config.clone();
        next.active_mut()
            .bindings_mut(self.shifted)
            .remove(&self.key().scan);
        if self.commit(next, "Assignment cleared") {
            self.end_edit();
        }
    }

    fn hypershift_key(&mut self) {
        let selected = self.key();
        let mut options = vec![(1, String::from("Use Right Ctrl"))];
        if can_hold(selected.scan) && selected.scan != 0x11d {
            options.push((2, format!("Use selected key ({})", selected.label)));
        }
        options.push((3, String::from("Disable hold key")));
        let trigger = match dialogs::menu(self.window, options) {
            1 => Some(0x11d),
            2 => Some(selected.scan),
            3 => None,
            _ => return,
        };
        let mut next = self.config.clone();
        next.active_mut().hypershift.trigger = trigger;
        self.commit(next, "Hypershift hold key saved");
    }

    fn manual_backup(&mut self) {
        if self.unreadable {
            self.set_notice(
                "Restore a readable configuration before creating a backup.",
                true,
            );
            return;
        }
        let result = if let Some(directory) = &self.config.backup_folder {
            self.config.backup_to(directory)
        } else if let Some(path) = self.choose_file(Files::Backup, true) {
            if path == self.path {
                self.set_notice(
                    "Choose a filename different from the active configuration.",
                    true,
                );
                return;
            }
            self.config.export(&path).map(|()| path)
        } else {
            return;
        };
        match result {
            Ok(path) => self.set_notice(format!("Backup saved to {}", path.display()), false),
            Err(error) => self.set_notice(format!("Backup failed. {error}"), true),
        }
    }

    fn restore(&mut self) {
        let Some(path) = self.choose_file(Files::Backup, false) else {
            return;
        };
        match Config::restore(&path) {
            Ok(mut next) => {
                if self.confirm(
                    "Replace your current profiles, assignments and appearance with this backup?",
                ) {
                    let was_unreadable = self.unreadable;
                    self.unreadable = false;
                    if self.config.backup_folder.is_some() {
                        next.backup_folder = self.config.backup_folder.clone();
                    }
                    if next == self.config && was_unreadable {
                        if let Err(error) = next.commit(&self.path) {
                            self.set_notice(format!("Could not restore the backup. {error}"), true);
                            self.unreadable = true;
                            return;
                        }
                        self.set_notice("Backup restored", false);
                    } else if !self.commit(next, "Backup restored") {
                        self.unreadable = was_unreadable;
                    }
                }
            }
            Err(error) => self.set_notice(format!("Could not restore the backup. {error}"), true),
        }
    }

    fn synapse(&mut self) {
        let Some(path) = self.choose_file(Files::Synapse, false) else {
            return;
        };
        match import::synapse(&path) {
            Ok(imported) => {
                let mut next = self.config.clone();
                let count = imported.profiles.len();
                for mut profile in imported.profiles {
                    profile.name = next.with_unique_name(&profile.name);
                    next.profiles.push(profile);
                }
                let skipped = if imported.skipped == 0 {
                    String::new()
                } else {
                    format!(" · {} unsupported mappings skipped", imported.skipped)
                };
                // Imported commands become active only after an explicit profile switch.
                self.commit(
                    next,
                    format!(
                        "Imported {count} profile(s), {} assignments{skipped}",
                        imported.imported
                    ),
                );
            }
            Err(error) => self.set_notice(format!("Synapse import failed. {error}"), true),
        }
    }

    fn chroma(&mut self) {
        let Some(path) = self.choose_file(Files::Chroma, false) else {
            return;
        };
        match import::chroma(&path) {
            Ok(mut effects) => {
                let index = if effects.len() == 1 {
                    1
                } else {
                    dialogs::menu(
                        self.window,
                        effects
                            .iter()
                            .enumerate()
                            .map(|(i, effect)| (i as u32 + 1, effect.name.clone())),
                    )
                };
                if index == 0 {
                    return;
                }
                let effect = effects.swap_remove(index as usize - 1);
                let profile = self.config.active();
                let has_lights = if self.shifted {
                    !profile.hypershift.lights.is_empty()
                } else {
                    !profile.lights.is_empty()
                };
                if has_lights
                    && !self.confirm(
                        "Replace the active profile’s lighting with the imported static colors?",
                    )
                {
                    return;
                }
                let mut next = self.config.clone();
                let count = effect.lights.len();
                *next.active_mut().lights_mut(self.shifted) = effect.lights;
                let skipped = if effect.skipped_layers == 0 {
                    String::new()
                } else {
                    format!(" · {} non-static layers skipped", effect.skipped_layers)
                };
                self.commit(
                    next,
                    format!("Imported {count} LED colors from {}{skipped}", effect.name),
                );
            }
            Err(error) => self.set_notice(format!("Chroma import failed. {error}"), true),
        }
    }

    fn start_edit(&mut self, field: Field, current: &str) {
        if self.editor.is_some() {
            return;
        }
        let multiline = matches!(field, Field::Assignment);
        let style = WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | ES_LEFT as u32
            | if multiline {
                ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32 | ES_WANTRETURN as u32
            } else {
                ES_AUTOHSCROLL as u32
            };
        let area = view::editor_input(self.window, field);
        let current = if multiline {
            current.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            current.into()
        };
        unsafe {
            let control = CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                wide(current).as_ptr(),
                style,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                self.window,
                null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            );
            if control.is_null() {
                self.set_notice("Windows could not create the editor.", true);
                return;
            }
            let font = view::input_font(view::scale(self.window));
            let brush = CreateSolidBrush(dialogs::colorref(self.config.theme.colors[5]));
            self.editor = Some(Editor {
                field,
                control,
                font,
                brush,
                assignment_type: AssignmentType::Website,
                drafts: std::array::from_fn(|_| String::new()),
            });
            if !font.is_null() {
                SendMessageW(control, WM_SETFONT, font as usize, 1);
            }
            SendMessageW(control, EM_SETLIMITTEXT, 8192, 0);
            SendMessageW(control, EM_SETMARGINS, 3, 10 | (10 << 16));
            SetFocus(control);
            SendMessageW(control, EM_SETSEL, 0, -1);
        }
    }

    fn save_edit(&mut self) {
        let Some(editor) = &self.editor else { return };
        let mut buffer = vec![0u16; 8193];
        let size =
            unsafe { GetWindowTextW(editor.control, buffer.as_mut_ptr(), buffer.len() as i32) }
                as usize;
        let text = String::from_utf16_lossy(&buffer[..size]);
        let mut next = self.config.clone();
        let result: Result<(), &str> = match editor.field {
            Field::Create | Field::Rename => {
                let name = text.trim();
                if name.is_empty() || name.chars().count() > 80 || name.contains(char::is_control) {
                    Err("Use a profile name with 1 to 80 printable characters.")
                } else if matches!(editor.field, Field::Create) {
                    let name = next.with_unique_name(name);
                    next.active = next.profiles.len();
                    next.profiles.push(crate::config::Profile {
                        name,
                        ..Default::default()
                    });
                    Ok(())
                } else if next
                    .profiles
                    .iter()
                    .enumerate()
                    .any(|(i, p)| i != next.active && p.name.eq_ignore_ascii_case(name))
                {
                    Err("A profile already has this name.")
                } else {
                    next.active_mut().name = name.into();
                    Ok(())
                }
            }
            Field::KeyBrightness | Field::ProfileBrightness => {
                if let Ok(value @ 0..=100) = text.trim().parse::<u8>() {
                    if matches!(editor.field, Field::ProfileBrightness) {
                        if self.shifted {
                            next.active_mut().hypershift.brightness = Some(value);
                        } else {
                            next.active_mut().brightness = value;
                        }
                    } else {
                        let led = self.key().led;
                        let initial = next
                            .active()
                            .light(led, self.shifted)
                            .copied()
                            .unwrap_or_default();
                        next.active_mut()
                            .lights_mut(self.shifted)
                            .entry(led)
                            .or_insert(initial)
                            .brightness = value;
                    }
                    Ok(())
                } else {
                    Err("Enter a whole number from 0 to 100.")
                }
            }
            Field::Assignment => {
                let value = text.replace("\r\n", "\n");
                let binding = match editor.assignment_type {
                    AssignmentType::Website => Binding::Website(value.trim().into()),
                    AssignmentType::Executable => Binding::Executable(value.trim().into()),
                    AssignmentType::File => Binding::File(value.trim().into()),
                    AssignmentType::Text => Binding::Text(value),
                };
                binding.validate().map(|()| {
                    next.active_mut()
                        .bindings_mut(self.shifted)
                        .insert(self.key().scan, binding);
                })
            }
        };
        match result {
            Ok(()) if self.commit(next, "Configuration saved") => self.end_edit(),
            Ok(()) => (),
            Err(message) => self.set_notice(message, true),
        }
    }

    pub(super) fn end_edit(&mut self) {
        if let Some(editor) = self.editor.take() {
            unsafe {
                DestroyWindow(editor.control);
                DeleteObject(editor.font);
                DeleteObject(editor.brush);
                SetFocus(self.window);
            }
        }
    }

    pub(super) fn resize_edit(&self) {
        if let Some(editor) = &self.editor {
            let rect = view::editor_input(self.window, editor.field);
            unsafe {
                MoveWindow(
                    editor.control,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    1,
                )
            };
        }
    }

    pub(super) fn refresh_editor_font(&mut self) {
        if let Some(editor) = &mut self.editor {
            let font = view::input_font(view::scale(self.window));
            if !font.is_null() {
                unsafe {
                    SendMessageW(editor.control, WM_SETFONT, font as usize, 1);
                    DeleteObject(std::mem::replace(&mut editor.font, font));
                }
            }
        }
    }
}
