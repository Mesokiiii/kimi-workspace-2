//! Конфигурация приложения Kimi.
//!
//! Хранилище:
//!   - %LOCALAPPDATA%\Kimi\kimi.json     — основной конфиг (атомарная запись + .bak)
//!   - %LOCALAPPDATA%\Kimi\hotkeys.json  — настройки хоткеев
//!   - %LOCALAPPDATA%\Kimi\Desktop{N}\   — папки рабочих столов
//!
//! Со старого пути C:\Kimi выполняется однократная миграция при старте.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::storage;

pub const MAX_DESKTOPS: usize = 20;

/// Текущая версия схемы конфига. Увеличиваем при breaking changes — миграция в `migrate_if_needed`.
pub const CONFIG_VERSION: u32 = 1;

/// Старое местоположение (наследие). Используется только для миграции и совместимости при удалении.
pub const LEGACY_KIMI_DIR: &str = "C:\\Kimi";

pub static CONFIG_LOCK: Mutex<()> = Mutex::new(());

/// Захватывает CONFIG_LOCK. Если предыдущий держатель упал в панике —
/// сбрасывает poison и возвращает рабочий guard. Это критично, чтобы
/// одна паника не "убивала" приложение навсегда.
pub fn lock_config() -> MutexGuard<'static, ()> {
    match CONFIG_LOCK.lock() {
        Ok(g) => g,
        Err(poisoned) => {
            // Защищаемое значение — `()`, бить нечего; выходим из poisoned-состояния.
            poisoned.into_inner()
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Data structures
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Desktop {
    pub id: i32,
    pub name: String,
    pub path: String,
    pub is_active: bool,
    pub file_count: i32,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct DesktopConfig {
    pub id: i32,
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct KimiConfig {
    /// Версия схемы. Если поле отсутствует в старом файле, считается 0.
    #[serde(default)]
    pub version: u32,
    pub desktops: Vec<DesktopConfig>,
    pub active_desktop_id: i32,
    pub original_desktop_path: String,
    pub virtual_desktop_mapping: HashMap<i32, String>,
}

impl Default for KimiConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            desktops: Vec::new(),
            active_desktop_id: 0,
            original_desktop_path: get_default_desktop_path(),
            virtual_desktop_mapping: HashMap::new(),
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Path resolution & migration
// ─────────────────────────────────────────────────────────────────────────────

static KIMI_DIR_CACHE: OnceLock<PathBuf> = OnceLock::new();

/// Возвращает корневую папку Kimi: `%LOCALAPPDATA%\Kimi`.
/// При первом вызове создаёт каталог и при необходимости мигрирует данные с `C:\Kimi`.
pub fn kimi_dir() -> PathBuf {
    KIMI_DIR_CACHE
        .get_or_init(|| {
            let dir = resolve_kimi_dir();
            let _ = fs::create_dir_all(&dir);
            migrate_legacy_dir_if_needed(&dir);
            // Чистим .tmp разумно: если есть target — удаляем tmp, иначе promote tmp → target.
            // Эту работу делает per-file storage::load_json при первом чтении каждого файла,
            // поэтому здесь мы НЕ удаляем tmp пакетно.
            dir
        })
        .clone()
}

fn resolve_kimi_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.is_empty() {
            return PathBuf::from(local).join("Kimi");
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("AppData").join("Local").join("Kimi");
    }
    // Самый последний фолбэк — старый путь, чтобы не потерять данные пользователя.
    PathBuf::from(LEGACY_KIMI_DIR)
}

/// Если есть `C:\Kimi` со старыми данными и текущий каталог пуст — переносим всё.
fn migrate_legacy_dir_if_needed(new_dir: &Path) {
    let legacy = PathBuf::from(LEGACY_KIMI_DIR);
    if !legacy.exists() || legacy == new_dir {
        return;
    }

    let new_config = new_dir.join("kimi.json");
    if new_config.exists() {
        // Новое местоположение уже инициализировано — миграцию не повторяем.
        return;
    }

    // Перемещаем содержимое (Desktop{N}, kimi.json, hotkeys.json и их .bak).
    if let Ok(entries) = fs::read_dir(&legacy) {
        for entry in entries.flatten() {
            let from = entry.path();
            let Some(name) = from.file_name() else { continue };
            let to = new_dir.join(name);
            if to.exists() {
                continue;
            }
            // Сначала пробуем rename (быстро, атомарно в пределах тома).
            if fs::rename(&from, &to).is_ok() {
                continue;
            }
            // Если кросс-томный rename — копируем, потом удаляем оригинал.
            if from.is_dir() {
                if copy_dir_recursive(&from, &to).is_ok() {
                    let _ = fs::remove_dir_all(&from);
                }
            } else if fs::copy(&from, &to).is_ok() {
                let _ = fs::remove_file(&from);
            }
        }
    }

    // Если каталог пуст — удаляем (если нет — оставляем нетронутым).
    let _ = fs::remove_dir(&legacy);
}

fn copy_dir_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&src, &dst)?;
        } else {
            fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Public API
// ─────────────────────────────────────────────────────────────────────────────

pub fn config_path() -> PathBuf {
    kimi_dir().join("kimi.json")
}

pub fn ensure_kimi_dir() -> Result<(), String> {
    let dir = kimi_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Не удалось создать директорию Kimi: {}", e))
}

pub fn load_config() -> KimiConfig {
    let path = config_path();

    let mut config: KimiConfig = storage::load_json(&path).unwrap_or_default();
    let mut dirty = false;

    // Миграция версий и санитизация.
    if migrate_if_needed(&mut config) {
        dirty = true;
    }
    if sanitize(&mut config) {
        dirty = true;
    }

    if dirty {
        let _ = save_config(&config);
    }
    config
}

pub fn save_config(config: &KimiConfig) -> Result<(), String> {
    ensure_kimi_dir()?;
    let mut to_save = config.clone();
    to_save.version = CONFIG_VERSION;
    storage::save_json(&config_path(), &to_save)
}

pub fn get_desktop_folder_path(id: i32) -> PathBuf {
    kimi_dir().join(format!("Desktop{}", id))
}

/// Возвращает следующий безопасный id для нового стола.
///
/// Учитывает И записи в конфиге, И orphan-папки `Desktop{N}` на диске.
/// Это исключает "воскрешение" старых файлов при переиспользовании id.
pub fn next_desktop_id_for(config: &KimiConfig) -> i32 {
    let from_config = config.desktops.iter().map(|d| d.id).max().unwrap_or(0);
    let from_disk = orphan_desktop_ids_on_disk().into_iter().max().unwrap_or(0);
    from_config.max(from_disk) + 1
}

/// Сканирует kimi_dir и возвращает все номера N, для которых существует папка `Desktop{N}`.
pub fn orphan_desktop_ids_on_disk() -> Vec<i32> {
    let dir = kimi_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(rest) = name.strip_prefix("Desktop") {
            if let Ok(n) = rest.parse::<i32>() {
                if n > 0 {
                    ids.push(n);
                }
            }
        }
    }
    ids
}

pub fn count_files_in_dir(path: &PathBuf) -> i32 {
    fs::read_dir(path)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter(|e| {
                    // Не считаем coords.kimi и его служебные файлы (.tmp, .bak1..bak3, .corrupt.*).
                    // На Windows имена case-insensitive — приводим к нижнему регистру.
                    let name = e.file_name();
                    let lower = name.to_string_lossy().to_lowercase();
                    !(lower == "coords.kimi" || lower.starts_with("coords.kimi."))
                })
                .count() as i32
        })
        .unwrap_or(0)
}

/// Проверяет, что путь является валидной папкой Desktop пользователя
/// и не указывает на каталог Kimi (исключает рекурсивную поломку).
pub fn is_safe_original_desktop_path(path: &str) -> bool {
    if path.trim().is_empty() {
        return false;
    }
    let p = PathBuf::from(path);
    if !p.is_absolute() {
        return false;
    }
    // Запрещаем любой путь внутри Kimi (нового или старого).
    let kimi = kimi_dir();
    if path_starts_with_ci(&p, &kimi) || path_starts_with_ci(&p, Path::new(LEGACY_KIMI_DIR)) {
        return false;
    }
    true
}

fn path_starts_with_ci(path: &Path, prefix: &Path) -> bool {
    let p = path.to_string_lossy().to_lowercase();
    let pref = prefix.to_string_lossy().to_lowercase();
    p.starts_with(&pref)
}

// ─────────────────────────────────────────────────────────────────────────────
// Internal helpers
// ─────────────────────────────────────────────────────────────────────────────

/// Возвращает true, если конфиг был изменён в процессе миграции.
fn migrate_if_needed(config: &mut KimiConfig) -> bool {
    let mut changed = false;
    if config.version < CONFIG_VERSION {
        // Сейчас миграций между версиями нет (мы на v1), но точка расширения готова.
        config.version = CONFIG_VERSION;
        changed = true;
    }
    changed
}

/// Чистит явно битые значения, чтобы конфиг не сломал приложение.
fn sanitize(config: &mut KimiConfig) -> bool {
    let mut changed = false;

    if !is_safe_original_desktop_path(&config.original_desktop_path) {
        config.original_desktop_path = get_default_desktop_path();
        changed = true;
    }

    // Уникальные id, отсечение мусорных.
    let mut seen = std::collections::HashSet::new();
    let before = config.desktops.len();
    config.desktops.retain(|d| d.id > 0 && seen.insert(d.id));
    if config.desktops.len() != before {
        changed = true;
    }

    if config.desktops.len() > MAX_DESKTOPS {
        config.desktops.truncate(MAX_DESKTOPS);
        changed = true;
    }

    // active_desktop_id должен быть либо 0 (никакой), либо существующий id.
    if config.active_desktop_id != 0
        && !config.desktops.iter().any(|d| d.id == config.active_desktop_id)
    {
        config.active_desktop_id = 0;
        changed = true;
    }

    // Чистим mapping от ссылок на несуществующие столы.
    let valid_ids: std::collections::HashSet<i32> =
        config.desktops.iter().map(|d| d.id).collect();
    let before_map = config.virtual_desktop_mapping.len();
    config.virtual_desktop_mapping.retain(|id, _| valid_ids.contains(id));
    if config.virtual_desktop_mapping.len() != before_map {
        changed = true;
    }

    changed
}

fn get_default_desktop_path() -> String {
    #[cfg(windows)]
    {
        let path = crate::desktop::get_desktop_path_from_registry()
            .unwrap_or_else(|_| fallback_desktop_path());
        if !is_safe_original_desktop_path(&path) {
            return fallback_desktop_path();
        }
        path
    }
    #[cfg(not(windows))]
    {
        fallback_desktop_path()
    }
}

fn fallback_desktop_path() -> String {
    let profile = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\Default".to_string());
    format!("{}\\Desktop", profile)
}
