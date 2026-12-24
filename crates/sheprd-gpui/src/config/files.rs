//! The config files on disk: locking, migration, managed defaults refresh,
//! and targeted edits to the local overrides file.
use super::Error;
use super::{
    Config, DEFAULT_CONFIG, Daemon, FONT_SIZE_RANGE, FontFace, LOCAL_CONFIG, LayoutMode,
    MANAGED_HEADER,
};
use crate::{Result, contrast::Contrast};
use sheprd_client::{
    config_migration, local_path,
    settings_files::{self, State},
};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

impl Config {
    /// The user's overrides as the app reads them now, and the file they
    /// come from, without writing anything. When `<root>/sheprd/` has no
    /// settings yet, falls back to reading `<root>/herdr/` so first-frame
    /// startup and read-only CLI commands see unmigrated settings.
    pub(super) fn overrides_text(path: &Path) -> Result<(String, PathBuf)> {
        let local = path.with_extension("local.toml");
        match fs::read_to_string(&local) {
            Ok(text) => return Ok((text, local)),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(crate::Error::from(error).at_path(&local)),
        }
        match fs::read_to_string(path) {
            Ok(text) if text.lines().next() != Some(MANAGED_HEADER) => {
                return Ok((text, path.to_owned()));
            }
            Ok(_) => return Ok((LOCAL_CONFIG.into(), local)),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(crate::Error::from(error).at_path(path)),
        }
        if let Some(legacy_dir) = path.parent().and_then(local_path::legacy_config_dir_for) {
            let legacy_path = legacy_dir.join("config-gpui.toml");
            let legacy_local = settings_files::overrides_path(&legacy_path);
            match fs::read_to_string(&legacy_local) {
                Ok(text) => return Ok((text, legacy_local)),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(crate::Error::from(error).at_path(&legacy_local)),
            }
            match fs::read_to_string(&legacy_path) {
                Ok(text) if text.lines().next() != Some(MANAGED_HEADER) => {
                    return Ok((text, legacy_path));
                }
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(crate::Error::from(error).at_path(&legacy_path)),
            }
        }
        Ok((LOCAL_CONFIG.into(), local))
    }

    /// Serialize migration, defaults refresh, and theme saves across GUI windows
    /// and processes. This is only called by background config workers.
    pub(super) fn prepare_files(path: &Path) -> Result<(fs::File, PathBuf)> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        config_migration::create_config_dir(parent)
            .map_err(|error| crate::Error::from(error).at_path(parent))?;
        let lock_path = settings_files::lock_path(path);
        let lock = settings_files::open_lock(&lock_path)
            .inspect_err(|error| {
                tracing::warn!(operation = "config_lock_open", kind = ?error.kind(), raw_os_error = ?error.raw_os_error(), "Config lock failed");
            })
            .map_err(|error| crate::Error::from(error).at_path(&lock_path))?;
        lock.lock()
            .inspect_err(|error| {
                tracing::warn!(operation = "config_lock_acquire", kind = ?error.kind(), raw_os_error = ?error.raw_os_error(), "Config lock failed");
            })
            .map_err(|error| crate::Error::from(error).at_path(&lock_path))?;
        let local = settings_files::overrides_path(path);
        Self::migrate_from_legacy_dir(path, &local, parent)?;
        let original =
            settings_files::read(path).map_err(|error| crate::Error::from(error).at_path(path))?;
        let legacy = original.as_deref().and_then(settings_files::personal);
        if let Some(text) = legacy {
            // Never replace an old user's file until its exact contents are
            // safely stored in the local file. A conflict needs human resolution.
            Self::parse_over(text, &Daemon::default()).map_err(|error| error.at_path(path))?;
        }
        let overrides = settings_files::read(&local)
            .map_err(|error| crate::Error::from(error).at_path(&local))?;
        match State::of(legacy, overrides.as_deref()) {
            State::Conflict => {
                return Err(Error::MigrationConflict {
                    original: path.into(),
                    local,
                }
                .into());
            }
            State::Fresh | State::Personal => {
                settings_files::create(&local, legacy.unwrap_or(LOCAL_CONFIG))
                    .map_err(|error| crate::Error::from(error).at_path(&local))?;
            }
            State::Moving | State::Overrides => {}
        }
        if legacy.is_some() {
            sync_file_and_dir(&local, parent)?;
        }
        if original.as_deref() != Some(DEFAULT_CONFIG) {
            write_config(path, DEFAULT_CONFIG)?;
        }
        Ok((lock, local))
    }

    /// Migrates Sheprd's config and support files from `<root>/herdr/` into
    /// `<root>/sheprd/` when `parent` is `sheprd` and `<root>/herdr` exists.
    /// Caller holds the lock on `path`.
    fn migrate_from_legacy_dir(path: &Path, local: &Path, parent: &Path) -> Result<()> {
        let Some(legacy_dir) = local_path::legacy_config_dir_for(parent) else {
            return Ok(());
        };
        if !legacy_dir.is_dir() {
            return Ok(());
        }
        let new_has_settings =
            fs::symlink_metadata(path).is_ok() || fs::symlink_metadata(local).is_ok();
        if !new_has_settings {
            Self::migrate_legacy_settings(&legacy_dir, local, parent)?;
        }
        config_migration::migrate_support_files(&legacy_dir, parent);
        Ok(())
    }

    fn migrate_legacy_settings(legacy_dir: &Path, new_local: &Path, new_dir: &Path) -> Result<()> {
        let old_path = legacy_dir.join("config-gpui.toml");
        let old_local = settings_files::overrides_path(&old_path);
        if fs::symlink_metadata(&old_path).is_err() && fs::symlink_metadata(&old_local).is_err() {
            return Ok(());
        }
        let old_lock_path = settings_files::lock_path(&old_path);
        let old_lock = settings_files::open_lock(&old_lock_path)
            .map_err(|error| crate::Error::from(error).at_path(&old_lock_path))?;
        old_lock
            .lock()
            .map_err(|error| crate::Error::from(error).at_path(&old_lock_path))?;

        let old_original = settings_files::read(&old_path)
            .map_err(|error| crate::Error::from(error).at_path(&old_path))?;
        let old_personal = old_original.as_deref().and_then(settings_files::personal);
        let old_local_present = fs::symlink_metadata(&old_local).is_ok();
        let old_overrides = settings_files::read(&old_local)
            .map_err(|error| crate::Error::from(error).at_path(&old_local))?;

        match (old_personal, old_overrides.as_deref(), old_local_present) {
            (Some(personal), Some(overrides), _) if personal != overrides => {
                return Err(Error::MigrationConflict {
                    original: old_path,
                    local: old_local,
                }
                .into());
            }
            (Some(_), None, true) => {
                return Err(Error::MigrationConflict {
                    original: old_path,
                    local: old_local,
                }
                .into());
            }
            (Some(personal), None, false) => {
                Self::parse_over(personal, &Daemon::default())
                    .map_err(|error| error.at_path(&old_path))?;
                settings_files::create(new_local, personal)
                    .map_err(|error| crate::Error::from(error).at_path(new_local))?;
                sync_file_and_dir(new_local, new_dir)?;
                let _ = fs::remove_file(&old_path);
            }
            (Some(_), Some(_), _) => {
                config_migration::move_entry(&old_local, new_local)
                    .map_err(|error| crate::Error::from(error).at_path(new_local))?;
                let _ = fs::remove_file(&old_path);
            }
            (None, Some(_), _) | (None, None, true) => {
                config_migration::move_entry(&old_local, new_local)
                    .map_err(|error| crate::Error::from(error).at_path(new_local))?;
                if old_original.is_some() {
                    let _ = fs::remove_file(&old_path);
                }
            }
            (None, None, false) => {
                if old_original.is_some() {
                    let _ = fs::remove_file(&old_path);
                }
            }
        }
        drop(old_lock);
        let _ = fs::remove_file(&old_lock_path);
        Ok(())
    }

    /// Persist only the theme selection, retaining the latest on-disk settings.
    pub fn save_theme(&self, name: &str) -> Result<()> {
        self.save_theme_at(name, &Self::path()?)
    }

    pub(super) fn save_theme_at(&self, name: &str, path: &Path) -> Result<()> {
        let (_lock, local) = Self::prepare_files(path)?;
        self.save_theme_path(name, &local)
    }

    pub(super) fn save_theme_path(&self, name: &str, path: &Path) -> Result<()> {
        let selected = Self {
            theme: name.into(),
            ..self.clone()
        };
        selected.validate_theme()?;
        let result = (|| -> Result<()> {
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => LOCAL_CONFIG.into(),
                Err(error) => return Err(error.into()),
            };
            let mut document = text.parse::<toml_edit::DocumentMut>()?;
            let mut value = toml_edit::Value::from(name);
            if let Some(previous) = document.get("theme").and_then(toml_edit::Item::as_value) {
                *value.decor_mut() = previous.decor().clone();
            }
            document["theme"] = toml_edit::Item::Value(value);
            write_config(path, &document.to_string())?;
            Ok(())
        })();
        result.map_err(|error| error.at_path(path))
    }

    /// Persist only the sidebar layout, retaining the latest on-disk
    /// settings: a `layout = "..."` name is replaced in place, and a
    /// `[layout]` table gets its `mode`.
    pub fn save_layout(mode: LayoutMode) -> Result<()> {
        let (_lock, local) = Self::prepare_files(&Self::path()?)?;
        Self::save_layout_path(mode, &local)
    }

    pub(super) fn save_layout_path(mode: LayoutMode, path: &Path) -> Result<()> {
        let result = (|| -> Result<()> {
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => LOCAL_CONFIG.into(),
                Err(error) => return Err(error.into()),
            };
            let mut document = text.parse::<toml_edit::DocumentMut>()?;
            match document.get_mut("layout") {
                Some(item) if item.is_table_like() => {
                    if let Some(layout) = item.as_table_like_mut() {
                        layout.insert("mode", toml_edit::value(mode.name()));
                    }
                }
                Some(toml_edit::Item::Value(named)) => {
                    let decor = named.decor().clone();
                    *named = toml_edit::Value::from(mode.name());
                    *named.decor_mut() = decor;
                }
                _ => {
                    document.insert("layout", toml_edit::value(mode.name()));
                }
            }
            write_config(path, &document.to_string())
        })();
        result.map_err(|error| error.at_path(path))
    }

    /// Persist a batch of logical pixel sizes without replacing other overrides.
    /// The lock also serializes this edit with migration and other GUI saves.
    pub(crate) fn save_font_sizes(sizes: &[(FontFace, f32)]) -> Result<()> {
        let (_lock, local) = Self::prepare_files(&Self::path()?)?;
        Self::save_font_sizes_path(sizes, &local)
    }

    /// Persist usage visibility without replacing provider settings.
    pub(crate) fn save_usage_visibility(show: bool) -> Result<()> {
        let (_lock, local) = Self::prepare_files(&Self::path()?)?;
        Self::save_usage_visibility_path(show, &local)
    }

    pub(super) fn save_usage_visibility_path(show: bool, path: &Path) -> Result<()> {
        let result = (|| -> Result<()> {
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => LOCAL_CONFIG.into(),
                Err(error) => return Err(error.into()),
            };
            let mut document = text.parse::<toml_edit::DocumentMut>()?;
            let usage = document
                .entry("usage")
                .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
                .as_table_like_mut()
                .ok_or(Error::InvalidUsageTable)?;
            let mut value = toml_edit::Value::from(show);
            if let Some(previous) = usage.get("show").and_then(toml_edit::Item::as_value) {
                *value.decor_mut() = previous.decor().clone();
            }
            usage.insert("show", toml_edit::Item::Value(value));
            write_config(path, &document.to_string())
        })();
        result.map_err(|error| error.at_path(path))
    }

    /// Persist the Details pill's size bands without replacing other overrides.
    pub(crate) fn save_project_size(scale: super::ProjectSizeScale) -> Result<()> {
        let (_lock, local) = Self::prepare_files(&Self::path()?)?;
        Self::save_project_size_path(scale, &local)
    }

    pub(super) fn save_project_size_path(
        scale: super::ProjectSizeScale,
        path: &Path,
    ) -> Result<()> {
        let result = (|| -> Result<()> {
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => LOCAL_CONFIG.into(),
                Err(error) => return Err(error.into()),
            };
            let mut document = text.parse::<toml_edit::DocumentMut>()?;
            let table = document
                .entry("project_size")
                .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
                .as_table_like_mut()
                .ok_or(Error::InvalidProjectSizeTable)?;
            for (key, value) in [
                ("green", scale.green),
                ("yellow", scale.yellow),
                ("orange", scale.orange),
                ("red", scale.red),
            ] {
                let mut value = toml_edit::Value::from(i64::from(value));
                if let Some(previous) = table.get(key).and_then(toml_edit::Item::as_value) {
                    *value.decor_mut() = previous.decor().clone();
                }
                table.insert(key, toml_edit::Item::Value(value));
            }
            write_config(path, &document.to_string())
        })();
        result.map_err(|error| error.at_path(path))
    }

    /// Persist one change to the `[code]` table, keeping the rest of the
    /// local file.
    pub(crate) fn save_code(edit: super::CodeEdit) -> Result<()> {
        let (_lock, local) = Self::prepare_files(&Self::path()?)?;
        Self::save_code_path(&edit, &local)
    }

    pub(super) fn save_code_path(edit: &super::CodeEdit, path: &Path) -> Result<()> {
        use super::{CodeEdit, CodeMode};
        let result = (|| -> Result<()> {
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => LOCAL_CONFIG.into(),
                Err(error) => return Err(error.into()),
            };
            let mut document = text.parse::<toml_edit::DocumentMut>()?;
            let (key, value): (_, Option<toml_edit::Value>) = match edit {
                CodeEdit::Url(url) => ("url", url.as_ref().map(|url| url.as_str().into())),
                CodeEdit::Mode(mode) => (
                    "mode",
                    Some(match mode {
                        CodeMode::Start => "start".into(),
                        CodeMode::Address => "address".into(),
                    }),
                ),
                CodeEdit::Port(port) => ("port", Some(i64::from(port.get()).into())),
                CodeEdit::AcceptLicense => ("license_accepted", Some(true.into())),
            };
            match value {
                Some(mut value) => {
                    let code = document
                        .entry("code")
                        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
                        .as_table_like_mut()
                        .ok_or(Error::InvalidCodeTable)?;
                    if let Some(previous) = code.get(key).and_then(toml_edit::Item::as_value) {
                        *value.decor_mut() = previous.decor().clone();
                    }
                    code.insert(key, toml_edit::Item::Value(value));
                }
                None => {
                    let Some(code) = document
                        .get_mut("code")
                        .and_then(toml_edit::Item::as_table_like_mut)
                    else {
                        return Ok(());
                    };
                    code.remove(key);
                    if code.is_empty() {
                        document.remove("code");
                    }
                }
            }
            write_config(path, &document.to_string())
        })();
        result.map_err(|error| error.at_path(path))
    }

    /// Persist only the contrast setting, keeping the rest of the local file.
    pub(crate) fn save_contrast(contrast: Contrast) -> Result<()> {
        let (_lock, local) = Self::prepare_files(&Self::path()?)?;
        Self::save_contrast_path(contrast, &local)
    }

    pub(super) fn save_contrast_path(contrast: Contrast, path: &Path) -> Result<()> {
        let result = (|| -> Result<()> {
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => LOCAL_CONFIG.into(),
                Err(error) => return Err(error.into()),
            };
            let mut document = text.parse::<toml_edit::DocumentMut>()?;
            let mut value = toml_edit::Value::from(contrast.name());
            if let Some(previous) = document.get("contrast").and_then(toml_edit::Item::as_value) {
                *value.decor_mut() = previous.decor().clone();
            }
            document["contrast"] = toml_edit::Item::Value(value);
            write_config(path, &document.to_string())
        })();
        result.map_err(|error| error.at_path(path))
    }

    /// Persist only the Agents section visibility, keeping the rest of the local file.
    pub(crate) fn save_show_agents(show: bool) -> Result<()> {
        let (_lock, local) = Self::prepare_files(&Self::path()?)?;
        Self::save_show_agents_path(show, &local)
    }

    pub(super) fn save_show_agents_path(show: bool, path: &Path) -> Result<()> {
        let result = (|| -> Result<()> {
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => LOCAL_CONFIG.into(),
                Err(error) => return Err(error.into()),
            };
            let mut document = text.parse::<toml_edit::DocumentMut>()?;
            let mut value = toml_edit::Value::from(show);
            if let Some(previous) = document
                .get("show_agents")
                .and_then(toml_edit::Item::as_value)
            {
                *value.decor_mut() = previous.decor().clone();
            }
            document["show_agents"] = toml_edit::Item::Value(value);
            write_config(path, &document.to_string())
        })();
        result.map_err(|error| error.at_path(path))
    }

    /// `None` removes the local override, inheriting the platform's managed default.
    pub(crate) fn save_font_family(face: FontFace, family: Option<&str>) -> Result<()> {
        let (_lock, local) = Self::prepare_files(&Self::path()?)?;
        Self::save_font_family_path(face, family, &local)
    }

    pub(crate) fn save_all_font_families(family: Option<&str>) -> Result<()> {
        let (_lock, local) = Self::prepare_files(&Self::path()?)?;
        Self::save_font_families_path(
            &[
                FontFace::Sidebar,
                FontFace::Tabs,
                FontFace::Terminal,
                FontFace::Ui,
            ],
            family,
            &local,
        )
    }

    pub(super) fn save_font_family_path(
        face: FontFace,
        family: Option<&str>,
        path: &Path,
    ) -> Result<()> {
        Self::save_font_families_path(&[face], family, path)
    }

    pub(super) fn save_font_families_path(
        faces: &[FontFace],
        family: Option<&str>,
        path: &Path,
    ) -> Result<()> {
        if family.is_some_and(|name| name.trim().is_empty()) {
            return Err(Error::EmptyFontFamily("fonts").into());
        }
        let result = (|| -> Result<()> {
            let text = fs::read_to_string(path)?;
            let mut document = text.parse::<toml_edit::DocumentMut>()?;
            for face in faces {
                if let Some(family) = family {
                    let font = document
                        .entry(face.name())
                        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
                    let table = font
                        .as_table_like_mut()
                        .ok_or(Error::EmptyFontFamily(face.name()))?;
                    let mut value = toml_edit::Value::from(family);
                    if let Some(previous) = table.get("family").and_then(toml_edit::Item::as_value)
                    {
                        *value.decor_mut() = previous.decor().clone();
                    }
                    table.insert("family", toml_edit::Item::Value(value));
                } else if let Some(table) = document
                    .get_mut(face.name())
                    .and_then(toml_edit::Item::as_table_like_mut)
                {
                    table.remove("family");
                }
            }
            write_config(path, &document.to_string())
        })();
        result.map_err(|error| error.at_path(path))
    }

    pub(super) fn save_font_sizes_path(sizes: &[(FontFace, f32)], path: &Path) -> Result<()> {
        for &(face, size) in sizes {
            if !size.is_finite() || !FONT_SIZE_RANGE.contains(&size) {
                return Err(Error::InvalidFontSize(face.name()).into());
            }
        }
        let result = (|| -> Result<()> {
            let text = fs::read_to_string(path)?;
            let mut document = text.parse::<toml_edit::DocumentMut>()?;
            for &(face, size) in sizes {
                let font = document
                    .entry(face.name())
                    .or_insert(toml_edit::Item::Table(toml_edit::Table::new()));
                let table = font
                    .as_table_like_mut()
                    .ok_or(Error::InvalidFontSize(face.name()))?;
                let mut value = toml_edit::Value::from(size as f64);
                if let Some(previous) = table.get("size").and_then(toml_edit::Item::as_value) {
                    *value.decor_mut() = previous.decor().clone();
                }
                table.insert("size", toml_edit::Item::Value(value));
            }
            write_config(path, &document.to_string())
        })();
        result.map_err(|error| error.at_path(path))
    }
}

fn sync_file_and_dir(file: &Path, dir: &Path) -> Result<()> {
    // Windows FlushFileBuffers requires write access, including when
    // resuming a migration whose local copy already exists. Never truncate.
    fs::OpenOptions::new()
        .write(true)
        .open(file)
        .and_then(|handle| handle.sync_all())
        .map_err(|error| crate::Error::from(error).at_path(file))?;
    // Publish the migration copy durably before replacing the only old
    // copy. Windows does not expose directory sync through std::fs.
    #[cfg(unix)]
    fs::File::open(dir)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| crate::Error::from(error).at_path(dir))?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

pub(super) fn write_config(path: &Path, text: &str) -> Result<()> {
    settings_files::replace(path, text).map_err(|error| crate::Error::from(error).at_path(path))
}
