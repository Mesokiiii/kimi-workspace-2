//! Сохранение и загрузка позиций иконок (атомарная запись + .bak бэкапы).

use super::layout::DesktopIconsLayout;
use crate::storage;
use std::path::Path;

const COORDS_FILE: &str = "coords.kimi";

pub fn load_icon_positions(desktop_path: &Path) -> DesktopIconsLayout {
    let coords_file = desktop_path.join(COORDS_FILE);
    storage::load_json(&coords_file).unwrap_or_default()
}

pub fn save_icon_positions(desktop_path: &Path, layout: &DesktopIconsLayout) -> Result<(), String> {
    let coords_file = desktop_path.join(COORDS_FILE);
    storage::save_json(&coords_file, layout)?;
    hide_file(&coords_file);
    Ok(())
}

#[cfg(windows)]
fn hide_file(path: &Path) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    let wide_path: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let _ = windows::Win32::Storage::FileSystem::SetFileAttributesW(
            windows::core::PCWSTR(wide_path.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN,
        );
    }
}

#[cfg(not(windows))]
fn hide_file(_path: &Path) {}
