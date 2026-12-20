# Kikya Browser — ULTIMATE ROADMAP

> Це робочий roadmap, а не обіцянка. Кожен пункт має бути підтверджений кодом,
> тестами та вимірюваннями. Позначки `[x]`, `[~]`, `[ ]` відображають реальний
> стан у репозиторії, а не бажаний.

## 1. Місія та принципи

Kikya Browser — десктопний браузер на Rust поверх системного web engine:

- Windows: WebView2 (Blink).
- Linux: WebKitGTK через wry.
- macOS: WKWebView (код є, але не є цільовою платформою першого етапу).

Головний пріоритет:

1. Продуктивність і передбачуване споживання RAM/CPU.
2. Стабільність і збереження даних.
3. Безпека без вимкнення sandbox/site isolation.
4. Функціональність, яка реально працює.
5. Підтримувана архітектура без зайвих абстракцій.

Заборонено:

- переписувати проєкт з нуля;
- ламати старі профілі, `config.txt`, `session.json`, `settings.json`;
- додавати залежності без потреби;
- заявляти про продуктивність без вимірювань;
- обходити антибот-перевірки підробкою ідентичності браузера.

## 2. Поточний стан (v0.7.0)

Фактично в репозиторії:

- Один Rust-бінарник `chromium-rust` (не Cargo workspace).
- `winit` + `wry`; окремий chrome WebView і окремий WebView на вкладку.
- Rust-генеровані панелі/теми/стан; `src/chrome.html` — тонкий рендерер.
- JSON-сховище профілю: bookmarks, history, settings, session, downloads.
- Профілі, folder sync, unpacked extensions (Windows), anti-phishing,
  SmartScreen, оновлення, Linux tarball.
- Windows installer/portable exe; Linux AppImage ще не реалізовано.

Поточні обмеження:

- Немає workspace-розділення на crates.
- Немає SQLite, Tokio, tracing як обов'язкового runtime-шару.
- Немає повноцінної AI-підсистеми.
- Немає автоматизованого benchmark harness.
- Linux extensions не підтримуються (обмеження WebKitGTK).
- Linux потребує X11/XWayland.

## 3. Фази

### Phase 0 — Audit & Baselines — `[~]`

- [x] Огляд структури репозиторію та модулів.
- [x] Підтвердження критичних дефектів у коді.
- [x] Базові метрики Windows release-бінарника (1 вкладка).
- [x] Документи `ARCHITECTURE_AUDIT.md`, `PERFORMANCE_BASELINE.md`,
  `TECHNICAL_DEBT.md`, `ULTIMATE_ROADMAP.md`.
- [ ] Повний baseline для 5/10/20 вкладок, важких сайтів, відео, idle,
  довгої сесії та відновлення сесії.
- [ ] Порівняння з Chrome на однаковому обладнанні та сценаріях.

### Phase 1 — Performance & Stability — `[ ]`

- [ ] Виправити втрату сесії при закритті останнього вікна/вкладки.
- [ ] Завершити перевірку download filename/extension на реальних сайтах.
- [ ] Прибрати або підтвердити шкідливі WebView2 flags (`--process-per-site`,
  `--js-flags`, `--disable-hang-monitor`, `--disable-field-trial-config`).
- [ ] Перевірити частоту state push, suspend/memory saver і введення тексту.
- [ ] Додати performance regression tests/benchmarks.
- [ ] Перевірити довгу сесію на витоки та деградацію.

### Phase 2 — Engine Abstraction — `[ ]`

- [ ] Винести engine contract у `kikya-engine-api`.
- [ ] WebView2 adapter.
- [ ] WebKitGTK adapter.
- [ ] Capability registry.
- [ ] Lifecycle/resource manager.
- [ ] Crash recovery.

### Phase 3 — Browser Core — `[~]`

- [x] Базові вкладки, навігація, історія, закладки, zoom, find, downloads.
- [x] Профілі, session restore, closed tabs.
- [ ] Вертикальні вкладки, групи, split view, tab search/preview.
- [ ] Workspaces.
- [ ] Повноцінний download manager (pause/resume/retry/queue).
- [ ] Bookmark folders/tags/import/export.
- [ ] Reader mode, screenshots, notes, task manager.

### Phase 4 — Kikya AI — `[ ]`

- [ ] Provider manager (OpenAI, Anthropic, Gemini, DeepSeek, OpenRouter, Ollama,
  custom OpenAI-compatible).
- [ ] Model registry/router, streaming, token budget, usage tracking.
- [ ] Context engine з явним вибором даних користувачем.
- [ ] AI sidebar, page intelligence, multi-tab analysis.
- [ ] Agents з обмеженими правами та підтвердженням небезпечних дій.
- [ ] Захищене зберігання API-ключів; AI вимкнений за замовчуванням.

### Phase 5 — Security & Privacy — `[~]`

- [x] Anti-phishing, blocklist/feed, SmartScreen, download name sanitization.
- [x] HTTPS/localhost parsing hardening.
- [ ] Privacy dashboard, permissions UI, tracking protection.
- [ ] Secure password storage/autofill.
- [ ] Download security/integrity checks.
- [ ] Private browsing.

### Phase 6 — Extensions Ecosystem — `[~]`

- [x] Unpacked extensions folder + scan + install from folder (Windows).
- [ ] Native install from folder/zip, enable/disable/remove UI.
- [ ] Extension permissions/errors/updates.
- [ ] Compatibility matrix for Chrome Extension APIs.
- [ ] Extension/theme marketplace (без фальшивих обіцянок повної сумісності).

### Phase 7 — Sync & Cloud — `[~]`

- [x] Folder-based sync bookmarks/history/settings.
- [ ] Native sync setup UI (folder picker, toggle, status).
- [ ] Conflict resolution, offline queue, backup/restore.
- [ ] Provider-independent encrypted sync.
- [ ] Sync tabs/workspaces/profiles/extension metadata.

### Phase 8 — Distribution — `[~]`

- [x] Windows installer/portable exe.
- [x] Linux tarball + CI release workflow.
- [ ] Linux AppImage як основний формат.
- [ ] SHA-256, clean-environment tests, package validation.
- [ ] Automatic update verification/signing.

### Phase 9 — Production Hardening — `[ ]`

- [ ] Long-running/crash/stress tests.
- [ ] Compatibility tests (Windows 10/11, Ubuntu/Debian/Fedora/Arch,
  KDE/GNOME/Hyprland).
- [ ] Security audit.
- [ ] Performance audit.
- [ ] Release candidate → stable.

## 4. Перша ітерація (поточна)

Ціль: один підтверджений невеликий дефект + документація, без розширення scope.

Виконано:

- Завершено fix збереження розширення у download filename: пріоритет
  engine-suggested імені (WebView2 `ResultFilePath`) з fallback на URL.
- Додано regression tests для `.mp4`, sanitization і duplicate names.
- Windows: `cargo test --locked` — 20/20 passed; `cargo clippy --all-targets
  --locked` — clean.
- Створено audit/baseline/debt документи.
- Linux check заблоковано: WSL Debian VHDX відсутній; зміни в working tree,
  не закомічені.

Не входить у цю ітерацію:

- Session persistence fix.
- Bot-check/User-Agent fix.
- WebView2 flag cleanup.
- Native sync/extension UI.

Наступна рекомендована ітерація: **session persistence** (P0), потім
**User-Agent / bot checks** (P1), потім **lag/freeze audit** (P1).

## 5. Критерії готовності до реальних користувачів

- Немає відомих критичних регресій.
- Сесія, закладки, історія та налаштування не губляться після штатного виходу.
- Оновлення не пошкоджують профіль.
- Інсталятор і Linux-пакет перевірені на чистих системах.
- Є автоматизовані unit/regression/smoke тести.
- Є відтворювані benchmarks до/після змін.
- Документація чесно описує обмеження.
