/*
 * kui streaming sound module for doomgeneric.
 * Copyright (C) 2026 kui contributors
 *
 * This program is free software; you can redistribute it and/or modify it
 * under the terms of the GNU General Public License as published by the
 * Free Software Foundation; either version 2 of the License, or (at your
 * option) any later version.
 *
 * Doom's sound effects are mixed in userspace from their original 8-bit
 * lumps into the 48 kHz stereo stream provided by syscall 0x4b08.  Music
 * is disabled because the kernel audio path is PCM-only and
 * this port does not include an OPL/MIDI synthesizer.
 */
#include "config.h"
#include "deh_str.h"
#include "doomtype.h"
#include "i_sound.h"
#include "kui.h"
#include "m_misc.h"
#include "w_wad.h"
#include "z_zone.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define NUM_CHANNELS 16
#define OUTPUT_RATE 48000
#define CHUNK_FRAMES 960                 /* 20 ms */
#define LEAD_FRAMES (4 * CHUNK_FRAMES)

typedef struct
{
    unsigned int length;
    unsigned int samplerate;
    unsigned char data[];
} kui_sample_t;

typedef struct
{
    kui_sample_t *sample;
    uint64_t position;
    uint64_t step;
    int volume;
    int separation;
    boolean active;
} kui_channel_t;

static boolean sound_initialized;
static boolean use_sfx_prefix;
static kui_channel_t channels[NUM_CHANNELS];
static int16_t output_pcm[CHUNK_FRAMES * 2];
static int32_t mix_buffer[CHUNK_FRAMES * 2];
/* These configuration variables are shared with the SDL sound module's
   interface.  The kui mixer uses its own fixed-point resampler instead. */
int use_libsamplerate = 0;
float libsamplerate_scale = 0.65f;

static void get_sfx_lump_name(sfxinfo_t *sfx, char *buf, size_t buf_len)
{
    if (sfx->link != NULL)
    {
        sfx = sfx->link;
    }
    if (use_sfx_prefix)
    {
        M_snprintf(buf, buf_len, "ds%s", DEH_String(sfx->name));
    }
    else
    {
        M_StringCopy(buf, DEH_String(sfx->name), buf_len);
    }
}

static boolean cache_sfx(sfxinfo_t *sfxinfo)
{
    byte *lump;
    kui_sample_t *sample;
    unsigned int lumplen;
    unsigned int length;
    unsigned int samplerate;
    int lumpnum;

    if (sfxinfo->driver_data != NULL)
    {
        return true;
    }

    lumpnum = sfxinfo->lumpnum;
    lump = W_CacheLumpNum(lumpnum, PU_STATIC);
    lumplen = W_LumpLength(lumpnum);
    if (lumplen < 8 || lump[0] != 3 || lump[1] != 0)
    {
        W_ReleaseLumpNum(lumpnum);
        return false;
    }

    samplerate = (unsigned int)lump[2] | (unsigned int)lump[3] << 8;
    length = (unsigned int)lump[4] |
             (unsigned int)lump[5] << 8 |
             (unsigned int)lump[6] << 16 |
             (unsigned int)lump[7] << 24;
    if (samplerate < 4000 || samplerate > OUTPUT_RATE ||
        length > lumplen - 8 || length <= 48)
    {
        W_ReleaseLumpNum(lumpnum);
        return false;
    }

    /* DMX did not use the first or last sixteen bytes of the sample data.
       The lump pointer still includes its eight-byte header here. */
    lump += 8 + 16;
    length -= 32;
    sample = malloc(sizeof(*sample) + length);
    if (sample == NULL)
    {
        W_ReleaseLumpNum(lumpnum);
        return false;
    }
    sample->length = length;
    sample->samplerate = samplerate;
    memcpy(sample->data, lump, length);
    sfxinfo->driver_data = sample;
    W_ReleaseLumpNum(lumpnum);
    return true;
}

static int pan_left(int separation)
{
    int gain = 254 - separation;
    return gain > 127 ? 127 : gain < 0 ? 0 : gain;
}

static int pan_right(int separation)
{
    return separation > 127 ? 127 : separation < 0 ? 0 : separation;
}

static int32_t clip_sample(int32_t sample)
{
    if (sample > 32767)
    {
        return 32767;
    }
    if (sample < -32767)
    {
        return -32767;
    }
    return sample;
}

static void mix_chunk(void)
{
    unsigned int frame;
    int channel;

    memset(mix_buffer, 0, sizeof(mix_buffer));
    for (channel = 0; channel < NUM_CHANNELS; channel++)
    {
        kui_channel_t *chan = &channels[channel];
        kui_sample_t *sample;
        int volume;
        int left;
        int right;
        uint64_t position;
        uint64_t step;

        if (!chan->active || chan->sample == NULL)
        {
            continue;
        }
        sample = chan->sample;
        position = chan->position;
        step = chan->step;
        volume = chan->volume;
        left = pan_left(chan->separation);
        right = pan_right(chan->separation);

        for (frame = 0; frame < CHUNK_FRAMES; frame++)
        {
            unsigned int at = (unsigned int)(position >> 16);
            int32_t s0;
            int32_t s1;
            int32_t value;
            uint32_t fraction;

            if (at >= sample->length)
            {
                break;
            }
            s0 = ((int32_t)sample->data[at] - 128) * 256;
            s1 = at + 1 < sample->length ?
                 ((int32_t)sample->data[at + 1] - 128) * 256 : s0;
            fraction = (uint32_t)(position & 0xffffu);
            value = s0 + (int32_t)(((int64_t)(s1 - s0) * fraction) >> 16);
            value = value * volume / 127;
            mix_buffer[frame * 2] += value * left / 127;
            mix_buffer[frame * 2 + 1] += value * right / 127;
            position += step;
        }

        chan->position = position;
        if ((position >> 16) >= sample->length)
        {
            chan->active = false;
            chan->sample = NULL;
        }
    }

    for (frame = 0; frame < CHUNK_FRAMES; frame++)
    {
        output_pcm[frame * 2] = (int16_t)clip_sample(mix_buffer[frame * 2]);
        output_pcm[frame * 2 + 1] = (int16_t)clip_sample(mix_buffer[frame * 2 + 1]);
    }
}

static void pump_audio(void)
{
    /* Use hardware progress so long sessions do not drift away from DMA.
       Bound each refill even if the device is draining unusually fast. */
    int queued = kui_audio_stream(NULL, 0);
    for (int n = 0; n < 4 && queued >= 0 && queued < LEAD_FRAMES; ++n)
    {
        mix_chunk();
        queued = kui_audio_stream(output_pcm, CHUNK_FRAMES);
    }
}

static boolean kui_init_sound(boolean use_prefix)
{
    if (kui_audio_stream(NULL, 0) < 0)
    {
        printf("doom: HD Audio unavailable, sound off\n");
        return false;
    }
    use_sfx_prefix = use_prefix;
    memset(channels, 0, sizeof(channels));
    sound_initialized = true;
    return true;
}

static void kui_shutdown_sound(void)
{
    int i;
    for (i = 0; i < NUM_CHANNELS; i++)
    {
        channels[i].active = false;
    }
    sound_initialized = false;
}

static int kui_get_sfx_lump_num(sfxinfo_t *sfx)
{
    char namebuf[9];
    get_sfx_lump_name(sfx, namebuf, sizeof(namebuf));
    return W_GetNumForName(namebuf);
}

static void kui_update_sound(void)
{
    if (sound_initialized)
    {
        pump_audio();
    }
}

static void kui_update_sound_params(int channel, int vol, int sep)
{
    if (!sound_initialized || channel < 0 || channel >= NUM_CHANNELS)
    {
        return;
    }
    channels[channel].volume = vol;
    channels[channel].separation = sep;
}

static int kui_start_sound(sfxinfo_t *sfxinfo, int channel, int vol, int sep)
{
    kui_channel_t *chan;
    kui_sample_t *sample;

    if (!sound_initialized || channel < 0 || channel >= NUM_CHANNELS)
    {
        return -1;
    }
    if (!cache_sfx(sfxinfo))
    {
        return -1;
    }
    sample = sfxinfo->driver_data;
    chan = &channels[channel];
    chan->sample = sample;
    chan->position = 0;
    chan->step = ((uint64_t)sample->samplerate << 16) / OUTPUT_RATE;
    chan->volume = vol;
    chan->separation = sep;
    chan->active = true;
    pump_audio();
    return channel;
}

static void kui_stop_sound(int channel)
{
    if (!sound_initialized || channel < 0 || channel >= NUM_CHANNELS)
    {
        return;
    }
    channels[channel].active = false;
    channels[channel].sample = NULL;
}

static boolean kui_sound_is_playing(int channel)
{
    if (!sound_initialized || channel < 0 || channel >= NUM_CHANNELS)
    {
        return false;
    }
    return channels[channel].active;
}

static void kui_precache_sounds(sfxinfo_t *sounds, int num_sounds)
{
    char namebuf[9];
    int i;

    for (i = 0; i < num_sounds; i++)
    {
        get_sfx_lump_name(&sounds[i], namebuf, sizeof(namebuf));
        sounds[i].lumpnum = W_CheckNumForName(namebuf);
        if (sounds[i].lumpnum != -1)
        {
            cache_sfx(&sounds[i]);
        }
    }
}

static snddevice_t kui_sound_devices[] =
{
    SNDDEVICE_SB,
    SNDDEVICE_PAS,
    SNDDEVICE_GUS,
    SNDDEVICE_AWE32,
};

sound_module_t DG_sound_module =
{
    kui_sound_devices,
    arrlen(kui_sound_devices),
    kui_init_sound,
    kui_shutdown_sound,
    kui_get_sfx_lump_num,
    kui_update_sound,
    kui_update_sound_params,
    kui_start_sound,
    kui_stop_sound,
    kui_sound_is_playing,
    kui_precache_sounds,
};
