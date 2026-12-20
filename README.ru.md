<p align="center">
  <img src="docs/media/ru/banner.png" alt="SteamInRust" width="100%">
</p>

<p align="center">
  <a href="#скачать"><b>Скачать</b></a> ·
  <a href="#скриншоты"><b>Скриншоты</b></a> ·
  <a href="#производительность"><b>Бенчмарки</b></a> ·
  <a href="#сборка-из-исходников"><b>Сборка</b></a> ·
  <a href="docs/parity.md"><b>Паритет</b></a> ·
  <a href="https://boosty.to/32tq"><b>Поддержать</b></a> ·
  <a href="README.md"><b>English</b></a>
</p>

<p align="center">
  <a href="https://github.com/madonchik123/SteamInRust/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/madonchik123/SteamInRust?style=flat-square&color=4F8CFF"></a>
  <a href="https://github.com/madonchik123/SteamInRust/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/madonchik123/SteamInRust/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <img alt="Platform" src="https://img.shields.io/badge/Windows%2010%2F11%20%C2%B7%20macOS%2011%2B-4F8CFF?style=flat-square">
  <img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-2FB36B?style=flat-square">
</p>

<p align="center">
  <img src="docs/media/ru/store.png" alt="Страница магазина в SteamInRust" width="100%">
</p>

# SteamInRust

Нативный неофициальный клиент Steam на Rust с интерфейсом на [egui](https://github.com/emilk/egui). Без Chromium и десятка процессов `steamwebhelper.exe` — один GPU-процесс, который общается с серверами Steam напрямую.

- **Один процесс, минимум памяти** — ~104 МБ в простое (v0.21.0) против ~1 ГБ у Steam, холодный запуск ~2,5 с.
- **Полный клиент** — Магазин, Библиотека, Загрузки, Steam Cloud, Друзья и чат, Группы, Инвентарь, Торговая площадка, Сообщество, Профили, Скриншоты, Трансляции и Поддержка.
- **Нативный оверлей Shift+Tab** — рисуется прямо внутри D3D11/D3D12-игр на Windows; отдельное окно на macOS и других рендерерах.
- **Режим Big Picture** — интерфейс для ТВ и геймпада: прокрутка правым стиком и мышью (click + drag), хоткеи с кнопкой Guide/Xbox, меню питания и скринсейвер.
- **Фарм часов** — накрутка времени в нескольких играх одновременно без их запуска, с таймером остановки и автопаузой при старте реальной игры.
- **Windows и macOS** — нативные универсальные сборки для macOS (Apple Silicon и Intel) с поддержкой Steam Play (CrossOver / Wine + DXVK).
- **Безопасный античит** — игры с VAC, EAC и BattlEye запускаются через официальный клиент Steam.
- **Темы и плагины** — свои скины ([docs/themes.md](docs/themes.md)) и плагины на Rhai в песочнице ([docs/plugin-api.md](docs/plugin-api.md)).
- **Отчёты об ошибках** — кнопка **Сообщить** в тостах ошибок, окне сбоя запуска и после падения собирает очищенные логи (включая `steamclient.log`) для создания issue на GitHub.
- **7 языков** — русский, английский, упрощённый китайский, испанский, бразильский португальский, немецкий и французский.

---

## Скачать

Бинарники доступны в [GitHub Releases](https://github.com/madonchik123/SteamInRust/releases/latest):

| Файл | Платформа |
| --- | --- |
| `SteamInRust-Setup-<version>.exe` | **Windows 10/11 (64-бит)** — установщик с автообновлениями |
| `SteamInRust-<version>-portable.zip` | **Windows 10/11 (64-бит)** — портативный архив |
| `SteamInRust-<version>-macos.dmg` | **macOS 11+ (Apple Silicon и Intel)** — универсальный бинарник, перетащите в Applications, автообновляется |
| `SHA256SUMS*.txt` | Контрольные суммы SHA-256 |

> **Неподписанные сборки:** в Windows SmartScreen нажмите **Подробнее → Выполнить в любом случае**. На macOS — **правый клик → Открыть → Открыть** (или разрешите в **Системные настройки → Конфиденциальность и безопасность → Всё равно открыть**).

---

## Скриншоты

<table>
  <tr>
    <td width="50%">
      <img src="docs/media/ru/library.png" alt="Библиотека">
      <p align="center"><sub><b>Библиотека</b> — недавние игры, коллекции, динамические фильтры</sub></p>
    </td>
    <td width="50%">
      <img src="docs/media/ru/community.png" alt="Сообщество">
      <p align="center"><sub><b>Сообщество</b> — лента друзей, скриншоты, обзоры</sub></p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/media/ru/profile.png" alt="Профили">
      <p align="center"><sub><b>Профили</b> — фоны, значки, витрины</sub></p>
    </td>
    <td width="50%">
      <img src="docs/media/ru/inventory.png" alt="Инвентарь">
      <p align="center"><sub><b>Инвентарь</b> — цены Торговой площадки и история</sub></p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/media/ru/startup-race.gif" alt="Сравнение запуска">
      <p align="center"><sub><b>Запуск</b> — SteamInRust и Steam рядом</sub></p>
    </td>
    <td width="50%">
      <img src="docs/media/ru/bigpicture.gif" alt="Big Picture">
      <p align="center"><sub><b>Big Picture</b> — режим для ТВ и геймпада</sub></p>
    </td>
  </tr>
</table>

<sub>Снято в режиме <code>--demo</code> в стандартной теме SteamInRust (по мотивам <a href="https://www.figma.com/community/file/1302616100790619521/steam-redesign">Steam Redesign</a> от Juxtopposed).</sub>

---

## Производительность

Замерено на Ryzen 5 5600, 16 ГБ ОЗУ, Windows 11 (медиана 3 запусков, оба клиента открывались на библиотеке):

| Метрика | Steam | SteamInRust | Разница |
| --- | ---: | ---: | ---: |
| Холодный запуск → первое окно | 6,3 с | **2,5 с** | **в 2,5× быстрее** |
| Холодный запуск → главное окно | 11,4 с | **2,4 с** | **в 4,8× быстрее** |
| Холодный запуск → библиотека | 19,1 с | **9,6 с** | **в 2× быстрее** |
| Память в простое (private bytes) | 1 016 МБ | **104 МБ** | **в 9,8× меньше** |
| CPU в простое | 7,7 % | **0,08–0,31 %** | **в 25–96× меньше** |
| Процессов | 8 | **1** | **на 7 меньше** |
| Размер программы | 1 084 МБ | **42,3 МБ** | **в 25× меньше** |
| Открыть магазин | 1,84 с | **0,81 с** | **в 2,3× быстрее** |
| Открыть страницу игры | 0,75 с | **0,03 с** | **в 25× быстрее** |
| Открыть Друзья и чат | 1,21 с | **0,05 с** | **в 24× быстрее** |

Подробная методика и история замеров: [docs/benchmarks.md](docs/benchmarks.md).

---

## Безопасность и приватность

- Данные входа хранятся в **Windows Credential Manager** / **macOS Keychain**.
- Подключение идёт напрямую к серверам Steam — без сторонних бэкендов и телеметрии.
- Отчёты об ошибках остаются локально, пока вы не нажмёте **Открыть issue на GitHub**; SteamID, токены и пути домашней папки удаляются автоматически.
- Игры с античитом (VAC, EAC, BattlEye) всегда запускаются через официальный клиент Steam.

---

## Сборка из исходников

Нужны Rust (stable), `cmake` (для кодека `opusic-sys`) и инструменты платформы (MinGW/MSVC на Windows, Xcode Command Line Tools на macOS).

```bash
git clone https://github.com/madonchik123/SteamInRust.git
cd SteamInRust

# Запуск без входа с демо-данными
cargo run -p steam-rs -- --demo

# Тесты
cargo test -p i18n
cargo test -p client --lib launch
cargo test -p steam-rs
```

---

## Документация

| Файл | Содержимое |
| --- | --- |
| [docs/parity.md](docs/parity.md) | Покрытие функций относительно официального Steam |
| [docs/steam-compatibility.md](docs/steam-compatibility.md) | `steamclient` DLL/dylib, античит, macOS Steam Play |
| [docs/benchmarks.md](docs/benchmarks.md) | Методика и история бенчмарков |
| [docs/plugin-api.md](docs/plugin-api.md) | Руководство по плагинам на Rhai |
| [docs/themes.md](docs/themes.md) | Формат пользовательских тем |
| [CHANGELOG.md](CHANGELOG.md) | История релизов |

---

## Поддержка

Если проект полезен, поддержать разработку можно на [Boosty](https://boosty.to/32tq).

## Лицензия

MIT — см. [LICENSE](LICENSE). SteamInRust — неофициальный проект с открытым исходным кодом, не связанный с Valve Corporation.
