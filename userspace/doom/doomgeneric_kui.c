/*
 * kui platform layer for doomgeneric.
 * Copyright (C) 2026 kui contributors
 *
 * This program is free software; you can redistribute it and/or modify it
 * under the terms of the GNU General Public License as published by the
 * Free Software Foundation; either version 2 of the License, or (at your
 * option) any later version.
 */
#include "doomgeneric.h"
#include "doomkeys.h"
#include "kui.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define IWAD_PATH "/usr/share/doom/doom1.wad"

static int mouse_dx;
static int mouse_dy;
static int mouse_buttons;
static int reported_buttons = -1;
static int pointer_x = -1;
static int pointer_y = -1;
static unsigned frames_presented;
static uint32_t first_frame_ms;

static const unsigned char scan_to_doom[128] = {
    [0x01] = KEY_ESCAPE,
    [0x02] = '1', [0x03] = '2', [0x04] = '3', [0x05] = '4',
    [0x06] = '5', [0x07] = '6', [0x08] = '7', [0x09] = '8',
    [0x0a] = '9', [0x0b] = '0', [0x0c] = '-', [0x0d] = '=',
    [0x0e] = KEY_BACKSPACE,
    [0x0f] = KEY_TAB,
    [0x10] = 'q', [0x11] = 'w', [0x12] = 'e', [0x13] = 'r',
    [0x14] = 't', [0x15] = 'y', [0x16] = 'u', [0x17] = 'i',
    [0x18] = 'o', [0x19] = 'p', [0x1a] = '[', [0x1b] = ']',
    [0x1c] = KEY_ENTER,
    [0x1d] = KEY_FIRE,
    [0x1e] = 'a', [0x1f] = 's', [0x20] = 'd', [0x21] = 'f',
    [0x22] = 'g', [0x23] = 'h', [0x24] = 'j', [0x25] = 'k',
    [0x26] = 'l', [0x27] = ';', [0x28] = '\'', [0x29] = '`',
    [0x2a] = KEY_RSHIFT,
    [0x2b] = '\\',
    [0x2c] = 'z', [0x2d] = 'x', [0x2e] = 'c', [0x2f] = 'v',
    [0x30] = 'b', [0x31] = 'n', [0x32] = 'm', [0x33] = KEY_STRAFE_L,
    [0x34] = KEY_STRAFE_R, [0x35] = '/',
    [0x36] = KEY_RSHIFT,
    [0x37] = KEYP_MULTIPLY,
    [0x38] = KEY_RALT,
    [0x39] = KEY_USE,
    [0x3a] = KEY_CAPSLOCK,
    [0x3b] = KEY_F1, [0x3c] = KEY_F2, [0x3d] = KEY_F3,
    [0x3e] = KEY_F4, [0x3f] = KEY_F5, [0x40] = KEY_F6,
    [0x41] = KEY_F7, [0x42] = KEY_F8, [0x43] = KEY_F9,
    [0x44] = KEY_F10,
    [0x45] = KEY_NUMLOCK,
    [0x46] = KEY_SCRLCK,
    [0x47] = KEY_HOME,
    [0x48] = KEY_UPARROW,
    [0x49] = KEY_PGUP,
    [0x4a] = KEYP_MINUS,
    [0x4b] = KEY_LEFTARROW,
    [0x4c] = KEYP_5,
    [0x4d] = KEY_RIGHTARROW,
    [0x4e] = KEYP_PLUS,
    [0x4f] = KEY_END,
    [0x50] = KEY_DOWNARROW,
    [0x51] = KEY_PGDN,
    [0x52] = KEY_INS,
    [0x53] = KEY_DEL,
    [0x57] = KEY_F11,
    [0x58] = KEY_F12,
};

static unsigned char convert_key(uint32_t raw)
{
    unsigned scan = raw & 0xff;
    if ((raw & KUI_RAW_EXTENDED) != 0) {
        switch (scan) {
        case 0x1c: return KEY_ENTER;
        case 0x1d: return KEY_FIRE;
        case 0x38: return KEY_RALT;
        case 0x47: return KEY_HOME;
        case 0x48: return KEY_UPARROW;
        case 0x49: return KEY_PGUP;
        case 0x4b: return KEY_LEFTARROW;
        case 0x4d: return KEY_RIGHTARROW;
        case 0x4f: return KEY_END;
        case 0x50: return KEY_DOWNARROW;
        case 0x51: return KEY_PGDN;
        case 0x52: return KEY_INS;
        case 0x53: return KEY_DEL;
        default: return 0;
        }
    }
    return scan < sizeof(scan_to_doom) ? scan_to_doom[scan] : 0;
}

static int poll_input(kui_window_raw_input *input)
{
    if (kui_poll_window_raw(0, input) < 0)
        return 0;
    if (input->x >= 0 && input->y >= 0) {
        if (pointer_x >= 0 && pointer_y >= 0) {
            /* Hits are in game pixels. Match the initial 2x client scale. */
            mouse_dx += 2 * (input->x - pointer_x);
            mouse_dy += 2 * (input->y - pointer_y);
        }
        pointer_x = input->x;
        pointer_y = input->y;
    } else {
        pointer_x = pointer_y = -1;
    }
    mouse_buttons = input->buttons & 7;
    return input->raw_key != 0;
}

void DG_Init(void)
{
    memset(DG_ScreenBuffer, 0, DOOMGENERIC_RESX * DOOMGENERIC_RESY * 4);
}

void DG_DrawFrame(void)
{
    uint32_t now = DG_GetTicksMs();
    if (frames_presented == 0)
        first_frame_ms = now;
    if (kui_window(0, (const uint32_t *)DG_ScreenBuffer,
                   DOOMGENERIC_RESX, DOOMGENERIC_RESY) < 0) {
        perror("doom: present");
        exit(1);
    }
    frames_presented++;
}

static void report_frame_rate(void)
{
    uint32_t elapsed = DG_GetTicksMs() - first_frame_ms;
    unsigned int fps10;
    if (frames_presented < 2 || elapsed == 0)
        return;
    fps10 = (unsigned int)((uint64_t)frames_presented * 10000u / elapsed);
    printf("doom: %u frames, %lu ms\n", frames_presented,
           (unsigned long)elapsed);
    printf("doom: %u.%u fps\n", fps10 / 10, fps10 % 10);
}

void DG_SleepMs(uint32_t ms)
{
    usleep((useconds_t)ms * 1000u);
}

uint32_t DG_GetTicksMs(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint32_t)ts.tv_sec * 1000u + (uint32_t)ts.tv_nsec / 1000000u;
}

int DG_GetKey(int *pressed, unsigned char *doom_key)
{
    kui_window_raw_input input;
    while (poll_input(&input)) {
        *doom_key = convert_key(input.raw_key);
        if (*doom_key) {
            *pressed = (input.raw_key & KUI_RAW_PRESSED) != 0;
            return 1;
        }
    }
    return 0;
}

int DG_GetMouse(int *buttons, int *xrel, int *yrel)
{
    if (mouse_dx == 0 && mouse_dy == 0 && mouse_buttons == reported_buttons)
        return 0;
    *buttons = mouse_buttons;
    *xrel = mouse_dx;
    *yrel = mouse_dy;
    mouse_dx = 0;
    mouse_dy = 0;
    reported_buttons = mouse_buttons;
    return 1;
}

void DG_SetWindowTitle(const char *title)
{
    (void)title;
}

int main(int argc, char **argv)
{
    char *args[32];
    int out = 0;

    atexit(report_frame_rate);

    args[out++] = argc > 0 ? argv[0] : (char *)"doom";
    args[out++] = (char *)"-iwad";
    args[out++] = (char *)IWAD_PATH;
    for (int i = 1; i < argc && out + 1 < (int)(sizeof(args) / sizeof(args[0])); i++)
        args[out++] = argv[i];
    args[out] = NULL;

    doomgeneric_Create(out, args);
    for (;;) {
        doomgeneric_Tick();
    }
}
