/* ===================================================================
 *  kernel.c — простейший VGA text-mode драйвер (80x25, адрес 0xB8000)
 * =================================================================== */

#include <stdint.h>
#include <stddef.h>

#define VGA_WIDTH   80
#define VGA_HEIGHT  25
#define VGA_BUFFER  ((volatile uint16_t *)0xB8000)

#define ATTR_WHITE   0x0F   /* белый на чёрном */
#define ATTR_GREEN   0x0A
#define ATTR_RED     0x0C

static size_t vga_row = 0;
static size_t vga_col = 0;
static uint8_t vga_attr = ATTR_WHITE;

static inline uint8_t vga_entry_char(char c, uint8_t attr)
{
    return (uint8_t)((attr << 8) | (uint8_t)c);
}

/* инициализация: очистить экран, курсор в (0,0) */
void vga_init(void)
{
    for (size_t i = 0; i < VGA_WIDTH * VGA_HEIGHT; i++) {
        VGA_BUFFER[i] = vga_entry_char(' ', vga_attr);
    }
    vga_row = 0;
    vga_col = 0;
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
    /* Hardware cursor (упрощённо не трогаем) */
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
    __asm__ volatile ("outb %%al, %%dx" :: "a"(c), "d"((uint16_t)0xE9) : "memory");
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