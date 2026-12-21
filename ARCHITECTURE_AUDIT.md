# Kikya Browser — Architecture Audit

Дата аудиту: 2026-12-20  
Версія: 0.7.0 (`6c42b59`)  
Платформа перевірки: Windows 11 Pro, Rust 1.100.1

## 1. Фактичний стан репозиторію

- Це один Rust-бінарник `chromium-rust`, не Cargo workspace.
- `Cargo.toml`: `winit 0.30`, `wry 0.58`, `serde`, `serde_json`, `ureq`,
  `image`; Windows-only `webview2-com` + `windows 0.62`; Linux-only `gtk 0.19`.
- `Cargo.lock` закомічений; збірка/тести виконуються з `--locked`.
- Release profile: `opt-level=3`, LTO, `codegen-units=1`, `strip`, `panic=abort`.
- UI: окремий chrome WebView з `src/chrome.html`; панелі, теми, список вкладок,
  download display та адреса генеруються в Rust.
- Дані: JSON-файли в профілі; атомарний запис через `save_json`.
- Тести: unit/regression у `src/main.rs` та `src/theme.rs`; на момент аудиту
  20 тестів проходять на Windows.

## 2. Модулі

| Файл | Відповідальність |
| --- | --- |
| `src/main.rs` | Точка входу, `App`/`AppEvent`, `Tab`, `WinCtx`, WebView2 args, shortcuts, tests |
| `src/app.rs` | Стан застосунку, вікна/вкладки, IPC, панелі, layout, session/config/sync/extensions, updates |
| `src/engine.rs` | `BrowserEngine`/`WryEngine`: load, history, zoom, bounds, visibility, suspend, memory level, SmartScreen |
| `src/popup.rs` | `window.open` popup WebView factory, downloads, anti-phishing hooks |
| `src/platform.rs` | Win32/Linux window details: acrylic, rounded corners, resize, repaint |
| `src/storage.rs` | `Entry`, `Session`, `Settings`, `DownloadItem`, atomic JSON, downloads dir, open path |
| `src/config.rs` | `config.txt` parse/write/defaults |
| `src/sync.rs` | Folder sync bundle merge, env expansion, sync status |
| `src/extensions.rs` | Scan/install unpacked extensions, manifest parsing |
| `src/profiles.rs` | Profile base dir, IDs, list, remember/select |
| `src/security.rs` | Anti-phishing checks, blocklist/feed, warning page, tokens |
| `src/theme.rs` | Theme model, sanitization, presets, derived CSS, customize panel |
| `src/updater.rs` | GitHub release check/download/install |
| `src/util.rs` | URL/address helpers, NTP, download naming/sanitization, escaping |
| `src/chrome.html` | Тонкий chrome UI: tabs, address, panels, theme swap, IPC |

## 3. Потік даних

1. `main()` визначає профіль, читає `config.txt`, `settings.json`,
   `bookmarks.json`, `history.json`, `session.json`, запускає sync/feed/update.
2. `App::resumed()` створює вікно та chrome WebView, відновлює session lazy.
3. Chrome UI надсилає JSON через `window.ipc.postMessage` → `AppEvent::Ipc`.
4. `App::handle_ipc()` змінює стан, викликає `push_state()` (debounce 16 ms).
5. `push_state_win()` генерує повний JSON стану + готовий HTML панелі;
   `chrome.html::__rustSetState()` лише рендерить.
6. Контентні WebView надсилають `AppEvent::PageIpc` (shortcuts/find/security)
   та navigation/title/load events.
7. Persistence: `save_session()`, `save_bookmarks()`, `save_history()`,
   `save_settings()` ставлять dirty-прапорці; `flush_saves_now()` пише JSON.

## 4. Engine lifecycle

- Одна WebView на вкладку; активна видима, неактивні приховані.
- `max_live_tabs` обмежує кількість живих WebView; LRU-вкладки розмонтовуються.
- `memory_saver` знижує memory level фонових вкладок.
- `suspend_inactive_seconds` викликає `TrySuspend` після idle.
- Popup створюється всередині wry new-window handler і передається в `App`
  через `popup_pending`.
- Linux: GTK loop pump у `about_to_wait`; chrome container на X11 RGBA visual.

## 5. Безпека

Підтверджено в коді:

- Anti-phishing перевіряє URL до навігації та для popup.
- `security_continue` приймається лише для конкретної вкладки, URL і токена.
- SmartScreen вмикається через WebView2 settings, де підтримується.
- Download filename санітайзиться; шляхи резервуються атомарно.
- Локальні адреси (`localhost`, `127.0.0.0/8`, `[::1]`) парсяться строго.

Обмеження:

- Немає повного privacy dashboard/permissions UI.
- Немає secure password storage/autofill.
- Feed/blocklist — евристика + публічний список, не повноцінний Safe Browsing.

## 6. Підтверджені дефекти та ризики

### 6.1 Втрата сесії при закритті — FIXED (working tree)

Причина була: `close_window`/`close_tab` видаляли вікно до `write_session`, а
порожній список видаляв `session.json`; `flush_saves_now` на exit повторював це.

Виправлення:

- `storage::session_from_tabs` — чиста побудова Session (фільтр start/data,
  remap active, fallback на першу збережену вкладку).
- `storage::write_session_file` — запис або видалення `session.json`.
- `App::current_session` / `App::window_session` / `App::commit_final_session`.
- `close_window` і остання вкладка `close_tab` знімають snapshot ДО видалення
  вікна/вкладки, пишуть його і скидають `dirty_session`, щоб exit-flush не
  перезаписав файл порожнім списком.
- Unit test + E2E: graceful close → `session.json` містить вкладку; наступний
  запуск реально завантажує її.

Статус: виправлено, 23/23 tests, E2E пройдено на Windows.

### 6.2 Download filename без розширення — FIXED (working tree)

Причина: `with_download_started_handler` ігнорував engine-suggested `path`
(WebView2 `ResultFilePath`, який містить `Content-Disposition` ім'я та
розширення) і перезаписував його ім'ям з URL.

Виправлення:

- `util::download_file_name(url, suggested_path)` надає перевагу suggested
  filename, санітайзить його, а за відсутності розширення бере його з URL.
- `unique_download_path(dir, url, suggested_path)` резервує унікальний шлях.
- `app.rs` і `popup.rs` передають `Some(path.as_path())`.
- Regression test: `.mp4`, duplicate name, unsafe chars, URL fallback.

Статус: код і тести в working tree; Windows `cargo test --locked` 20/20,
`cargo clippy --all-targets --locked` clean. Linux-перевірка не виконана:
WSL Debian VHDX відсутній (`D:\WSL\Debian\ext4.vhdx`). Потрібні commit і
повторний Linux check.

### 6.3 Bot checks / User-Agent — FIXED (working tree)

Причина: `resolve_user_agent("auto")` синтезував `Chrome/{major}.0.0.0`, а
`.with_user_agent(...)` завжди перекривав нативний WebView2 UA (`Edg/...`) і
суперечив `Sec-CH-UA` client hints.

Виправлення: `resolve_user_agent` повертає `Option<String>` (`None` для
`auto`/порожнього); `with_user_agent_opt` застосовує override лише для
кастомного UA у звичайних вкладках і popup. E2E: `navigator.userAgent`
містить `Edg/159.0.0.0`; WebGL працює. Статус: fixed, test додано.

Доповнення 2026-12-21 (перевірено локальним HTTP-сервером, WebView2 159):
popup на Windows запитувався двічі (`with_url` + навігація `SetNewWindow`), а
з custom UA один із запитів ішов із нативним UA. Тепер `with_url` лишився
тільки для Linux, а custom UA додатково передається як `--user-agent`.
Результат: один запит, правильний UA, `window.opener` є, `Sec-CH-UA` не
змінився. Зміна UA через Reload config застосовується після перезапуску.

### 6.4 Lag / freezes / missed keystrokes — PARTIAL (flags fixed, needs measurement)

Виправлено: прибрано `--process-per-site`, `--js-flags=--max-old-space-size=384`,
`--disable-hang-monitor` (відновлено V8 default heap, hang monitor, стабільність
site isolation). Тест `browser_args_avoid_known_lag_flags` фіксує це.

Залишається перевірити вимірюваннями: частоту state pushes, `innerHTML`
панелей, `SHORTCUT_SCRIPT` і поведінку на важких сайтах.

### 6.5 Sync/extensions UX — MEDIUM, confirmed

- Extensions panel: текстове поле шляху + “Install”, без native folder picker,
  zip install, enable/disable/remove.
- Sync panel: показує шлях і просить редагувати `sync_dir` в `config.txt`,
  без folder picker/toggle.
- Профілі: створення/перемикання вже в UI, але без import/export/backup.

Статус: confirmed; заплановано після P0/P1 стабільності.

## 7. Припущення, які не підтверджені

- Наявність memory leak у Rust-оболонці.
- Проблеми GPU/VRAM.
- Необхідність CEF або власного engine.
- Потреба в SQLite/Tokio/tracing для поточного функціоналу.
- Повна сумісність Chrome Web Store.

Ці пункти не слід реалізовувати без вимірювань або конкретного запиту.

## 8. Обмеження сумісності

- Старі профілі: `%LOCALAPPDATA%\chromium-rust` (Windows) і
  `$XDG_DATA_HOME/kikya-browser` (Linux).
- `config.txt` keys і `session.json`/`settings.json` формати мають зберігатися.
- Unpacked extensions: `<profile>/extensions/<name>/manifest.json`.
- Linux: X11/XWayland; extensions не завантажуються WebKitGTK.
- Windows: WebView2 runtime є зовнішньою залежністю.

## 9. Висновок

Архітектура компактна й зрозуміла для поточного масштабу, але ще не готова
до цільової модульності. Найбільший негайний ризик — втрата сесії; далі —
UA/антибот-сумісність і lag. Розділення на crates, AI та AppImage мають сенс
після стабілізації P0/P1 і появи benchmark harness.
