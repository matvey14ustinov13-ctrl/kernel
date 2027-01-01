/* ===================================================================
 *  kernel.c — тонкий C-слой для Rust-ядра:
 *    - VGA text-mode драйвер (80x25, адрес 0xB8000)
 *    - PS/2 клавиатура (сканкод set 1, опрос через порты 0x60/0x64)
 *    - порты ввода-вывода и сброс машины
 *  Вся логика ядра (shell и команды) — в Rust (kmain.rs).
 * =================================================================== */

#include <stdint.h>
#include <stddef.h>

#include "bootinfo.h"
#include "font8x16.h"

#define VGA_WIDTH   80
#define VGA_HEIGHT  25
#define VGA_BUFFER  ((volatile uint16_t *)0xB8000)

#define FONT_W      8
#define FONT_H      16

#define ATTR_WHITE   0x0F   /* белый на чёрном */
#define ATTR_GREEN   0x0A
#define ATTR_RED     0x0C

#define KBD_DATA_PORT   0x60
#define KBD_STATUS_PORT 0x64

static size_t vga_row = 0;
static size_t vga_col = 0;
static uint8_t vga_attr = ATTR_WHITE;

/* ---------- линейный фреймбуфер (UEFI GOP) ---------- */

static volatile uint32_t *fb_addr = 0;
static uint32_t fb_width = 0;
static uint32_t fb_height = 0;
static uint32_t fb_pitch = 0;      /* пикселей на строку */
static uint32_t fb_red_mask = 0;
static uint32_t fb_green_mask = 0;
static uint32_t fb_blue_mask = 0;
static int fb_active = 0;

static size_t term_cols = VGA_WIDTH;
static size_t term_rows = VGA_HEIGHT;

static uint32_t fb_color(uint8_t vga_index)
{
    /* Стандартная палитра VGA (RGB). */
    static const uint32_t palette[16] = {
        0x000000, 0x0000AA, 0x00AA00, 0x00AAAA,
        0xAA0000, 0xAA00AA, 0xAA5500, 0xAAAAAA,
        0x555555, 0x5555FF, 0x55FF55, 0x55FFFF,
        0xFF5555, 0xFF55FF, 0xFFFF55, 0xFFFFFF
    };
    uint32_t c = palette[vga_index & 0x0F];
    uint32_t r = (c >> 16) & 0xFF;
    uint32_t g = (c >> 8) & 0xFF;
    uint32_t b = c & 0xFF;

    /* GOP может быть RGBX или BGRX; маски из boot_info расставляют каналы. */
    uint32_t shift_r = 0, shift_g = 0, shift_b = 0;
    uint32_t m;
    m = fb_red_mask;   while (m && !(m & 1)) { shift_r++; m >>= 1; }
    m = fb_green_mask; while (m && !(m & 1)) { shift_g++; m >>= 1; }
    m = fb_blue_mask;  while (m && !(m & 1)) { shift_b++; m >>= 1; }

    return ((r << shift_r) & fb_red_mask) |
           ((g << shift_g) & fb_green_mask) |
           ((b << shift_b) & fb_blue_mask);
}

static void fb_put_pixel(size_t x, size_t y, uint32_t color)
{
    if (x >= fb_width || y >= fb_height) return;
    fb_addr[y * fb_pitch + x] = color;
}

static void fb_fill_rect(size_t x, size_t y, size_t w, size_t h, uint32_t color)
{
    for (size_t yy = 0; yy < h; yy++) {
        if (y + yy >= fb_height) break;
        for (size_t xx = 0; xx < w; xx++) {
            if (x + xx >= fb_width) break;
            fb_addr[(y + yy) * fb_pitch + (x + xx)] = color;
        }
    }
}

static void fb_clear(uint8_t attr)
{
    uint32_t bg = fb_color((attr >> 4) & 0x0F);
    for (uint32_t y = 0; y < fb_height; y++) {
        for (uint32_t x = 0; x < fb_width; x++) {
            fb_addr[y * fb_pitch + x] = bg;
        }
    }
}

static void fb_draw_char(unsigned char ch, size_t col, size_t row, uint8_t attr)
{
    uint32_t fg = fb_color(attr & 0x0F);
    uint32_t bg = fb_color((attr >> 4) & 0x0F);
    size_t px = col * FONT_W;
    size_t py = row * FONT_H;
    const unsigned char *glyph = font8x16[ch];

    for (int gy = 0; gy < FONT_H; gy++) {
        unsigned char bits = glyph[gy];
        for (int gx = 0; gx < FONT_W; gx++) {
            uint32_t color = (bits & (0x80 >> gx)) ? fg : bg;
            fb_put_pixel(px + gx, py + gy, color);
        }
    }
}

static void fb_scroll(void)
{
    /* Сдвигаем весь текстовый регион вверх на FONT_H пикселей. */
    size_t text_h = term_rows * FONT_H;
    size_t text_w = term_cols * FONT_W;
    for (size_t y = FONT_H; y < text_h; y++) {
        for (size_t x = 0; x < text_w; x++) {
            fb_addr[(y - FONT_H) * fb_pitch + x] =
                fb_addr[y * fb_pitch + x];
        }
    }
    fb_fill_rect(0, (term_rows - 1) * FONT_H,
                 term_cols * FONT_W, FONT_H,
                 fb_color((vga_attr >> 4) & 0x0F));
}

static void fb_draw_cursor(int visible)
{
    size_t x = vga_col * FONT_W;
    size_t y = vga_row * FONT_H + FONT_H - 2;
    uint32_t color = fb_color(vga_attr & 0x0F);
    if (visible) {
        fb_fill_rect(x, y, FONT_W, 2, color);
    } else {
        fb_fill_rect(x, y, FONT_W, 2,
                     fb_color((vga_attr >> 4) & 0x0F));
    }
}

static int fb_try_init(void)
{
    const struct solos_boot_info *bi =
        (const struct solos_boot_info *)SOLOS_BOOTINFO_ADDR;

    if (bi->magic != SOLOS_BOOTINFO_MAGIC ||
        bi->version != SOLOS_BOOTINFO_VER ||
        bi->fb_base == 0 || bi->fb_width == 0 || bi->fb_height == 0) {
        return 0;
    }

    fb_addr = (volatile uint32_t *)(uintptr_t)bi->fb_base;
    fb_width = bi->fb_width;
    fb_height = bi->fb_height;
    fb_pitch = bi->fb_pitch ? bi->fb_pitch : bi->fb_width;
    fb_red_mask = bi->red_mask;
    fb_green_mask = bi->green_mask;
    fb_blue_mask = bi->blue_mask;

    /* На случай, если загрузчик не заполнил маски (RGBX по умолчанию). */
    if (fb_red_mask == 0 && fb_green_mask == 0 && fb_blue_mask == 0) {
        fb_red_mask = 0x00FF0000;
        fb_green_mask = 0x0000FF00;
        fb_blue_mask = 0x000000FF;
    }

    term_cols = fb_width / FONT_W;
    term_rows = fb_height / FONT_H;
    if (term_cols < 40 || term_rows < 12) return 0;

    fb_active = 1;
    return 1;
}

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
    if (fb_active) return; /* в GOP-режиме курсор рисуется в фреймбуфере */
    uint16_t pos = (uint16_t)(vga_row * term_cols + vga_col);
    outb(0x3D4, 0x0F);
    outb(0x3D5, (uint8_t)(pos & 0xFF));
    outb(0x3D4, 0x0E);
    outb(0x3D5, (uint8_t)((pos >> 8) & 0xFF));
}

/* инициализация: очистить экран, курсор в (0,0) */
void vga_init(void)
{
    vga_row = 0;
    vga_col = 0;

    if (fb_try_init()) {
        fb_clear(vga_attr);
        fb_draw_cursor(1);
        return;
    }

    term_cols = VGA_WIDTH;
    term_rows = VGA_HEIGHT;
    for (size_t i = 0; i < VGA_WIDTH * VGA_HEIGHT; i++) {
        VGA_BUFFER[i] = vga_entry_char(' ', vga_attr);
    }
    vga_update_hw_cursor();
}

/* прокрутка экрана вверх на одну строку */
static void vga_scroll(void)
{
    if (fb_active) {
        fb_scroll();
        vga_row = term_rows - 1;
        vga_col = 0;
        return;
    }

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
    if (vga_col >= term_cols) {
        vga_col = 0;
        vga_row++;
    }
    if (vga_row >= term_rows) {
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
    if (fb_active) fb_draw_cursor(0);

    if (c == '\n') {
        vga_col = 0;
        vga_row++;
        vga_update_cursor();
        if (fb_active) fb_draw_cursor(1);
        return;
    }
    if (c == '\r') {
        vga_col = 0;
        vga_update_hw_cursor();
        if (fb_active) fb_draw_cursor(1);
        return;
    }
    if (c == '\b') {
        /* backspace: стереть предыдущий символ */
        if (vga_col > 0) {
            vga_col--;
            if (fb_active) {
                fb_draw_char(' ', vga_col, vga_row, vga_attr);
            } else {
                VGA_BUFFER[vga_row * term_cols + vga_col] =
                    vga_entry_char(' ', vga_attr);
            }
            vga_update_hw_cursor();
        }
        if (fb_active) fb_draw_cursor(1);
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

    unsigned char uc = (unsigned char)c;
    if (fb_active) {
        fb_draw_char(uc, vga_col, vga_row, vga_attr);
    } else {
        VGA_BUFFER[vga_row * term_cols + vga_col] = vga_entry_char(c, vga_attr);
    }
    vga_col++;
    vga_update_cursor();
    if (fb_active) fb_draw_cursor(1);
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
