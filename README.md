# Simple Kernel (Rust + C + asm)

Минималистичное учебное ядро для **x86_64**, написанное на Rust, C и ассемблере (NASM).
Загружается через Legacy BIOS (INT 13h LBA), переводит процессор в 64-битный Long Mode
и запускает интерактивный shell с вводом с PS/2 клавиатуры.

```
Simple kernel on Rust + C + asm
================================
Welcome!
Mode: long mode (amd64)
VGA buffer address: 0x00000000000B8000
Type 'help' for available commands.

> help
Available commands:
  help      - this help
  clear     - clear screen
  version   - kernel version
  echo TEXT - print TEXT
  hex NUM   - print NUM in hex (0x.. or decimal)
  reboot    - reboot machine
>
```

## Возможности

- Загрузка через **Legacy BIOS** (собственный boot sector, INT 13h AH=42h, LBA)
- Переход **Real Mode → Protected Mode → Long Mode (amd64)**
- Текстовый вывод через **VGA** (80x25, `0xB8000`) с аппаратным курсором
- Ввод с **PS/2 клавиатуры** (опрос портов `0x60`/`0x64`, scancode set 1, Shift/CapsLock, Backspace)
- Интерактивный **shell** на Rust
- **Встроенный init** — упрощённый аналог systemd: кооперативные потоки ядра,
  сервисы с политиками перезапуска (`no` / `on-failure` / `always`), лимит
  перезапусков, команды управления сервисами
- Отладочные маркеры через порт `0xE9` (QEMU `isa-debugcon`)
- Сборка без внешних зависимостей, кроме компиляторов: `no_std`, без аллокатора

## Shell-команды

| Команда    | Описание                                   |
|------------|---------------------------------------------|
| `help`     | Список доступных команд                    |
| `clear`    | Очистить экран                             |
| `version`  | Версия ядра                                |
| `echo TEXT`| Вывести `TEXT`                              |
| `hex NUM`  | Вывести число в hex (`0xFF` или `255`)     |
| `services` | Таблица сервисов init (то же, что `service list`) |
| `service start NAME`   | Запустить сервис                |
| `service stop NAME`    | Остановить сервис               |
| `service restart NAME` | Перезапустить сервис            |
| `stats`    | Статистика планировщика, счётчика и сервисов |
| `reboot`   | Перезагрузить машину                        |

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

| Сервис      | Политика    | Лимит | Назначение                                    |
|-------------|-------------|-------|-----------------------------------------------|
| `heartbeat` | `always`    | 100   | Пишет `[heartbeat] tick` в порт `0xE9` (debug.log) |
| `counter`   | `always`    | 100   | Фоновый счётчик (виден в `stats`)             |
| `crasher`   | `on-failure`| 3     | Через 1 000 000 yield возвращает код 1 — демонстрация перезапуска и перехода в `failed` |

Пример вывода:

```
> services
NAME        STATE     RESTARTS  POLICY      DESCRIPTION
heartbeat   active    0/100     always      periodic liveness message
counter     active    0/100     always      background counter (see stats)
crasher     failed    3/3       on-failure  demo failure with restart limit
> stats
scheduler switches: 92328821
counter value:      22692415
service threads:    2
service states:     heartbeat=active counter=active crasher=failed
```

## Требования

- **NASM** 2.15+ (ассемблер)
- **Clang / LLVM** (`clang`, `ld.lld`), версия 12+
- **Rust** (`rustc`, edition 2021) с таргетом `x86_64-unknown-none`
- **QEMU** 6.0+ (для запуска и отладки)

Для запуска: процессор x86_64 с Long Mode, минимум 16 МБ RAM.
Подробнее — в [HARDWARE.md](HARDWARE.md).

## Сборка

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

Результат сборки — образ **`os.img`** (1 МБ): загрузочный сектор в LBA 1,
ядро начиная с LBA 2 (смещение 1024 байта), максимум 64 сектора (32 КБ).

## Запуск

```bash
qemu-system-x86_64 -drive format=raw,file=os.img
```

или скриптом:

```bash
bash run.sh
```

### Отладка

```bash
qemu-system-x86_64 -drive format=raw,file=os.img -debugcon file:debug.log
```

Маркеры, выводимые в порт `0xE9` (файл `debug.log`), см. в [HARDWARE.md](HARDWARE.md).
При успешной загрузке в логе будет строка вида `BLDPMTG6CKE12345`.

## Структура проекта

```
src/
  boot.asm    — загрузочный сектор: LBA-чтение ядра, переход в Protected/Long Mode
  entry.asm   — 64-битная точка входа, вызов kmain, thread_switch/thread_trampoline
  kernel.c    — аппаратный слой: VGA, порты, PS/2 клавиатура, reboot
  kmain.rs    — ядро на Rust: инициализация, shell, команды
  sched.rs    — кооперативный планировщик потоков ядра
  init.rs     — встроенный init: менеджер сервисов и демо-сервисы
linker.ld     — размещение ядра по адресу 0x100000
build.ps1     — сборка под Windows
build.sh      — сборка под Linux/macOS
run.sh        — запуск в QEMU
HARDWARE.md   — аппаратные требования, карта памяти, маркеры отладки
```

## Карта памяти

| Адрес                  | Назначение                                  |
|------------------------|---------------------------------------------|
| `0x00007C00`           | Boot sector (Real Mode)                     |
| `0x00010000–0x00018000`| Временная область загрузки ядра (64 сектора)|
| `0x00020000–0x00022000`| Таблицы страниц (PML4, PDPT, PD)            |
| `0x000B8000`           | VGA текстовый буфер (80x25)                 |
| `0x00100000–0x00108000`| Ядро (до 32 КБ)                             |
| `0x00140000–0x00150000`| Стеки сервисных потоков (7 × 8 КБ)          |
| `0x00190000`           | Вершина стека главного потока (растёт вниз) |

## Ограничения

- Только Legacy BIOS, без UEFI
- Нет прерываний: клавиатура опрашивается, переключение потоков кооперативное
- Нет вытеснения по таймеру: сервис без `yield` невозможно остановить
- Init встроен в ядро (нет ring 3, ELF и системных вызовов)
- Нет файловой системы и управления питанием (APM/ACPI)
- Работа только с первыми ~1.5 МБ памяти

## Лицензия

GNU General Public License v3.0 — см. [LICENSE](LICENSE).
