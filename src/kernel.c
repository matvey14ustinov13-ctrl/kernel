/* ===================================================================
 *  kernel.c — тонкий C-слой для Rust-ядра:
 *    - VGA text-mode драйвер (80x25, адрес 0xB8000)
 *    - PS/2 клавиатура (сканкод set 1, опрос через порты 0x60/0x64)
 *    - порты ввода-вывода и сброс машины
 *  Вся логика ядра (shell и команды) — в Rust (kmain.rs).
 * =================================================================== */

#include <stdint.h>
#include <stddef.h>

#define VGA_WIDTH   80
#define VGA_HEIGHT  25
#define VGA_BUFFER  ((volatile uint16_t *)0xB8000)

#define ATTR_WHITE   0x0F   /* белый на чёрном */
#define ATTR_GREEN   0x0A
#define ATTR_RED     0x0C

#define KBD_DATA_PORT   0x60
#define KBD_STATUS_PORT 0x64

static size_t vga_row = 0;
static size_t vga_col = 0;
static uint8_t vga_attr = ATTR_WHITE;

/* ---------- порты ввода-вывода (тонкий слой над железом) ---------- */

static inline void outb(uint16_t port, uint8_t value)
{
    __asm__ volatile ("outb %%al, %%dx" :: "a"(value), "d"(port) : "memory");
}

static inline uint8_t inb(uint16_t port)
{
    uint8_t value;
    __asm__ volatile ("inb %%dx, %%al" : "=a"(value) : "d"(port) : "memory");
    return value;
}

/* ---------- VGA ---------- */

static inline uint16_t vga_entry_char(char c, uint8_t attr)
{
    return (uint16_t)(((uint16_t)attr << 8) | (uint8_t)c);
}

/* обновить аппаратный курсор VGA (порты 0x3D4/0x3D5) */
static void vga_update_hw_cursor(void)
{
    uint16_t pos = (uint16_t)(vga_row * VGA_WIDTH + vga_col);
    outb(0x3D4, 0x0F);
    outb(0x3D5, (uint8_t)(pos & 0xFF));
    outb(0x3D4, 0x0E);
    outb(0x3D5, (uint8_t)((pos >> 8) & 0xFF));
}

/* инициализация: очистить экран, курсор в (0,0) */
void vga_init(void)
{
    for (size_t i = 0; i < VGA_WIDTH * VGA_HEIGHT; i++) {
        VGA_BUFFER[i] = vga_entry_char(' ', vga_attr);
    }
    vga_row = 0;
    vga_col = 0;
    vga_update_hw_cursor();
}

/* прокрутка экрана вверх на одну строку */
static void vga_scroll(void)
{
    for (size_t row = 0; row < VGA_HEIGHT - 1; row++) {
        for (size_t col = 0; col < VGA_WIDTH; col++) {
            VGA_BUFFER[row * VGA_WIDTH + col] =
                VGA_BUFFER[(row + 1) * VGA_WIDTH + col];
        }
    }
    /* последняя строка — пробелы */
    for (size_t col = 0; col < VGA_WIDTH; col++) {
        VGA_BUFFER[(VGA_HEIGHT - 1) * VGA_WIDTH + col] =
            vga_entry_char(' ', vga_attr);
    }
    vga_row = VGA_HEIGHT - 1;
    vga_col = 0;
}

/* перенос курсора на новую строку при необходимости */
static void vga_update_cursor(void)
{
    if (vga_col >= VGA_WIDTH) {
        vga_col = 0;
        vga_row++;
    }
    if (vga_row >= VGA_HEIGHT) {
        vga_scroll();
    }
    vga_update_hw_cursor();
}

/* установить цвет текста */
void vga_set_color(uint8_t attr)
{
    vga_attr = attr;
}

/* напечатать один символ */
void vga_put_char(char c)
{
    if (c == '\n') {
        vga_col = 0;
        vga_row++;
        vga_update_cursor();
        return;
    }
    if (c == '\r') {
        vga_col = 0;
        vga_update_hw_cursor();
        return;
    }
    if (c == '\b') {
        /* backspace: стереть предыдущий символ */
        if (vga_col > 0) {
            vga_col--;
            VGA_BUFFER[vga_row * VGA_WIDTH + vga_col] =
                vga_entry_char(' ', vga_attr);
            vga_update_hw_cursor();
        }
        return;
    }
    if (c == '\t') {
        /* табуляция: до следующей позиции, кратной 4 */
        size_t next = (vga_col + 4) & ~(size_t)3;
        while (vga_col < next) {
            vga_put_char(' ');
        }
        return;
    }
    VGA_BUFFER[vga_row * VGA_WIDTH + vga_col] = vga_entry_char(c, vga_attr);
    vga_col++;
    vga_update_cursor();
}

/* напечатать строку (только печатаемые символы, \n поддерживается) */
void vga_puts(const char *s)
{
    while (*s) {
        vga_put_char(*s);
        s++;
    }
}

/* напечатать строку заданной длины (без NUL-терминатора) */
void vga_puts_len(const char *s, size_t len)
{
    for (size_t i = 0; i < len; i++) {
        vga_put_char(s[i]);
    }
}

/* отладочный вывод одного символа через порт 0xE9 (QEMU isa-debugcon) */
void dbg_char(char c)
{
    outb(0xE9, (uint8_t)c);
}

/* напечатать строку без перевода строки */
void vga_puts_no_nl(const char *s)
{
    while (*s) {
        vga_put_char(*s);
        s++;
    }
}

/* напечатать hex-число (для отладки) */
void vga_put_hex(uint64_t value)
{
    const char *digits = "0123456789ABCDEF";
    char buf[17];
    buf[16] = 0;
    for (int i = 15; i >= 0; i--) {
        buf[i] = digits[value & 0xF];
        value >>= 4;
    }
    vga_puts(buf);
}

/* ===================================================================
 *  PS/2 клавиатура: сканкод set 1 (make/break), опрос портов 0x60/0x64
 * =================================================================== */

/* таблица сканкод -> ASCII без Shift (индекс — make-код) */
static const char kbd_map_normal[128] = {
    0,   0,   '1', '2', '3', '4', '5', '6', '7', '8', '9', '0', '-', '=', '\b', '\t',
    'q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p', '[', ']', '\n', 0,  'a', 's',
    'd', 'f', 'g', 'h', 'j', 'k', 'l', ';', '\'', '`', 0,  '\\', 'z', 'x', 'c', 'v',
    'b', 'n', 'm', ',', '.', '/', 0,  '*', 0,  ' ', 0,  0,  0,  0,  0,  0,
    0,   0,   0,   0,   0,   0,   0,  '7', '8', '9', '-', '4', '5', '6', '+', '1',
    '2', '3', '0', '.', 0,   0,   0,  0,   0,   0,   0,   0,   0,   0,   0,  0,
    0,   0,   0,   0,   0,   0,   0,  0,   0,   0,   0,   0,   0,   0,   0,  0,
    0,   0,   0,   0,   0,   0,   0,  0,   0,   0,   0,   0,   0,   0,   0,  0
};

/* таблица сканкод -> ASCII с Shift */
static const char kbd_map_shift[128] = {
    0,   0,   '!', '@', '#', '$', '%', '^', '&', '*', '(', ')', '_', '+', '\b', '\t',
    'Q', 'W', 'E', 'R', 'T', 'Y', 'U', 'I', 'O', 'P', '{', '}', '\n', 0,  'A', 'S',
    'D', 'F', 'G', 'H', 'J', 'K', 'L', ':', '"', '~', 0,  '|', 'Z', 'X', 'C', 'V',
    'B', 'N', 'M', '<', '>', '?', 0,  '*', 0,  ' ', 0,  0,  0,  0,  0,  0,
    0,   0,   0,   0,   0,   0,   0,  '7', '8', '9', '-', '4', '5', '6', '+', '1',
    '2', '3', '0', '.', 0,   0,   0,  0,   0,   0,   0,   0,   0,   0,   0,  0,
    0,   0,   0,   0,   0,   0,   0,  0,   0,   0,   0,   0,   0,   0,   0,  0,
    0,   0,   0,   0,   0,   0,   0,  0,   0,   0,   0,   0,   0,   0,   0,  0
};

static int kbd_shift = 0;
static int kbd_caps = 0;
static int kbd_extended = 0;

/* кооперативный планировщик из Rust (sched.rs): передаём управление
 * сервисным потокам, пока ждём нажатия клавиши */
extern void sched_yield(void);

/* прочитать один сканкод (блокирующее ожидание) */
static uint8_t kbd_read_scancode(void)
{
    while ((inb(KBD_STATUS_PORT) & 0x01) == 0) {
        /* ждём байт в буфере контроллера, попутно даём работать сервисам */
        sched_yield();
    }
    return inb(KBD_DATA_PORT);
}

/* получить ASCII-символ нажатой клавиши (блокирующая функция) */
char kbd_get_char(void)
{
    for (;;) {
        uint8_t sc = kbd_read_scancode();

        /* префикс расширенных клавиш (стрелки, Home, End и т.п.) */
        if (sc == 0xE0) {
            kbd_extended = 1;
            continue;
        }
        if (kbd_extended) {
            kbd_extended = 0;
            continue; /* расширенные клавиши пока не обрабатываем */
        }

        if (sc & 0x80) {
            /* отпускание клавиши (break-код) */
            uint8_t make = sc & 0x7F;
            if (make == 0x2A || make == 0x36) {
                if (kbd_shift > 0) kbd_shift--;
            }
            continue;
        }

        /* служебные клавиши (make-код) */
        if (sc == 0x2A || sc == 0x36) { kbd_shift++; continue; }
        if (sc == 0x3A) { kbd_caps = !kbd_caps; continue; }
        if (sc == 0x1C) return '\n';
        if (sc == 0x0E) return '\b';
        if (sc == 0x0F) return '\t';

        char c = kbd_shift ? kbd_map_shift[sc] : kbd_map_normal[sc];
        if (c == 0) continue;

        if (kbd_caps) {
            if (c >= 'a' && c <= 'z') c = (char)(c - 'a' + 'A');
            else if (c >= 'A' && c <= 'Z') c = (char)(c - 'A' + 'a');
        }
        return c;
    }
}

/* программный сброс машины через контроллер клавиатуры (порт 0x64) */
void machine_reboot(void)
{
    outb(0x64, 0xFE);
    for (;;) {
        __asm__ volatile ("cli; hlt");
    }
}
