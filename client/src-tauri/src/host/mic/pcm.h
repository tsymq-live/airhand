#pragma once
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>

#define AH_PCM_FRAMES 4096u
#define AH_PCM_RATE 48000u
_Static_assert(ATOMIC_INT_LOCK_FREE == 2, "audio callbacks need lock-free cursors");

typedef struct {
    _Atomic uint32_t read, written;
    float samples[AH_PCM_FRAMES];
} AHPCM;

static inline uint32_t ah_queued(AHPCM *pcm) {
    return atomic_load_explicit(&pcm->written, memory_order_relaxed) -
           atomic_load_explicit(&pcm->read, memory_order_acquire);
}

static inline uint32_t ah_min(uint32_t a, uint32_t b) { return a < b ? a : b; }

static inline void ah_write(AHPCM *pcm, const uint8_t *bytes, uint32_t frames) {
    if (!pcm || !bytes || frames == 0) return;
    uint32_t q = ah_queued(pcm);
    if (q >= AH_PCM_FRAMES) return;
    frames = ah_min(frames, AH_PCM_FRAMES - q);
    uint32_t written = atomic_load_explicit(&pcm->written, memory_order_relaxed);
    uint32_t offset = written % AH_PCM_FRAMES;
    uint32_t first = ah_min(frames, AH_PCM_FRAMES - offset);
    if (first > 0) memcpy(pcm->samples + offset, bytes, first * sizeof(float));
    uint32_t rest = frames - first;
    if (rest > 0) memcpy(pcm->samples, bytes + first * sizeof(float), rest * sizeof(float));
    atomic_store_explicit(&pcm->written, written + frames, memory_order_release);
}

static inline void ah_read(AHPCM *pcm, float *out, uint32_t frames) {
    if (!out || frames == 0) return;
    if (!pcm) {
        memset(out, 0, frames * sizeof(float));
        return;
    }
    uint32_t read = atomic_load_explicit(&pcm->read, memory_order_relaxed);
    uint32_t available = atomic_load_explicit(&pcm->written, memory_order_acquire) - read;
    if (available > AH_PCM_FRAMES) available = AH_PCM_FRAMES;
    uint32_t take = ah_min(frames, available);
    uint32_t offset = read % AH_PCM_FRAMES;
    uint32_t first = ah_min(take, AH_PCM_FRAMES - offset);
    if (first > 0) memcpy(out, pcm->samples + offset, first * sizeof(float));
    uint32_t rest = take - first;
    if (rest > 0) memcpy(out + first, pcm->samples, rest * sizeof(float));
    if (frames > take) memset(out + take, 0, (frames - take) * sizeof(float));
    atomic_store_explicit(&pcm->read, read + take, memory_order_release);
}
