# Kikya Browser — Technical Debt

Оновлено: 2026-12-20  
База: v0.7.0 (`6c42b59`) + поточні зміни в working tree

## 1. Пріоритети

| ID | Пріоритет | Проблема | Статус | Доказ / наступна дія |
| --- | --- | --- | --- | --- |
| SESSION-1 | **P0** | Втрата вкладок після закриття останнього вікна/вкладки | **Fixed & verified** | Snapshot до видалення вікна/вкладки + `dirty_session=false`; 23/23 tests; E2E close→restart відновлює вкладку |
| DL-1 | **P0** | Download без правильного розширення (`.mp4`) | **Fixed & verified (unit)** | `download_file_name`/`unique_download_path` зберігають WebView2 `ResultFilePath`; tests проходять. Потрібен real-site integration test |
| UA-1 | **P1** | Часті антибот-перевірки через синтетичний UA | **Fixed & verified** | `auto` не задає UA; E2E показує нативний `Edg/159.0.0.0`; custom UA працює |
| PERF-1 | **P1** | Lag/freezes/missed keystrokes | **Partial** | Прибрано `--process-per-site`, `--js-flags`, `--disable-hang-monitor`; лишилось виміряти state pushes, `innerHTML` панелей, heavy sites |
| UX-EXT-1 | **P1** | Extensions UI вимагає ручного шляху | Confirmed | Панель має текстове поле; потрібні native folder picker, zip install, enable/disable/remove |
| UX-SYNC-1 | **P1** | Sync UI просить редагувати `config.txt` | Confirmed | Потрібні folder picker, toggle, status/actions |
| ARCH-1 | **P2** | Один бінарник, немає workspace/crates | Known | Поетапне винесення engine API/core; не робити “big bang” |
| DIST-1 | **P2** | Linux AppImage відсутній | Known | Зараз tarball; потрібні AppDir/AppRun/desktop/icon/SHA-256/CI |
| BENCH-1 | **P2** | Немає автоматизованого benchmark suite | Partial | Є ручний Windows baseline; потрібні сценарії, JSON-звіти, Chrome-порівняння |
| TEST-1 | **P2** | Мало integration/E2E тестів | Known | 20 unit/regression тестів; потрібні session/restart/download/navigation smoke tests |
| DATA-1 | **P2** | JSON замість SQLite для великих історій/закладок | Known | Не міняти без вимірювання; JSON достатній для поточних обсягів |
| AI-1 | **P3** | Немає AI-підсистеми | Planned | Provider manager/context/privacy/secure keys; AI вимкнений за замовчуванням |
| SEC-1 | **P2** | Немає privacy dashboard/permissions UI | Known | Додати після стабілізації core |
| EXT-1 | **P2** | Linux extensions не підтримуються | Platform limitation | Чесне повідомлення в UI; не імітувати підтримку |
| PLAT-1 | **P2** | Linux потребує X11/XWayland | Known | Задокументовано; pure Wayland не підтримується |

## 2. P0 — Session persistence (наступна ітерація)

**Проблема:** закриття останнього вікна або останньої вкладки може знищити
`session.json`, тому після перезапуску вкладки не відновлюються.

**Корінь:**

- `App::close_window()`: `self.windows.remove(idx)` → `save_session()` →
  `flush_saves_now()`.
- `App::close_tab()`: остання вкладка → `self.windows.remove(idx)` →
  `save_session()`.
- `App::write_session()`: ітерує лише `self.windows`; якщо `saved_entries`
  порожній — `remove_file(session.json)`.
- `CloseRequested` / `AppEvent::CloseWindow` / `AppEvent::Exit` викликають
  `flush_saves_now()`.

**План:**

1. Винести побудову `Session` у чисту функцію, яку можна тестувати.
2. Перед видаленням останнього вікна зберегти snapshot відкритих вкладок.
3. Після snapshot встановити `dirty_session = false`, щоб exit-flush не
   перезаписав/видалив файл.
4. Для закриття не останнього вікна — писати session із решти вікон.
5. Regression test: snapshot → “exit flush” → файл існує з тими самими URL.

**Критерій готовності:** закрити вікно з 2–3 http-вкладками, запустити
бінарник знову — вкладки відновлюються; тест проходить на Windows і Linux.

## 3. P1 — User-Agent / bot checks

**Статус (2026-12-21): виправлено на Windows.** `auto` — нативний UA; custom —
однаковий у вкладках і popup, включно з першим HTTP-запитом. Client Hints
формує рушій. Не перевірено: частота антибот-перевірок на реальних сайтах,
popup на Linux.

**Проблема:** `auto` UA виглядає як Chrome, але WebView2 має `Edg/...` і
client hints; сайт бачить суперечливі дані.

**План:**

1. `resolve_user_agent` повертає `Option<String>` або окремий `UaMode`.
2. Для `auto` не викликати `.with_user_agent` — лишити нативний WebView2 UA.
3. Для custom UA — застосовувати явно.
4. Перевірити `reload_config` restart-notice і popup factory.
5. Не підробляти `Sec-CH-UA`; не “обходити” антибот, а усунути
   неузгодженість ідентичності.

**Критерій готовності:** `navigator.userAgent` і client hints узгоджені;
Google/GitHub/Cloudflare-тести не частіші за звичайний Chrome.

## 4. P1 — Lag / freezes / missed keystrokes

**Що перевірити:**

- Прибрати `--process-per-site` (або зробити opt-in) — він може шкодити
  стабільності/ізоляції.
- Прибрати/обґрунтувати `--js-flags=--max-old-space-size=384`.
- Прибрати `--disable-hang-monitor` і `--disable-field-trial-config`, якщо
  вони не потрібні.
- Зменшити частоту/розмір state push; не переписувати `panelList.innerHTML`,
  якщо користувач вводить текст у панелі.
- Перевірити `SHORTCUT_SCRIPT` на втручання у звичайний набір тексту.
- Виміряти CPU idle, tab switch latency, typing latency.

**Критерій готовності:** відтворюваний сценарій (10–20 вкладок, важкий сайт,
введення в address bar/панелі) без зависань; before/after метрики.

## 5. P1 — Native extensions/sync UX

**Extensions:**

- Native folder picker (Windows `IFileOpenDialog` з `FOS_PICKFOLDERS`).
- Install from folder; zip — лише після безпечної реалізації/залежності.
- Enable/disable/remove з оновленням `config.txt` і restart notice.
- Показувати permissions/errors, не обіцяти повну Chrome Web Store сумісність.

**Sync:**

- Folder picker для `sync_dir`.
- Toggle `sync_on_start`.
- Status, “Sync now”, “Open folder”, остання помилка.
- Не змушувати редагувати `config.txt` для базового налаштування.

## 6. Архітектурний борг

- Один crate → поступово `kikya-core`, `kikya-ui`, `kikya-engine-api`,
  `kikya-engine-webview2`, `kikya-engine-webkit`, `kikya-storage`,
  `kikya-security`, `kikya-sync`, `kikya-extensions`, `kikya-diagnostics`.
- Не створювати всі crates одразу; кожен крок має зменшувати зв'язність.
- `BrowserEngine` вже є точкою абстракції; не допускати прямих WebView2 API
  у browser core.
- JSON persistence залишити, доки немає виміряної потреби в SQLite.
- Tokio/tracing додавати лише для реальних async/telemetry задач.

## 7. Distribution / release debt

- Linux: AppImage як основний формат; зараз tarball.
- Windows: installer + portable; перевірити WebView2 runtime check.
- SHA-256 для артефактів, clean-environment smoke tests.
- Оновлення не повинні видаляти профіль без явного дозволу.
- Підпис/верифікація оновлень — за можливості платформи.

## 8. Testing debt

Потрібні:

- Session save/restore regression (P0).
- Download filename/extension integration (P0, unit вже є).
- Navigation/back/forward/reload smoke.
- Tab create/close/reorder/detach.
- Profile switch/restart.
- Sync merge/conflict.
- Extension scan/install/remove.
- Corrupt JSON recovery.
- Long-running stability.

Не запускати повний набір після кожної дрібної зміни; використовувати цільові
тести та періодичні повні прогони.

## 9. Правила роботи з боргом

1. Одна ітерація — одна чітка ціль.
2. Не більше 5 змінених вихідних файлів.
3. Кожен fix — з тестом або відтворюваним сценарієм.
4. Не ламати старі профілі/конфіги/сесії.
5. Не заявляти про виконане без `cargo test`/`clippy`/вимірювань.
6. Якщо блокер — задокументувати й зупинитися.
