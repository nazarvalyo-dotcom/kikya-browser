# Kikya Browser — Performance Baseline

Дата: 2026-12-20  
Версія: 0.7.0 (`6c42b59`)  
Статус: початковий baseline, не повний benchmark suite

## 1. Середовище

| Параметр | Значення |
| --- | --- |
| OS | Windows 11 Pro, 10.0.26300 |
| CPU | AMD Ryzen 5 5500, 6 cores / 12 threads |
| RAM | 15.8 GB |
| Rust | 1.100.1 (20ddd0171 2026-11-25) |
| Cargo | 1.100.1 |
| Web engine | WebView2 (системний runtime) |
| Build | release, `opt-level=3`, LTO, `codegen-units=1`, `strip`, `panic=abort` |

## 2. Артефакт

`target/release/chromium-rust.exe`

- Розмір: **4 145 664 bytes**
- SHA-256: `8268A51E618AF75EF0D55BC92655C386CEA4E8A431A0185FD641A52A6E4CF354`
- Це бінарник v0.7.0 до поточних змін у working tree.

## 3. Методика

- Профіль ізольовано через `CHROMIUM_RUST_PROFILE` у тимчасовій директорії.
- Запуск: `chromium-rust.exe about:blank` (одна вкладка).
- Startup: час до появи ненульового `MainWindowHandle`.
- Після появи вікна — очікування 5 секунд, потім вимірювання всього дерева
  процесів: `chromium-rust.exe` + дочірні `msedgewebview2.exe`.
- Working Set / Private Memory сумуються по процесах; CPU — сумарний
  `Get-Process.CPU` (секунди) на момент вимірювання.
- Cold run: перший запуск із новим профілем.
- Warm runs: 3 послідовні запуски, кожен із новим тимчасовим профілем.

Обмеження:

- Одна вкладка, `about:blank`; важкі сайти/відео не вимірювались.
- Немає median/p95 для cold run (лише один запуск).
- Немає порівняння з Chrome у цій ітерації.
- WebView2 runtime міг бути вже прогрітий у пам'яті ОС.
- Це не ізольоване вимірювання GPU/VRAM.

## 4. Результати

### Cold run

| Метрика | Значення |
| --- | ---: |
| Startup до вікна | 0.90 s |
| Процесів | 8 |
| Total Working Set | 422.1 MB |
| Total Private | 262.8 MB |
| Total CPU (на момент 5 s) | 4.82 s |

### Warm runs

| Run | Startup | ProcessCount | Working Set | Private | CPU |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.27 s | 8 | 414.6 MB | 273.7 MB | 4.38 s |
| 2 | 0.12 s | 8 | 406.5 MB | 255.5 MB | 4.06 s |
| 3 | 0.13 s | 8 | 410.7 MB | 262.7 MB | 4.27 s |
| **Median** | **0.13 s** | **8** | **410.7 MB** | **262.7 MB** | **4.27 s** |

### Розподіл (cold run, приклад)

| Процес | Working Set | Private | CPU |
| --- | ---: | ---: | ---: |
| `msedgewebview2.exe` (engine) | 104.8 MB | 99.1 MB | 2.67 s |
| `msedgewebview2.exe` (engine) | 104.7 MB | 65.6 MB | 0.94 s |
| `msedgewebview2.exe` (engine) | 57.2 MB | 22.6 MB | 0.12 s |
| `chromium-rust.exe` (shell) | 48.4 MB | 5.2 MB | 0.84 s |
| інші engine-процеси | 106.9 MB | 70.3 MB | 0.25 s |

Висновок: основна пам'ять припадає на WebView2-процеси, а не на Rust-shell.
Це очікувано для архітектури “shell + системний engine”. Без порівняння з
Chrome ці цифри не є доказом переваги.

### Після оптимізацій (working tree, 2026-12-20)

Зміни: прибрано `--process-per-site`, `--js-flags=--max-old-space-size=384`,
`--disable-hang-monitor`; `user_agent=auto` більше не підміняє нативний UA;
виправлено збереження сесії. Release-бінарник 4 145 664 bytes, SHA-256
`1D3D97ED6AFDAB8BE9ED5B758C20C93EBFF30A4DA047F7BA96661864BBE1FE5C`.

| Run | Startup | ProcessCount | Working Set | Private | CPU |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.26 s | 8 | 407.9 MB | 255.8 MB | 4.30 s |
| 2 | 0.13 s | 8 | 404.9 MB | 255.8 MB | 4.14 s |
| 3 | 0.13 s | 8 | 409.5 MB | 261.2 MB | 4.47 s |
| **Median** | **0.13 s** | **8** | **407.9 MB** | **255.8 MB** | **4.30 s** |

Різниця з початковим baseline (410.7 MB WS / 262.7 MB private) у межах
шуму ±5–10 MB. Це очікувано: у сценарії `about:blank` немає важких сторінок,
а зміни flags спрямовані на лаг/стабільність, не на базовий footprint.

E2E-перевірка (release, локальний HTTP): WebGL доступний (`webgl:true`),
нативний UA `... Chrome/159.0.0.0 Safari/537.36 Edg/159.0.0.0`, сесія
зберігається при закритті останнього вікна і відновлюється після перезапуску
(`GET /webgl.html` у другому запуску).

### Чому <100 MB недосяжно на WebView2

Розподіл private memory для 1 вкладки `about:blank` (8 процесів):

| Процес | Private |
| --- | ---: |
| `msedgewebview2.exe` GPU process | ~108 MB |
| `msedgewebview2.exe` browser process | ~65 MB |
| network utility | ~43 MB |
| 2 renderer (chrome UI + page) | ~42 MB |
| storage utility + crashpad + shell | ~15 MB |

Навіть без Rust-shell і без сторінки WebView2 запускає browser, GPU, network
і storage процеси. Досягти <100 MB можливо лише шляхом відмови від
Chromium-процесів (`--single-process`/`--disable-gpu`), що ламає site
isolation/WebGL або стабільність і заборонено вимогами.

Альтернативи, оцінені станом на 2026:

- **Servo**: експериментальний, неповна сумісність сучасних сайтів/WebGL;
  можливий майбутній backend за існуючим `BrowserEngine`, але не заміна зараз.
- **WebKitGTK на Windows**: офіційно не підтримується, збірка/пакування
  нетривіальні; лишається Linux-backend.
- **Ultralight / Sciter**: пропрієтарні, обмежена сумісність із сучасним web;
  не підходять для повноцінного браузера.
- **CEF**: важчий за WebView2.
- **WKWebView**: лише macOS.

Висновок: для Windows пріоритет — стабільність і пам'ять при багатьох
вкладках (suspend/LRU/memory_saver), а не недосяжний baseline <100 MB.
Реальний важіль для 4+ вкладок — `max_live_tabs`, `suspend_inactive_seconds`
та `memory_saver`; їхній вплив треба виміряти окремим сценарієм із 5–10
вкладками.

### 2026-12-21: A/B трьох збірок на одному стані системи

`about:blank`, свіжий профіль на кожен запуск, 7 запусків кожної збірки по
черзі, вимірювання через 5 с по всьому дереву процесів. Медіани:

| Збірка | Working Set | Private (min–max) | CPU |
| --- | ---: | ---: | ---: |
| `b7949d6` (до редизайну) | 408.2 MB | 321.1 MB (317.4–440.1) | 4.38 s |
| `db3f04c` (редизайн) | 407.5 MB | 319.5 MB (313.6–333.7) | 4.30 s |
| `db3f04c` + UA/popup fix | 403.4 MB | 330.4 MB (308.9–344.6) | 3.95 s |

Різниця між збірками в межах шуму. Private вища за 255.8 MB від 2026-12-20
для всіх збірок, включно з `b7949d6`, тож це не регресія коду; причину зміни
середовища не встановлено. Порівнювати варто лише A/B в одному сеансі.
Фінальний release: 4 149 248 bytes, SHA-256
`367334182D30FE5E200E2541C2C6ADF5B04CFF506B9F341E7CE4B9A958C30D6F`.

## 5. Що виміряти далі

Обов'язкові сценарії для повного baseline:

1. Cold/warm startup (5+ повторів, median/p95).
2. 1 / 5 / 10 / 20 вкладок.
3. Важкі сайти (наприклад, YouTube, Google Docs, GitHub).
4. Відео playback.
5. Long-running session (30–60+ хвилин).
6. Tab switching latency.
7. Idle CPU/RAM після 5 хвилин.
8. Download (великий файл, коректність розширення).
9. Session restoration.
10. Ті самі сценарії для Chrome на цьому ж обладнанні.

Додатково для Linux:

- PSS/USS з `/proc/<pid>/smaps_rollup`.
- Окремі процеси WebKitGTK/GTK.
- Перевірка на X11/XWayland.

## 6. Правила benchmark integrity

- Однакове обладнання, сайти, кількість вкладок, cache state.
- Кілька повторів; медіана та p95.
- Окремо shell / engine / GPU / utility процеси.
- Не сумувати shared memory повторно.
- Не вигадувати відсутні метрики; позначати “not measured”.
- Після кожної великої оптимізації — before/after.
- Якщо зміна погіршує стабільність або продуктивність — переглянути/відкотити.
