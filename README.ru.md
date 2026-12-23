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
  <a href="https://github.com/IRodriguez13/Rusteam/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/IRodriguez13/Rusteam/ci.yml?branch=dev&style=flat-square&label=CI"></a>
  <img alt="Platform: Linux" src="https://img.shields.io/badge/platform-Linux-4F8CFF?style=flat-square">
  <img alt="License: GPL-2.0-or-later AND MIT" src="https://img.shields.io/badge/license-GPL--2.0--or--later%20AND%20MIT-2FB36B?style=flat-square">
</p>

<p align="center">
  <img src="docs/media/ru/store.png" alt="Страница магазина в SteamInRust" width="100%">
</p>

# SteamInRust

Нативный неофициальный клиент Steam на Rust с интерфейсом на [egui](https://github.com/emilk/egui). Без Chromium и десятка процессов `steamwebhelper` — один GPU-процесс, который общается с серверами Steam напрямую.

- **Для Linux** — этот форк развивает нативную поддержку Linux и производительность. Работа продолжается: [чего пока нет](#чего-пока-нет-в-linux).
- **Один процесс, минимум памяти** — ~130 МБ с открытым окном против ~1 ГБ у Steam в трее.
- **Полный клиент** — Магазин, Библиотека, Загрузки, Steam Cloud, Друзья и чат, Группы, Инвентарь, Торговая площадка, Сообщество, Профили, Скриншоты, Трансляции и Поддержка.
- **Режим Big Picture** — интерфейс для ТВ и геймпада: прокрутка правым стиком и мышью (click + drag), меню питания и скринсейвер.
- **Фарм часов** — накрутка времени в нескольких играх одновременно без их запуска, с таймером остановки и автопаузой при старте реальной игры.
- **Безопасный античит** — игры с VAC, EAC и BattlEye запускаются через официальный клиент Steam.
- **Темы и плагины** — свои скины ([docs/themes.md](docs/themes.md)) и плагины на Rhai в песочнице ([docs/plugin-api.md](docs/plugin-api.md)).
- **Отчёты об ошибках** — кнопка **Сообщить** в тостах ошибок, окне сбоя запуска и после падения собирает очищенные логи (включая `steamclient.log`) для создания issue на GitHub.
- **7 языков** — русский, английский, упрощённый китайский, испанский, бразильский португальский, немецкий и французский.

---

## Скачать

Пакета для Linux пока нет: [соберите из исходников](#сборка-из-исходников), это одна команда. Планируются AppImage и Flatpak.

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
    <td colspan="2">
      <img src="docs/media/en/bigpicture.gif" alt="Big Picture">
      <p align="center"><sub><b>Big Picture</b> — режим для ТВ и геймпада</sub></p>
    </td>
  </tr>
</table>

<sub>Снято в режиме <code>--demo</code> в стандартной теме SteamInRust (по мотивам <a href="https://www.figma.com/community/file/1302616100790619521/steam-redesign">Steam Redesign</a> от Juxtopposed).</sub>

---

## Производительность

Замерено на Linux Mint 22.3 (X11), Ryzen 5 5600G со встроенной графикой. По одному запуску, так что это примерные величины:

| | Память (PSS + swap) | CPU в простое (одно ядро) | Процессов |
| --- | ---: | ---: | ---: |
| Steam, в трее | 1032–1064 МБ | 0,60–1,28 % | 12 |
| **SteamInRust**, библиотека из 10 игр | **129 МБ** | **0,10 %** | **1** |
| **SteamInRust**, библиотека из 2010 игр | **166 МБ** | **0,1 %** | **1** |

Условия не равны: в Steam был выполнен вход, и он работал уже несколько часов, а SteamInRust только что запустился с демо-данными.

Что для этого сделано:

- **Память** — настройка системного аллокатора снизила собственную память в библиотеке с 72 до 55 МБ.
- **Изображения** — масштабирование через SIMD: 29 картинок Steam за 42 мс вместо 114.

Повторить замер: `make measure`. Подробная методика и история: [docs/benchmarks.md](docs/benchmarks.md).

---

## Безопасность и приватность

- Данные входа хранятся в связке ключей рабочего стола (**Secret Service**: GNOME Keyring, KWallet).
- Подключение идёт напрямую к серверам Steam — без сторонних бэкендов и телеметрии.
- Отчёты об ошибках остаются локально, пока вы не нажмёте **Открыть issue на GitHub**; SteamID, токены и пути домашней папки удаляются автоматически.
- Игры с античитом (VAC, EAC, BattlEye) всегда запускаются через официальный клиент Steam.

---

## Сборка из исходников

Нужны Rust 1.95 или новее (`rustup update stable`), компилятор C, `cmake` и несколько системных библиотек. В Debian, Ubuntu и Mint:

```bash
sudo apt install build-essential pkg-config cmake libudev-dev libssl-dev libdbus-1-dev
```

```bash
git clone -b dev https://github.com/IRodriguez13/Rusteam.git
cd Rusteam

make demo      # попробовать с демо-данными, без входа
make run       # запустить со своим аккаунтом
make release   # оптимизированная сборка: target/release/steam-rs
```

| Команда | Через cargo | Что делает |
| --- | --- | --- |
| `make build` | `cargo +stable build --locked --workspace` | Собрать всё (debug) |
| `make release` | `cargo +stable build --locked --release -p steam-rs` | Собрать приложение с оптимизацией |
| `make run` | `cargo +stable run --locked -p steam-rs` | Запустить со своим аккаунтом |
| `make demo` | `cargo +stable run --locked -p steam-rs -- --demo --separate --no-local` | Запустить с демо-данными |
| `make test` | `cargo +stable test --locked --workspace --no-fail-fast` | Все тесты |
| `make check` | `cargo +stable check --locked --workspace --all-targets` | Проверить на ошибки без сборки |
| `make buttons PAGE=store:cart` | — | Нажать всё на странице и показать, что не реагирует |
| `make measure` | — | Память и CPU в простое, малая и большая библиотека |

`make` без аргументов покажет все команды, а `ARGS` передаёт параметры: `make demo ARGS="--lang=ru"`.

### Чего пока нет в Linux

- **Игры** — нативные игры и Proton ещё не готовы: пока играйте через официальный клиент Steam.
- **Звук и видео** — трейлеры и трансляции не воспроизводятся, в голосовом чате нет звука.
- **Wayland** — поддержка собрана, но не проверена; проверяется X11.

Подробный план: [docs/plan-linux.md](docs/plan-linux.md) (на испанском).

---

## Документация

| Файл | Содержимое |
| --- | --- |
| [docs/parity.md](docs/parity.md) | Покрытие функций относительно официального Steam |
| [docs/steam-compatibility.md](docs/steam-compatibility.md) | Библиотека `steamclient` и античит |
| [docs/plan-linux.md](docs/plan-linux.md) | План работ для Linux: что сделано и что дальше (на испанском) |
| [docs/steam-boundary.md](docs/steam-boundary.md) | Чего приложение никогда не делает с серверами и платежами Steam |
| [docs/benchmarks.md](docs/benchmarks.md) | Методика и история бенчмарков |
| [docs/plugin-api.md](docs/plugin-api.md) | Руководство по плагинам на Rhai |
| [docs/themes.md](docs/themes.md) | Формат пользовательских тем |
| [CHANGELOG.md](CHANGELOG.md) | История релизов |

---

## Поддержка

Это форк [madonchik123/SteamInRust](https://github.com/madonchik123/SteamInRust). Поддержать его автора можно на [Boosty](https://boosty.to/32tq).

## Лицензия

`GPL-2.0-or-later AND MIT`:

- Код этого форка — под [GPL версии 2 или новее](LICENSE).
- Код исходного проекта и его участников остаётся под [лицензией MIT](LICENSE-MIT).
- `crates/steamclient`, `crates/vdf` и `crates/sonypad` — только `MIT`, потому что их загружают игры.

Собранное приложение включает библиотеки под Apache-2.0, поэтому целиком оно распространяется по GPL версии 3.

SteamInRust — неофициальный проект с открытым исходным кодом, не связанный с Valve Corporation.
