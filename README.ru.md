<div align="center">

<img src="assets/readme/banner.jpg" alt="yamato" width="100%">

# yamato

**Нативная оболочка рабочего стола для Wayland: niri и Hyprland, Rust и GTK 4.**<br>
Панель, боковые панели, меню приложений, уведомления, экраны блокировки и одиннадцать тем в одном бинарнике.

[![Rust](https://img.shields.io/badge/Rust-2024-b7410e?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![GTK 4](https://img.shields.io/badge/GTK-4.24-4a86cf?logo=gtk&logoColor=white)](https://gtk.org)
[![Wayland](https://img.shields.io/badge/Wayland-layer--shell-ffbc00?logo=wayland&logoColor=black)](https://wayland.freedesktop.org)
[![niri](https://img.shields.io/badge/niri-26.04+-d75f5f)](https://github.com/YaLTeR/niri)
[![Hyprland](https://img.shields.io/badge/Hyprland-Lua_config-58e1ff?logo=hyprland&logoColor=black)](https://hyprland.org)
[![License](https://img.shields.io/badge/license-GPL--3.0--or--later-3da639?logo=gnu&logoColor=white)](LICENSE)

[English](README.md) · **Русский**

</div>

<p align="center">
  <img src="assets/readme/hero.jpg" alt="Тема Miku: разделённая панель, часы и плеер на рабочем столе поверх живых обоев" width="100%">
</p>

## Содержание

- [Что это](#что-это)
- [Возможности](#возможности)
- [Темы](#темы)
- [Снимки экрана](#снимки-экрана)
- [Установка](#установка)
- [Первые шаги](#первые-шаги)
- [Настройка](#настройка)
- [Документация](#документация)
- [Благодарности](#благодарности)
- [Лицензия](#лицензия)

## Что это

yamato рисует всё, что находится вокруг окон: верхнюю панель, боковые панели,
меню приложений, уведомления, экранные индикаторы, меню сеанса, обои и экран
блокировки. Это одна программа на GTK 4, которая общается с композитором
напрямую (через сокет niri или Hyprland). В ней нет QML, JavaScript и
отдельного языка для описания виджетов.

**Тема** меняет всё сразу: цвета, шрифты, раскладку панели, анимацию, альбом
обоев, цвета терминала и лаунчера, рамки окон в композиторе и экран блокировки.
В комплекте одиннадцать тем. Своя тема — это папка с `meta.toml` и файлом CSS.

Интерфейс переведён на английский и русский.

## Возможности

| | |
|---|---|
| 🧭 **Панель в четырёх раскладках** | Обычная верхняя панель, панель из островков, разделённая панель из плавающих групп и вертикальная рейка. Раскладку выбирает тема, модули скрываются в настройках. |
| 🔎 **Меню приложений и поиск** | Приложения по категориям, открытые окна, калькулятор, конвертер валют, команды оболочки, история буфера, эмодзи и действия в одном поле (`Super+D`). |
| 🔔 **Уведомления** | Полноценный сервер уведомлений: всплывающие карточки с кнопками, история, режим «Не беспокоить». |
| 🎛 **Быстрые настройки** | Громкость и микрофон, яркость (подсветка и DDC/CI), ночной свет, запрет сна, таймер фокуса, Wi-Fi, Bluetooth и VPN. |
| 📅 **Календарь, задачи, погода** | Месяц с Google Календарём (по желанию), список задач (локальный или Todoist) и прогноз Open-Meteo с нарисованным небом. |
| 🎵 **Музыка** | Карточка любого плеера с MPRIS, плеер на рабочем столе и спектр `cava`, общий для всех виджетов. |
| 🖼 **Живые обои** | У каждой из 44 картинок в комплекте свой рисунок света, который следует за музыкой: неон, свечи, звёзды, фары. Тема может нести и листы с параллаксом или видеосцену. |
| 🎨 **Выбор темы** | Карусель с живым просмотром каждой темы на вашем рабочем столе. `Enter` применяет, `Esc` возвращает всё как было. |
| 🗂 **Галерея обоев** | Альбомы всех тем, свои папки, поиск, тёмный и светлый режим, случайные картинки с Konachan. |
| 🖥 **Системный монитор** | График нагрузки, процессор, видеокарта, память, температуры, диски и самые тяжёлые процессы. |
| 🎮 **Оверлей виджетов** | Запись экрана, микшер, прицел, заметки, FPS и графики нагрузки поверх игры (`Super+G`). |
| 📸 **Захват экрана** | Запись области и экрана со звуком и без, снимки, распознавание текста, Google Lens, распознавание музыки. |
| 🌐 **Сеть** | Wi-Fi, сведения о проводном подключении и смена DNS, профили WireGuard, NetworkManager и VLESS в одной панели VPN. |
| 🔒 **Экраны блокировки** | У каждой темы свой экран `hyprlock` с теми же часами, цветами и строками, которые печатаются на экране. |
| ⌨️ **Шпаргалка сочетаний** | Читает конфиг композитора и показывает то, что действительно назначено (`Super+/`). |
| ⚙️ **Окно настроек** | Основные ключи `config.toml` меняются и мышью (`Super+I`). |
| 🧩 **Управление из скриптов** | `yamato-msg` открывает панели, переключает темы и отдаёт состояние вашим скриптам и сочетаниям. |

Подробнее — в [docs/integrations.md](docs/integrations.md) (на английском):
что нужно каждой функции и что происходит, когда этого нет. Для запуска ничего
необязательного не требуется.

## Темы

Переключение: `Super+Alt+W` или `yamato-msg style <имя>`.

<table>
  <tr>
    <td align="center" width="33%"><img src="assets/readme/style-yuki.jpg" alt="Yuki"><br><b>雪 Yuki</b><br><sub>Зимняя ночь: ледяной синий и янтарь фонаря. Тема по умолчанию.</sub></td>
    <td align="center" width="33%"><img src="assets/readme/style-fuyu.jpg" alt="Fuyu"><br><b>冬 Fuyu</b><br><sub>Тёплая комната зимой: гирлянда, свеча, снег за окном.</sub></td>
    <td align="center" width="33%"><img src="assets/readme/style-miku.jpg" alt="Miku"><br><b>初音ミク Miku</b><br><sub>Бирюза и коралл, разделённая панель, часы и плеер на рабочем столе.</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="assets/readme/style-akane.jpg" alt="Akane"><br><b>茜 Akane</b><br><sub>Закатный красный на тёмной туши и вертикальная рейка.</sub></td>
    <td align="center"><img src="assets/readme/style-nagi.jpg" alt="Nagi"><br><b>凪 Nagi</b><br><sub>Сосновая тушь, нефритовая вода и киноварная печать.</sub></td>
    <td align="center"><img src="assets/readme/style-ii.jpg" alt="ii"><br><b>✦ ii</b><br><sub>Островки Material 3 по мотивам illogical-impulse.</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="assets/readme/style-kami.jpg" alt="Kami"><br><b>紙 Kami</b><br><sub>Чернила на бумаге и ASCII-пейзажи на листах с параллаксом.</sub></td>
    <td align="center"><img src="assets/readme/style-yoru.jpg" alt="Yoru"><br><b>夜 Yoru</b><br><sub>Мел на грифеле, ночной близнец Kami.</sub></td>
    <td align="center"><img src="assets/readme/style-sumi.jpg" alt="Sumi"><br><b>墨 Sumi</b><br><sub>Монохром: плоско и тихо. Самая маленькая тема.</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="assets/readme/style-dmc.jpg" alt="DMC"><br><b>魔 DMC</b><br><sub>Графит, кость и один багровый. Прямые углы и напор.</sub></td>
    <td align="center"><img src="assets/readme/style-shinigami.jpg" alt="Shinigami"><br><b>死神 Shinigami</b><br><sub>Чёрное стекло, белизна тетради и красное яблоко.</sub></td>
    <td align="center"><sub>Здесь будет ваша:<br><a href="docs/styles.md#make-your-own-style">как сделать свою тему</a></sub></td>
  </tr>
</table>

## Снимки экрана

<table>
  <tr>
    <td width="50%"><img src="assets/readme/panel-overview.jpg" alt="Меню приложений и поиск"><br><sub><b>Меню приложений и поиск</b></sub></td>
    <td width="50%"><img src="assets/readme/panel-styles.jpg" alt="Выбор темы"><br><sub><b>Выбор темы</b> с живым просмотром</sub></td>
  </tr>
  <tr>
    <td><img src="assets/readme/panel-agenda.jpg" alt="Календарь, задачи и погода"><br><sub><b>Календарь, задачи и погода</b></sub></td>
    <td><img src="assets/readme/panel-wallpaper.jpg" alt="Галерея обоев"><br><sub><b>Галерея обоев</b></sub></td>
  </tr>
  <tr>
    <td><img src="assets/readme/panel-notifications.jpg" alt="Уведомления"><br><sub><b>Уведомления</b></sub></td>
    <td><img src="assets/readme/panel-settings.jpg" alt="Настройки"><br><sub><b>Настройки</b></sub></td>
  </tr>
  <tr>
    <td><img src="assets/readme/panel-session.jpg" alt="Меню сеанса"><br><sub><b>Меню сеанса</b></sub></td>
    <td><img src="assets/readme/panel-keys.jpg" alt="Шпаргалка сочетаний"><br><sub><b>Шпаргалка сочетаний</b> из конфига композитора</sub></td>
  </tr>
</table>

### Живые обои

Картинка из альбома темы не стоит на месте: шелл рисует поверх неё свой свет, и он идёт за музыкой. Некоторые темы добавляют собственную сцену.

<table>
  <tr>
    <td width="50%"><img src="assets/readme/live-miku.webp" alt="Miku: обои Frequency движутся под музыку"><br><sub><b>Miku</b>: ветер в волосах, дыхание и спектр вдоль горизонта</sub></td>
    <td width="50%"><img src="assets/readme/live-dmc.webp" alt="DMC: волна света бежит по крыльям"><br><sub><b>DMC</b>: волна от центра к концам крыльев</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/readme/live-fuyu.webp" alt="Fuyu: гирлянда, снег и свеча"><br><sub><b>Fuyu</b>: гирлянда под панелью, снег, свеча и мягкие огни</sub></td>
    <td width="50%"><img src="assets/readme/live-kami.webp" alt="Kami: бумажные листы сдвигаются при смене рабочего стола"><br><sub><b>Kami</b>: бумажные листы сдвигаются при смене рабочего стола, задачи приколоты записками</sub></td>
  </tr>
</table>

<sub>Записано с выдуманным спектром; на рабочем столе свет идёт за тем, что играет.</sub>

### Экраны блокировки

<table>
  <tr>
    <td width="50%"><img src="assets/readme/lock-yuki.jpg" alt="Экран блокировки Yuki"><br><sub><b>Yuki</b>: часы, погода, плеер и строка, которая печатается сама</sub></td>
    <td width="50%"><img src="assets/readme/lock-shinigami.jpg" alt="Экран блокировки Shinigami"><br><sub><b>Shinigami</b>: тетрадь с правилами</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/readme/lock-dmc.jpg" alt="Экран блокировки DMC"><br><sub><b>DMC</b></sub></td>
    <td width="50%"><img src="assets/readme/lock-miku.jpg" alt="Экран блокировки Miku"><br><sub><b>Miku</b></sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/readme/lock-kami.jpg" alt="Экран блокировки Kami: Paperlock"><br><sub><b>Kami</b>: Paperlock, часы пишущей машинки, кот на строке пароля и ASCII-листы, которые меняются сами</sub></td>
    <td width="50%"><img src="assets/readme/lock-yoru.jpg" alt="Экран блокировки Yoru: тёмный Paperlock"><br><sub><b>Yoru</b>: тот же экран мелом по грифельной доске</sub></td>
  </tr>
</table>

Снимки сделаны с английским интерфейсом. Русский включается сам по локали
системы или строкой `language = "ru"` в настройках.

## Установка

yamato собирается из исходников. Нужен **niri 26.04 или новее** либо
**Hyprland с конфигом на Lua** (разработка шла на 0.57) и пользовательский
сеанс systemd.

### 1. Зависимости

В Arch Linux:

```sh
# для сборки и запуска
sudo pacman -S --needed rust gtk4 gtk4-layer-shell libpulse

# то, на что рассчитаны файлы сеанса и темы из комплекта
sudo pacman -S --needed awww hyprlock hypridle kitty fuzzel cava jq libnotify \
    wl-clipboard cliphist grim slurp playerctl \
    noto-fonts noto-fonts-cjk ttf-jetbrains-mono-nerd ttf-ibm-plex ttf-material-symbols-variable
```

В других дистрибутивах поставьте те же программы под их названиями. Самые
старые подходящие версии — GTK 4.24 и Rust 1.88. Всё остальное (запись экрана,
распознавание текста, помощники VPN, яркость по DDC и так далее) необязательно
и перечислено в [docs/dependencies.md](docs/dependencies.md) вместе с функцией,
которой оно нужно.

### 2. Сборка

```sh
git clone https://github.com/mansur54321/yamato.git
cd yamato
cargo build --release
```

### 3. Установка для своего пользователя

```sh
scripts/install.sh --dry-run   # показывает каждое действие и ничего не меняет
scripts/install.sh             # или --niri / --hyprland, чтобы выбрать явно
```

Установщик не просит прав root и не правит конфиг композитора. Он ставит
ссылки: бинарники и скрипты в `~/.local/bin`, темы в `~/.config/yamato/styles`,
юнит systemd и один файл для композитора с правилами и сочетаниями оболочки.
Всё, что он заменяет, сохраняется как `<файл>.bak-<дата>`, а
`scripts/install.sh --uninstall` убирает установленное. Поскольку это ссылки,
для обновления достаточно `git pull && cargo build --release`.

### 4. Подключение к композитору

**niri**: добавьте одну строку в `~/.config/niri/config.kdl` (если конфига нет,
установщик положит начальный):

```kdl
include "yamato.kdl"
```

**Hyprland**: добавьте одну строку в конец `~/.config/hypr/hyprland.lua`:

```lua
dofile(os.getenv("HOME") .. "/.config/hypr/yamato.lua")
```

Выйдите из сеанса и войдите снова. Оболочка запускается как пользовательская
служба systemd (`yamato.service` в niri, `yamato-hyprland.service` в Hyprland)
и поднимается заново, если упадёт. Что делает каждый установленный файл,
описано в [session/README.md](session/README.md).

## Первые шаги

| Клавиши | |
|---|---|
| `Super+D` | Меню приложений и поиск |
| `Super+Alt+W` | Выбор темы |
| `Ctrl+Super+T` | Галерея обоев |
| `Super+N` | Уведомления |
| `Super+O` | Календарь и задачи |
| `Super+M` | Плеер |
| `Super+B` | Системный монитор |
| `Super+G` | Оверлей виджетов |
| `Super+I` | Настройки |
| `Super+L` | Блокировка |
| `Ctrl+Alt+Delete` | Меню сеанса |
| `Super+/` | Все сочетания |

Полный список для обоих композиторов и способ его изменить —
в [docs/keybinds.md](docs/keybinds.md). Всё, что делает клавиша, доступно и из
терминала:

```sh
yamato-msg style miku          # сменить тему
yamato-msg toggle agenda       # открыть или закрыть панель
yamato-msg overview search ";" # открыть поиск по истории буфера
```

## Настройка

Настройки лежат в `~/.config/yamato/config.toml`. Файл необязателен,
перечитывается при изменении, и окно настроек пишет в него те же ключи.

```toml
[general]
language = "auto"      # "en", "ru" или "auto" — по локали системы

[weather]
lat = 52.52
lon = 13.405
name = "Berlin"

[bar]
desktop = true         # часы и плеер на рабочем столе
```

Все разделы и ключи: [docs/configuration.md](docs/configuration.md).

## Документация

Справочные документы написаны на английском.

| | |
|---|---|
| [docs/configuration.md](docs/configuration.md) | `config.toml`, файлы состояния и кэша, переменные окружения |
| [docs/keybinds.md](docs/keybinds.md) | Сочетания клавиш по умолчанию для niri и Hyprland |
| [docs/styles.md](docs/styles.md) | Как устроены темы и как написать свою |
| [docs/ipc.md](docs/ipc.md) | Все команды `yamato-msg` |
| [docs/integrations.md](docs/integrations.md) | Необязательные службы и программы: календарь, VPN, захват экрана, блокировка |
| [docs/dependencies.md](docs/dependencies.md) | Зависимости для сборки и работы, шрифты |
| [session/README.md](session/README.md) | Файлы, которые раскладывает установщик |

Для разработки есть стенд `scripts/nested.sh`: он запускает оболочку во
вложенном niri со своей шиной D-Bus и не трогает работающий рабочий стол.
`cargo test` выполняет модульные тесты, в том числе проверку, что у каждого
текста интерфейса есть перевод в `po/ru.po`.

## Благодарности

- **[illogical-impulse](https://github.com/end-4/dots-hyprland)**, автор end-4.
  Тема `ii`, панель из островков, обе боковые панели, обзор и оверлей повторяют
  его дизайн, а тема `ii` берёт его палитру Material, если он установлен.
  Значок-искра взят оттуда же.
- **[niri](https://github.com/YaLTeR/niri)** и
  **[Hyprland](https://github.com/hyprwm/Hyprland)** с `hyprlock`, `hypridle` и
  `hyprsunset`; **[awww](https://codeberg.org/LGFae/awww)** для обоев;
  **[cava](https://github.com/karlstav/cava)** для спектра;
  **[gtk4-layer-shell](https://github.com/wmww/gtk4-layer-shell)**.
- **Обои.** Иллюстрации из комплекта принадлежат их авторам. В файле `ART.md`
  каждой темы (например, [styles/yuki/ART.md](styles/yuki/ART.md)) перечислены
  все картинки с источниками. Если одна из них ваша и вы хотите другую подпись
  или удаление, откройте issue.
- **Шрифты и значки.** Material Symbols, Noto, JetBrains Mono, IBM Plex и
  другие семейства из [docs/dependencies.md](docs/dependencies.md#fonts);
  UnifrakturCook входит в комплект по лицензии SIL Open Font License.
- **Персонажи.** Hatsune Miku — © Crypton Future Media, INC.; Devil May Cry —
  © CAPCOM; DEATH NOTE — © Tsugumi Ohba, Takeshi Obata / Shueisha. Темы,
  названные в их честь, — фанатские работы. Проект не связан с этими компаниями
  и не одобрен ими.

## Лицензия

Код распространяется как свободное ПО по **GNU General Public License версии 3
или более поздней**; см. [LICENSE](LICENSE). На иллюстрации из комплекта она не
распространяется: они остаются собственностью своих авторов.
