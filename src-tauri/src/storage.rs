//! Безопасное хранилище JSON-файлов.
//!
//! Гарантии:
//!   * Атомарная запись (никаких "полузаписанных" состояний при крахе/отключении питания).
//!   * Кольцевые резервные копии (.bak1..bak3 с ротацией).
//!   * Восстановление при коррупции основного файла из любого валидного бэкапа.
//!   * Восстановление "висящего" .tmp при предыдущем крахе.
//!   * Коррапченные файлы складываются в карантин (.corrupt.<unix-ts>) до перезаписи.
//!   * Retry на ERROR_SHARING_VIOLATION (антивирус/индексатор).

use serde::de::DeserializeOwned;
use serde::Serialize;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Сколько .bak-копий держим. bak1 — самая свежая, bakN — самая старая.
pub const BACKUP_COUNT: usize = 3;

/// Максимум попыток retry для transient ошибок (AV/индексатор/sharing violation).
const RETRY_ATTEMPTS: u32 = 6;
/// Базовая задержка между попытками. С backoff даёт суммарно <= ~600мс.
const RETRY_BASE_MS: u64 = 20;
/// Жёсткий cap на общее время retry — чтобы CONFIG_LOCK не висел дольше.
const RETRY_TOTAL_BUDGET_MS: u64 = 700;

// ─────────────────────────────────────────────────────────────────────────────
// Public API
// ─────────────────────────────────────────────────────────────────────────────

/// Атомарно записывает байты в `target`.
///
/// Алгоритм (даёт устойчивость к крахам/отключению питания):
///   1. Пишем `target.tmp`, делаем sync_all.
///   2. Сдвигаем кольцо бэкапов: bakN-1 → bakN, ..., bak1 → bak2 (rename'ы).
///   3. Атомарно переносим target → bak1 (rename).
///   4. Атомарно переносим tmp → target (rename).
///
/// Если процесс крашится:
///   * после шага 1 — на диске есть валидный target и валидный tmp; recovery подхватит.
///   * после шага 3 — на диске валидный bak1 (бывший target) и валидный tmp; recovery подхватит.
///   * после шага 4 — всё ок, новый target.
pub fn atomic_write(target: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create_dir_all({}): {}", parent.display(), e))?;
        }
    }

    let tmp = tmp_path(target);

    // Шаг 1: пишем tmp + fsync.
    {
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("open tmp {}: {}", tmp.display(), e))?;
        f.write_all(data)
            .map_err(|e| format!("write tmp {}: {}", tmp.display(), e))?;
        f.sync_all()
            .map_err(|e| format!("sync tmp {}: {}", tmp.display(), e))?;
    }

    // Шаг 2: ротация bak'ов (только если есть исходный target — иначе нечего ротировать).
    if target.exists() {
        rotate_backups(target);

        // Шаг 3: target → bak1 атомарным rename.
        let bak1 = backup_path(target, 1);
        let _ = remove_with_retry(&bak1); // на всякий: вдруг ротация ничего не сдвинула.
        if let Err(e) = rename_with_retry(target, &bak1) {
            // Если перенести target не удалось (например, файл захвачен) — fallback к copy+remove tmp.
            // Это даёт минимальную деградацию: tmp применяется поверх старого target, бэкапа bak1 не будет.
            return finalize_via_replace(&tmp, target, Some(e));
        }
    }

    // Шаг 4: tmp → target.
    rename_with_retry(&tmp, target)
        .map_err(|e| format!("rename {} -> {}: {}", tmp.display(), target.display(), e))?;
    Ok(())
}

/// Сериализует и атомарно сохраняет.
pub fn save_json<T: Serialize>(target: &Path, value: &T) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("serialize {}: {}", target.display(), e))?;
    atomic_write(target, &json)
}

/// Загружает JSON, проходя цепочку: target → bak1 → ... → bakN.
///
/// Если основной испорчен, но какой-то бэкап парсится — основной восстанавливается.
/// Коррапченный основной заранее переносится в `target.corrupt.<ts>` (карантин).
pub fn load_json<T: DeserializeOwned + Serialize>(target: &Path) -> Option<T> {
    // Перед чтением: восстановим, если в прошлый раз процесс упал на полпути.
    recover_stale_tmp::<T>(target);

    if let Some(value) = try_read::<T>(target) {
        return Some(value);
    }

    // Основной файл существует, но не парсится → карантин.
    if target.exists() {
        let _ = quarantine_corrupt(target);
    }

    // Перебираем бэкапы от свежего к старому.
    for i in 1..=BACKUP_COUNT {
        let bak = backup_path(target, i);
        if let Some(value) = try_read::<T>(&bak) {
            // Восстанавливаем основной из этого бэкапа.
            if let Ok(bytes) = serde_json::to_vec_pretty(&value) {
                let _ = atomic_write(target, &bytes);
            }
            return Some(value);
        } else if bak.exists() {
            let _ = quarantine_corrupt(&bak);
        }
    }

    None
}

/// Удаляет .tmp от прошлой неудачной записи. Если tmp валидный, а target отсутствует —
/// промоутим tmp → target (восстанавливаем последнюю успешно записанную версию).
///
/// ВАЖНО: эта функция работает БЕЗ проверки парсинга — используйте только когда тип
/// неизвестен. В load_json есть типизированная версия recover_stale_tmp.
#[allow(dead_code)]
pub fn cleanup_tmp(target: &Path) {
    let tmp = tmp_path(target);
    if !tmp.exists() {
        return;
    }
    if !target.exists() {
        let _ = rename_with_retry(&tmp, target);
    } else {
        let _ = remove_with_retry(&tmp);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Recovery helpers
// ─────────────────────────────────────────────────────────────────────────────

fn recover_stale_tmp<T: DeserializeOwned>(target: &Path) {
    let tmp = tmp_path(target);
    if !tmp.exists() {
        return;
    }

    let parses = read_with_retry(&tmp)
        .and_then(|c| serde_json::from_str::<T>(&c).ok())
        .is_some();

    if parses && !target.exists() {
        // Сценарий: процесс упал между rename(target→bak1) и rename(tmp→target).
        // Свежий tmp валиден — восстанавливаем как target.
        let _ = rename_with_retry(&tmp, target);
    } else {
        // tmp некорректен или target уже на месте — выкидываем tmp.
        let _ = remove_with_retry(&tmp);
    }
}

fn quarantine_corrupt(path: &Path) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let nanos = now.subsec_nanos();
    let pid = std::process::id();
    let cnt = COUNTER.fetch_add(1, Ordering::Relaxed);

    // Имя гарантированно уникальное: ts.nanos.pid.counter — никаких коллизий
    // даже при двух коррапциях за наносекунду из одного процесса.
    let suffix = format!(".corrupt.{}_{:09}_{}_{}", secs, nanos, pid, cnt);
    let dest = append_extension(path, &suffix);

    // Если файл с таким именем как-то уже существует — последовательно ищем свободное.
    let mut final_dest = dest.clone();
    let mut salt: u64 = 0;
    while final_dest.exists() {
        salt += 1;
        final_dest = append_extension(path, &format!("{}_{}", suffix, salt));
        if salt > 10_000 {
            // Совсем фантастика — тогда просто удалим.
            return fs::remove_file(path);
        }
    }
    fs::rename(path, &final_dest)
}

// ─────────────────────────────────────────────────────────────────────────────
// Internal helpers
// ─────────────────────────────────────────────────────────────────────────────

fn try_read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    if !path.exists() {
        return None;
    }
    let content = read_with_retry(path)?;
    if content.trim().is_empty() {
        return None;
    }
    serde_json::from_str(&content).ok()
}

fn tmp_path(target: &Path) -> PathBuf {
    append_extension(target, ".tmp")
}

fn backup_path(target: &Path, index: usize) -> PathBuf {
    append_extension(target, &format!(".bak{}", index))
}

fn append_extension(target: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = target
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    target.with_file_name(name)
}

/// Сдвигает .bak{n-1} -> .bak{n}, удаляя самый старый.
/// Промежуточный bak1 (бывший target) делается отдельно — снаружи.
fn rotate_backups(target: &Path) {
    let oldest = backup_path(target, BACKUP_COUNT);
    if oldest.exists() {
        let _ = remove_with_retry(&oldest);
    }
    for i in (1..BACKUP_COUNT).rev() {
        let from = backup_path(target, i);
        let to = backup_path(target, i + 1);
        if from.exists() {
            let _ = rename_with_retry(&from, &to);
        }
    }
}

/// Fallback на случай, если rename(target→bak1) не получился (например, AV держит файл).
/// Заменяем target поверх через tmp напрямую: так теряется bak1, но данные не потеряны.
fn finalize_via_replace(
    tmp: &Path,
    target: &Path,
    rename_err: Option<String>,
) -> Result<(), String> {
    match rename_with_retry(tmp, target) {
        Ok(_) => Ok(()),
        Err(e) => Err(format!(
            "Не удалось ни переместить target в bak1 ({}), ни заменить target новым tmp: {}",
            rename_err.as_deref().unwrap_or("?"),
            e
        )),
    }
}

fn rename_with_retry(from: &Path, to: &Path) -> Result<(), String> {
    retry_io(
        || fs::rename(from, to),
        &format!("rename {} -> {}", from.display(), to.display()),
    )
}

fn remove_with_retry(path: &Path) -> Result<(), String> {
    retry_io(
        || match fs::remove_file(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
        &format!("remove {}", path.display()),
    )
}

/// Чтение с retry. Антивирус/индексатор могут на доли секунды держать файл —
/// одиночный fail не должен попасть в "корраптчено → карантин".
fn read_with_retry(path: &Path) -> Option<String> {
    let start = std::time::Instant::now();
    let budget = Duration::from_millis(RETRY_TOTAL_BUDGET_MS);
    let mut attempt: u32 = 0;
    loop {
        match fs::read_to_string(path) {
            Ok(content) => return Some(content),
            Err(e) if !is_transient(&e) => return None,
            Err(_) => {
                if start.elapsed() >= budget || attempt >= RETRY_ATTEMPTS {
                    return None;
                }
                let delay = RETRY_BASE_MS << attempt.min(5);
                let remaining = budget.saturating_sub(start.elapsed());
                thread::sleep(Duration::from_millis(delay).min(remaining));
                attempt += 1;
            }
        }
    }
}

fn retry_io<F>(mut op: F, label: &str) -> Result<(), String>
where
    F: FnMut() -> std::io::Result<()>,
{
    let start = std::time::Instant::now();
    let budget = Duration::from_millis(RETRY_TOTAL_BUDGET_MS);
    let mut attempt: u32 = 0;

    loop {
        match op() {
            Ok(()) => return Ok(()),
            Err(e) => {
                let last_err = format!("{}", e);
                // Не-transient: нет смысла повторять (NotFound, InvalidInput, OutOfSpace...).
                if !is_transient(&e) {
                    return Err(format!("{}: {}", label, last_err));
                }
                if start.elapsed() >= budget || attempt >= RETRY_ATTEMPTS {
                    return Err(format!("{}: {} (после {} попыток)", label, last_err, attempt + 1));
                }
                let delay = RETRY_BASE_MS << attempt.min(5);
                let remaining = budget.saturating_sub(start.elapsed());
                thread::sleep(Duration::from_millis(delay).min(remaining));
                attempt += 1;
            }
        }
    }
}

/// Является ли ошибка временной (есть смысл повторять).
/// На Windows большинство "файл занят антивирусом" приходит как PermissionDenied
/// или специфичные ResourceBusy/Interrupted/UnexpectedEof.
fn is_transient(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    match e.kind() {
        PermissionDenied | Interrupted | WouldBlock | TimedOut | UnexpectedEof => true,
        // Windows ERROR_SHARING_VIOLATION (32) и ERROR_LOCK_VIOLATION (33) —
        // оба маппятся в std как PermissionDenied (или Other на старых rust).
        // Подстрахуемся через raw_os_error.
        Other => matches!(e.raw_os_error(), Some(32) | Some(33) | Some(170)),
        _ => false,
    }
}
