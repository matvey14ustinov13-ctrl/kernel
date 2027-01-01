# Simple Kernel (Rust + C + asm)

Минималистичное учебное ядро для **x86_64**, написанное на Rust, C и ассемблере (NASM).
Поддерживает современную загрузку **UEFI/GPT/ESP** (собственный EFI-загрузчик
`uefi/loader.c`, GOP-фреймбуфер) и совместимую загрузку через Legacy BIOS
(INT 13h CHS). Переводит процессор в 64-битный Long Mode и запускает
интерактивный shell на языке **shlang** (отдельный проект
[`matvey14ustinov13-ctrl/shlang`](https://github.com/matvey14ustinov13-ctrl/shlang),
подключён как git-сабмодуль `shlang/`).

```
Simple kernel on Rust + C + asm
================================
Welcome!
Mode: long mode (amd64)
VGA buffer address: 0x00000000000B8000
[init] service manager started
[init] started 'heartbeat' (thread 1)
[init] started 'counter' (thread 2)
[init] started 'crasher' (thread 3)
shlang shell ready. Type 'help' or 'run hello.cmd'.

/home/user> print "Hello, ("name")"
Hello, World!
/home/user> run hello.cmd
Hello, World!
Hello from script
/home/user>
```

## Возможности

- Загрузка через **UEFI**: `BOOTX64.EFI` на ESP (GPT/FAT32), GOP, `ExitBootServices`, передача фреймбуфера через `boot_info` по `0x120000`
- Загрузка через **Legacy BIOS** (собственный boot sector, INT 13h CHS: AH=08h + AH=02h; работает с raw-диском/USB и El Torito ISO)
- Переход **Real Mode → Protected Mode → Long Mode (amd64)** в BIOS-пути; UEFI уже стартует в Long Mode
- Вывод: **GOP linear framebuffer** с встроенным CP866-шрифтом 8×16 в UEFI и **VGA text** (80x25, `0xB8000`) в Legacy-режиме
- Ввод с **PS/2 клавиатуры** (опрос портов `0x60`/`0x64`, scancode set 1, Shift/CapsLock, Backspace)
- **Встроенный init** — упрощённый аналог systemd: кооперативные потоки ядра,
  сервисы с политиками перезапуска (`no` / `on-failure` / `always`), лимит
  перезапусков, команды управления сервисами
- **Shell-язык shlang** (Rust, `no_std` + `alloc`): файлы в ramfs, переменные,
  интерполяция строк, условия, цепочки `;`, `&&`, `||`, конвейеры `| grep`,
  задержки `Nsec:`, повышение прав `root`, управление сервисами, скрипты `.cmd`
- **Bump-аллокатор** для `alloc` (куча 0x150000–0x188000, 224 КБ)
- Отладочные маркеры через порт `0xE9` (QEMU `isa-debugcon`)

## Shell-язык shlang

Спецификация — в отдельном репозитории
[`matvey14ustinov13-ctrl/shlang`](https://github.com/matvey14ustinov13-ctrl/shlang)
(там же desktop CLI, тесты и README с полным описанием языка).

Кратко о командах:

| Команда | Описание |
|---|---|
| `ls` / `dir [PATH]` | список файлов (каталоги с `/`) |
| `cd [PATH]` | перейти в каталог (`cd ..`, `cd /`, `cd /sys`) |
| `mkdir PATH` | создать каталог |
| `touch PATH` | создать пустой файл |
| `write PATH "TEXT"` | записать текст в файл |
| `cat [PATH]` | вывести файл (без `PATH` — копия stdin) |
| `del PATH` / `rm PATH` | удалить файл или пустой каталог |
| `run FILE.cmd` | выполнить скрипт `.cmd` |
| `let NAME = "VALUE"` | задать переменную |
| `print "Hi, ("NAME")"` | печать с интерполяцией (также `(NAME)` и `echo`) |
| `if A == B do CMD` | условие (`==`, `!=`, `=`); `if exists FILE do CMD` |
| `a ; b` / `a && b` / `a \|\| b` | цепочки команд |
| `a \| grep TEXT` | конвейер: вывод `a` фильтруется `grep` |
| `a 2sec: b` | выполнить `a`, пауза 2 сек, выполнить `b` |
| `root CMD` | выполнить одну команду с правами root |
| `svc list` | таблица сервисов init |
| `svc start\|stop\|restart NAME` | управление сервисами (нужен `root`) |
| `sysinf` / `stats` | версия ядра, куча, планировщик, сервисы |
| `version` / `clear` / `reboot` / `help` | системные команды |
| `hex NUM` | число в hex (`0xFF` или `255`) |

Стартовый каталог — `/home/user`. Также доступны `/sys` (файл `/sys/version`)
и `/home/user/hello.cmd` — демонстрационный скрипт. Начальная сессия — обычный
пользователь: запись разрешена только в `/home/user`, для остального,
`svc start|stop|restart` и `reboot` нужен `root`.

Примеры:

```
/home/user> let name = "World!"
/home/user> print "Hello, ("name")"
Hello, World!
/home/user> let status = "ok"
/home/user> if status == "ok" do echo "All good"
All good
/home/user> echo hello | grep ell
hello
/home/user> root svc stop counter
[init] stopping 'counter'...
[init] stopped 'counter'
/home/user> root svc start counter
[init] started 'counter' (thread 2)
```

### Встраивание shlang в ядро

Крейт `shlang` использует только `core` + `alloc`. В ядре он подключается как модуль:

```rust
#[path = "../shlang/src/lib.rs"]
mod shlang;

struct KernelHost;
impl shlang::Host for KernelHost {
    fn write(&mut self, text: &str) { /* VGA */ }
    fn service_list(&mut self) -> String { /* init::services_table() */ }
    fn service_ctl(&mut self, action: &str, name: &str) -> Result<String, String> {
        /* init::service_ctl() */
    }
    fn sysinfo(&mut self) -> String { /* версия, куча, sched/init */ }
    fn clear(&mut self) { /* очистка VGA */ }
    fn reboot(&mut self) -> bool { /* machine_reboot() */ }
    fn delay(&mut self, secs: u64) { /* кооперативный yield-цикл */ }
    fn version(&mut self) -> &'static str { "mateyka-kernel v0.4 (shlang 0.1)" }
}
```

`KernelHost` реализован в `src/kmain.rs`; для `alloc` добавлен глобальный
bump-аллокатор в `src/heap.rs`. `init.rs` отдаёт таблицу сервисов и управление
ими строками (`services_table()`, `service_ctl()`, `stats_string()`).

## Встроенный init

Мини-аналог systemd живёт прямо в ядре (`src/init.rs` + `src/sched.rs`):

- кооперативный планировщик потоков (round-robin, переключение через
  `thread_switch` в `src/entry.asm`; прерывания не используются, передача
  управления — только по `yield`, в том числе в ожидании клавиатуры);
- сервис = поток ядра + имя, описание, функция `fn() -> i64`, политика
  перезапуска (`no` / `on-failure` / `always`), лимит перезапусков и
  флаг автозапуска;
- политика перезапуска применяется к коду возврата сервиса, при
  исчерпании лимита сервис переходит в `failed`;
- кооперативная остановка через флаг `stop` (поток завершается на
  ближайшем `yield`).

Встроенные сервисы:

| Сервис | Политика | Лимит | Назначение |
|---|---|---|---|
| `heartbeat` | `always` | 100 | Пишет `[heartbeat] tick` в порт `0xE9` (debug.log) |
| `counter` | `always` | 100 | Фоновый счётчик (виден в `stats`) |
| `crasher` | `on-failure` | 3 | Через 1 000 000 yield возвращает код 1 — демонстрация перезапуска и перехода в `failed` |

Пример вывода:

```
/home/user> svc list
NAME        STATE     RESTARTS  POLICY      DESCRIPTION
heartbeat   active    0/100     always      periodic liveness message
counter     active    0/100     always      background counter (see stats)
crasher     failed    3/3       on-failure  demo failure with restart limit
/home/user> sysinf
mateyka-kernel v0.4 (x86_64, Rust + C + asm + shlang)
heap used / total:  22390 / 229376 bytes
scheduler switches: 323861134
counter value:      100011264
service threads:    2
service states:     heartbeat=active counter=active crasher=failed
```

## Требования

- **NASM** 2.15+ (ассемблер)
- **Clang / LLVM** (`clang`, `ld.lld`), версия 12+
- **Rust** (`rustc`, edition 2021) с таргетом `x86_64-unknown-none`
  (нужны `libcore`, `liballoc`, `libcompiler_builtins` из sysroot)
- **Git** (для сабмодуля `shlang`)
- **QEMU** 6.0+ (для запуска и отладки)

Для запуска: процессор x86_64 с Long Mode, минимум 16 МБ RAM.
Подробнее — в [HARDWARE.md](HARDWARE.md).

## Сборка

Клонирование с сабмодулем:

```bash
git clone --recursive https://github.com/matvey14ustinov13-ctrl/kernel.git
# если репозиторий уже склонирован без --recursive:
git submodule update --init --recursive
```

### Windows (PowerShell)

```powershell
powershell -ExecutionPolicy Bypass -File build.ps1
```

В `build.ps1` пути к инструментам заданы явно (см. переменные `$NASM`, `$CLANG`,
`$LDD`, `$RUSTC` в начале файла) — при необходимости поправьте их под свою систему.

### Linux / macOS

```bash
bash build.sh
```

Результат сборки:

- **`os.img`** (1 МБ) — Legacy BIOS-образ: загрузочный сектор в LBA 1,
  ядро начиная с LBA 2 (смещение 1024 байта), максимум 256 секторов (128 КБ).
  Загрузчик читает ядро через CHS (`INT 13h` AH=08h/02h), поэтому образ одинаково
  работает как raw-диск/USB и в El Torito-эмуляции.
- **`build/kernel.bin`** — плоский бинарник ядра для BIOS и UEFI.
- **`build/BOOTX64.EFI`** — UEFI-приложение/загрузчик для ESP.

Готовый GPT/ESP-образ для UEFI и гибридный ISO собирает проект
[`solOS`](https://github.com/matvey14ustinov13-ctrl/solOS).
Ядро собирается с `-C opt-level=z`, линкуется с `--gc-sections` и rlib-библиотеками
`core`, `alloc`, `compiler_builtins`; текущий размер — около 70 КБ.

## Запуск

Legacy BIOS:

```bash
qemu-system-x86_64 -drive format=raw,file=os.img
```

UEFI (OVMF; в проекте solOS есть `run.ps1 -Uefi` / `run.sh --uefi`):

```bash
qemu-system-x86_64 \
  -drive if=pflash,format=raw,readonly=on,file=OVMF_CODE.fd \
  -drive format=raw,file=solOS-uefi.img
```

### Отладка

```bash
qemu-system-x86_64 -drive format=raw,file=os.img -debugcon file:debug.log
```

Маркеры, выводимые в порт `0xE9` (файл `debug.log`), см. в [HARDWARE.md](HARDWARE.md).
При успешной загрузке в логе будет строка вида `BLDKE123456`.

## Структура проекта

```
src/
  boot.asm      — Legacy boot sector: CHS-чтение ядра (256 секторов),
                  переход в Protected/Long Mode, MBR-таблица разделов
  entry.asm     — 64-битная точка входа, вызов kmain, thread_switch/trampoline
  kernel.c      — аппаратный слой: GOP/VGA-консоль, шрифт CP866, PS/2, reboot
  font8x16.h    — растровый шрифт 8×16 CP866 для фреймбуфера
  bootinfo.h    — структура данных UEFI-загрузчик → ядро
  kmain.rs      — ядро на Rust: инициализация, KernelHost для shlang, shell
  heap.rs       — bump-аллокатор для alloc (0x150000–0x188000)
  sched.rs      — кооперативный планировщик потоков ядра
  init.rs       — встроенный init: менеджер сервисов и демо-сервисы
uefi/
  loader.c      — минимальный UEFI-загрузчик (GOP + SimpleFileSystem + ExitBootServices)
  efi.h         — минимальные определения UEFI
shlang/         — git-сабмодуль: язык shell-скриптов (Rust, core+alloc)
linker.ld       — размещение ядра по адресу 0x100000
build.ps1     — сборка под Windows
build.sh      — сборка под Linux/macOS
run.sh        — запуск в QEMU
HARDWARE.md   — аппаратные требования, карта памяти, маркеры отладки
```

## Карта памяти

| Адрес | Назначение |
|---|---|
| `0x00007C00` | Boot sector (Real Mode) |
| `0x00040000–0x00060000` | Временная область загрузки ядра (128 КБ, 256 секторов) |
| `0x00020000–0x00022000` | Таблицы страниц (PML4, PDPT, PD) |
| `0x00080000` | Стек Protected Mode на время загрузки (растёт вниз) |
| `0x000B8000` | VGA текстовый буфер (80x25; только Legacy-режим) |
| `0x00100000–0x00120000` | Ядро (до 128 КБ; текущий размер ~70 КБ) |
| `0x00120000–0x00121000` | `solos_boot_info` от UEFI-загрузчика (GOP-адрес, маски, размеры) |
| `0x00140000–0x00150000` | Стеки сервисных потоков (7 × 8 КБ) |
| `0x00150000–0x00188000` | Куча `alloc` (bump-аллокатор, 224 КБ) |
| `0x00190000` | Вершина стека главного потока (растёт вниз) |

В UEFI-режиме загрузчик дополнительно резервирует всю область
`0x100000–0x190000` через `AllocatePages`, чтобы фиксированные куча/стеки/ядро
не пересекались с данными прошивки.

## Ограничения

- UEFI-загрузчик пока не читает ACPI/USB HID: ввод остаётся через PS/2-эмуляцию
  (на QEMU и многих платах работает; на чистом UEFI без legacy USB-эмуляции
  потребуется USB HID-драйвер)
- Нет прерываний: клавиатура опрашивается, переключение потоков кооперативное
- Нет вытеснения по таймеру: сервис без `yield` невозможно остановить
- Init встроен в ядро (нет ring 3, ELF и системных вызовов)
- Файловая система shlang — ramfs в памяти (не сохраняется между перезагрузками);
  дискового драйвера и постоянной ФС нет
- Клавиатура PS/2 вводит ASCII (US scancode set 1); кириллица в строки shell
  с клавиатуры не вводится (в `.cmd`-файлах и desktop CLI — работает)
- `help` намеренно на ASCII-английском, чтобы корректно отображаться шрифтом VGA
- Нет управления питанием (APM/ACPI)
- Работа только с первыми ~1.5 МБ памяти

## Лицензия

GNU General Public License v3.0 — см. [LICENSE](LICENSE).
