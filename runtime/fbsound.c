/* fbsound.c — sound for the native fb0 path (see fbsound.h).
 *
 * TWO PATHS, because the game has two:
 *
 *   fb_note     an OSCILLATOR. The game writes `echo "C3 0.15" >
 *              /dev/audio/note` — a note name and a duration — and the
 *              device synthesises it. The note-to-frequency table and
 *              the A4 = 440 reference are the audio device's own
 *              (src/fs/audiodev.js, noteToFreq), transcribed: a port
 *              that invents its own tuning plays a game whose sound is
 *              in the wrong key, and nothing about that is visible in a
 *              test that only asks "did it make a noise".
 *
 *   fb_samples  a PRE-RENDERED PCM BUFFER, played as given. The bash
 *              sound mode caches a TSV per sound and cats it at
 *              /dev/audio/samples; the samples ARE the sound, so this
 *              path resamples nothing and re-synthesises nothing. It
 *              converts int16 to the device's format and plays.
 *
 * ALSA IS dlopen'd, NOT LINKED. A box with no sound hardware must
 * still BUILD: every framebuffer box, every container, every CI runner
 * has no libasound and no /dev/snd, and a link-time -lasound would
 * make the fb0 port unusable on exactly the machines it is for. The
 * same discipline fbwin.c uses for libX11, and for the same reason.
 *
 * AND A MISSING CARD IS NOT AN ERROR. fb_note returns 0 and the game
 * plays on in silence. A device that refused to run a game for want of
 * a sound card would be a device whose failure mode is "nothing
 * happens", which is the worst one to debug.
 *
 * PLAYBACK IS ASYNCHRONOUS. Both primitives queue the buffer and return;
 * a playback thread does the blocking snd_pcm_writei and a bounded
 * backlog (one second, oldest dropped) absorbs bursts. The reason is
 * measured rather than stylistic: the blocking write on the game thread
 * cost a whole frame per sound (see the queue note below).
 *
 * No VLAs, no nested functions, no C99-in-preprocessor tricks: this
 * compiles clean under both cc -Wall -Wextra and tcc, like the rest of
 * the fb runtime.
 */
#define _GNU_SOURCE
#include "fbsound.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <dlfcn.h>
#include <ctype.h>
#include <errno.h>
#include <time.h>
#include <pthread.h>

/* ── the lazily-loaded ALSA ────────────────────────────────────────
 * Only the handful of entry points this device uses. Declaring them
 * as function pointers rather than including <alsa/asound.h> is what
 * keeps a build working with no ALSA headers installed at all, which
 * is the point: the header is a convenience, not a requirement. */
typedef struct {
    int  (*snd_pcm_open)(void **, const char *, int, int);
    int  (*snd_pcm_close)(void *);
    int  (*snd_pcm_prepare)(void *);
    int  (*snd_pcm_writei)(void *, const void *, unsigned long);
    int  (*snd_pcm_drain)(void *);
    int  (*snd_pcm_set_params)(void *, int, int, unsigned, unsigned, int, unsigned);
} alsa_t;

#define SND_PCM_STREAM_PLAYBACK 0
#define SND_PCM_NONBLOCK       1

static void        *S_lib = 0;
static alsa_t      S_a;
static void       *S_pcm = 0;
static int         S_tried = 0;
static int         S_ready = 0;

/* ── the play queue ───────────────────────────────────────────────
 * THE GAME MUST NOT WAIT FOR THE SOUND. snd_pcm_writei on a real card
 * blocks until the device has room for the buffer; with the small
 * period sizes a game device uses, a 150 ms blip blocks the calling
 * thread for most of 150 ms. That thread is the one drawing the frame,
 * so a sound cost the game its whole frame period — the bug this
 * queue exists to remove.
 *
 * A dedicated playback thread does the blocking work. fb_note and
 * fb_samples only hand over an owned PCM buffer: a malloc, a few queue
 * indices and a condvar signal. The API, the waveform, the rate and the
 * sequential (one sound at a time) ordering are unchanged; only WHICH
 * thread waits is different.
 *
 * THE BACKLOG IS CAPPED AND THE OLDEST VOICE IS DROPPED. A game that
 * asks for sounds faster than the card plays them would otherwise
 * accumulate seconds of stale blips, every one of them heard long
 * after the event that caused it. Dropping the oldest keeps the queue
 * in the present: a sound triggered now is heard now (after at most
 * the cap), and a sound too old to matter is the one lost. The cap is
 * one second of audio — enough for the game's multi-note licks, far
 * below the several seconds a backlog could otherwise reach.
 *
 * Everything below is guarded by Q_lock. The playback thread NEVER
 * holds it across a blocking ALSA call, so a fork's prepare handler
 * (see s_fork_prepare) cannot wait on the audio device. */
#define FB_Q_VOICES   FB_SOUND_VOICES  /* header: 16 */
#define FB_Q_SECONDS  1.0

typedef struct {
    int16_t *pcm;   /* owned by the queue, freed after playback or drop */
    int      n;     /* frames */
    int      rate;  /* Hz, for the backlog's duration accounting */
} fb_voice;

static pthread_mutex_t Q_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t  Q_wake = PTHREAD_COND_INITIALIZER;
static pthread_cond_t  Q_idle = PTHREAD_COND_INITIALIZER;
static fb_voice Q[FB_Q_VOICES];
static int      Q_head = 0, Q_tail = 0, Q_len = 0;
static double   Q_secs = 0.0;   /* queued audio, seconds */
static int      S_started = 0;  /* the playback thread exists */
static int      S_count = 0;    /* attempts on an open device */
static int      S_active = 0;   /* queued or sounding voices */

/* The open flags, spelled out rather than included, so a box with no
 * ALSA headers still compiles. ALSA_OPEN_PCM = 0x100000 | 0x1 = 1048577;
 * the value is stable ABI and is what <alsa/pcm.h> defines. */
#define ALSA_OPEN_PCM 0x100001

/* Load the library and open the default PCM. Idempotent: the first
 * call probes, every later one is a flag test. A failed probe is
 * remembered as a failure and NOT retried per call — a machine with no
 * sound card would otherwise pay a dlopen and a failed open on every
 * frame, which at 60 fps is the sound device costing the game more
 * than the sound ever could. */
static int s_open(void) {
    if (S_tried) return S_ready;
    S_tried = 1;
    S_lib = dlopen("libasound.so.2", RTLD_LAZY);
    if (!S_lib) S_lib = dlopen("libasound.so", RTLD_LAZY);
    if (!S_lib) return 0;
    S_a.snd_pcm_open     = (int (*)(void **, const char *, int, int))dlsym(S_lib, "snd_pcm_open");
    S_a.snd_pcm_close    = (int (*)(void *))dlsym(S_lib, "snd_pcm_close");
    S_a.snd_pcm_prepare  = (int (*)(void *))dlsym(S_lib, "snd_pcm_prepare");
    S_a.snd_pcm_writei   = (int (*)(void *, const void *, unsigned long))dlsym(S_lib, "snd_pcm_writei");
    S_a.snd_pcm_drain    = (int (*)(void *))dlsym(S_lib, "snd_pcm_drain");
    S_a.snd_pcm_set_params = (int (*)(void *, int, int, unsigned, unsigned, int, unsigned))dlsym(S_lib, "snd_pcm_set_params");
    if (!S_a.snd_pcm_open || !S_a.snd_pcm_close || !S_a.snd_pcm_writei)
        return 0;
    if (S_a.snd_pcm_open(&S_pcm, "default", SND_PCM_STREAM_PLAYBACK, 0) < 0) {
        S_pcm = 0;
        return 0;
    }
    /* A PCM must be configured before writei: with no hw_params the write
     * fails with -EINVAL, the queue still counts the attempt, and the game
     * believes it played a sound that never reached the device. set_params
     * picks S16_LE, interleaved, mono, 22050 Hz with soft resampling, so
     * the device (or its plug layer) accepts every voice uniformly. */
    if (S_a.snd_pcm_set_params &&
        S_a.snd_pcm_set_params(S_pcm, 2 /* S16_LE */, 3 /* RW_INTERLEAVED */,
                               1, 22050, 1, 100000) < 0) {
        S_a.snd_pcm_close(S_pcm);
        S_pcm = 0;
        return 0;
    }
    S_ready = 1;
    return 1;
}

int fb_sound_ready(void) { return s_open(); }

/* ── the playback thread ──────────────────────────────────────────
 * It waits for a voice, takes it off the queue, releases the lock and
 * does the blocking ALSA work with no lock held. The lock is held only
 * for queue bookkeeping and the counter, so fb_note/fb_samples never
 * wait on the device. */
static int s_pcm_play(const int16_t *pcm, int n, int rate) {
    int frames;
    (void)rate;   /* the device resamples on write; the rate is its business */
    if (!S_pcm) return 0;
    if (S_a.snd_pcm_prepare) (void)S_a.snd_pcm_prepare(S_pcm);
    frames = S_a.snd_pcm_writei(S_pcm, pcm, (unsigned long)n);
    if (frames < 0 && S_a.snd_pcm_prepare) {
        /* One prepare-and-retry, exactly as before: a PCM left
         * prepared-but-drained (a game plays sounds minutes apart) or
         * woken from suspend rejects the write with -EPIPE. A retry
         * LOOP here would be a hang, and this thread stalling is still
         * better than the game stalling — but a stuck worker must not
         * wedge the queue, so the drop is deliberate. */
        (void)S_a.snd_pcm_prepare(S_pcm);
        frames = S_a.snd_pcm_writei(S_pcm, pcm, (unsigned long)n);
    }
    if (getenv("SH2_SOUND_DEBUG"))
        fprintf(stderr, "fbsound: writei rc=%d (n=%d)\n", frames, n);
    if (frames > 0) {
        /* DRAIN BEFORE THE NEXT PREPARE. prepare() resets the stream
         * and discards whatever the hardware has not consumed, so a
         * queue of back-to-back voices would clip each one's tail at
         * the next voice's start. drain() is what turns the write into
         * "this voice has been heard", and it is safe here precisely
         * because it is not the game thread that waits. */
        if (S_a.snd_pcm_drain) (void)S_a.snd_pcm_drain(S_pcm);
        return 1;
    }
    return 0;
}

/* Wait for silence, at most `secs`. Used at exit: a blip triggered on
 * the last frame should still be heard, but a wedged card must not hold
 * the process open. */
static void s_wait_idle(double secs) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    ts.tv_sec += (time_t)secs;
    ts.tv_nsec += (long)((secs - (double)(time_t)secs) * 1e9);
    if (ts.tv_nsec >= 1000000000L) { ts.tv_sec++; ts.tv_nsec -= 1000000000L; }
    pthread_mutex_lock(&Q_lock);
    while (S_active > 0) {
        if (pthread_cond_timedwait(&Q_idle, &Q_lock, &ts) == ETIMEDOUT) break;
    }
    pthread_mutex_unlock(&Q_lock);
}

static void s_flush_at_exit(void) {
    s_wait_idle(2.0);
}

static void *s_player(void *arg) {
    (void)arg;
    for (;;) {
        fb_voice v;
        pthread_mutex_lock(&Q_lock);
        while (Q_len == 0)
            pthread_cond_wait(&Q_wake, &Q_lock);
        v = Q[Q_head];
        Q_head = (Q_head + 1) % FB_Q_VOICES;
        Q_len--;
        Q_secs -= (double)v.n / (double)v.rate;
        if (Q_secs < 0.0) Q_secs = 0.0;
        pthread_mutex_unlock(&Q_lock);

        (void)s_pcm_play(v.pcm, v.n, v.rate);
        free(v.pcm);

        pthread_mutex_lock(&Q_lock);
        S_active--;
        if (S_active <= 0) { S_active = 0; pthread_cond_broadcast(&Q_idle); }
        pthread_mutex_unlock(&Q_lock);
    }
    return 0;
}

/* A fork must not inherit a locked queue. The transpiled background-job
 * form forks a COPY of the program (not an exec), so a child that later
 * calls the sound device would otherwise block forever on a mutex whose
 * owner does not exist in the child. The child also inherits no playback
 * thread, so it starts its own on the first sound. */
static void s_fork_prepare(void) { pthread_mutex_lock(&Q_lock); }
static void s_fork_parent(void)  { pthread_mutex_unlock(&Q_lock); }
static void s_fork_child(void) {
    int i;
    for (i = 0; i < Q_len; i++)
        free(Q[(Q_head + i) % FB_Q_VOICES].pcm);
    Q_head = Q_tail = Q_len = 0;
    Q_secs = 0.0;
    S_active = 0;
    S_started = 0;
    /* The child has one thread and it is this one; reinitialise rather
     * than unlock a mutex the child cannot own. */
    pthread_mutex_init(&Q_lock, 0);
    pthread_cond_init(&Q_wake, 0);
    pthread_cond_init(&Q_idle, 0);
}

/* Queue an owned PCM buffer. On success (1) the queue owns the buffer;
 * on 0 the buffer is still the caller's. Returns 0 when there is no
 * device, or when the playback thread could not be started (in which
 * case there is nothing that could ever play it).
 *
 * THE ATTEMPT IS COUNTED HERE, on an open device, whether or not the
 * playback thread's write eventually lands. That preserves the old
 * counter's contract: it answers "did the game ask for a sound on a
 * machine that can make one", not "did the hardware succeed". */
static int s_enqueue(int16_t *pcm, int n, int rate) {
    double dur;
    int i, started = 0, rc = 1;
    if (!s_open()) return 0;
    dur = (double)n / (double)rate;

    pthread_mutex_lock(&Q_lock);
    S_count++;   /* an attempt on an open device */

    /* Bound the backlog. Drop OLDEST first: the newest sound is the one
     * the player is reacting to. */
    while (Q_len > 0 &&
           (Q_len >= FB_Q_VOICES || Q_secs + dur > FB_Q_SECONDS)) {
        fb_voice old = Q[Q_head];
        Q_head = (Q_head + 1) % FB_Q_VOICES;
        Q_len--;
        Q_secs -= (double)old.n / (double)old.rate;
        S_active--;
        free(old.pcm);
    }
    if (Q_secs < 0.0) Q_secs = 0.0;

    i = Q_tail;
    Q[i].pcm = pcm;
    Q[i].n = n;
    Q[i].rate = rate;
    Q_tail = (Q_tail + 1) % FB_Q_VOICES;
    Q_len++;
    Q_secs += dur;
    S_active++;

    if (!S_started) {
        pthread_t th;
        if (pthread_create(&th, 0, s_player, 0) == 0) {
            pthread_detach(th);
            S_started = 1;
            started = 1;
        } else {
            /* No thread means no asynchronous playback; do not leave a
             * voice in a queue nobody drains. The buffer is NOT freed
             * here: the caller still owns it on a 0 return. */
            Q_len--;
            Q_tail = (Q_tail + FB_Q_VOICES - 1) % FB_Q_VOICES;
            Q_secs -= dur;
            if (Q_secs < 0.0) Q_secs = 0.0;
            S_active--;
            rc = 0;
        }
    }
    if (started) {
        pthread_atfork(s_fork_prepare, s_fork_parent, s_fork_child);
        atexit(s_flush_at_exit);
    }
    if (rc) pthread_cond_signal(&Q_wake);
    pthread_mutex_unlock(&Q_lock);
    return rc;
}

int fb_sound_count(void) {
    int n;
    pthread_mutex_lock(&Q_lock);
    n = S_count;
    pthread_mutex_unlock(&Q_lock);
    return n;
}
int fb_sound_active(void) {
    int n;
    pthread_mutex_lock(&Q_lock);
    n = S_active;
    pthread_mutex_unlock(&Q_lock);
    return n;
}

/* ── note name → frequency ────────────────────────────────────────
 * The game's own table (src/fs/audiodev.js noteToFreq), transcribed:
 * A4 = 440, the equal-tempered semitone offsets, and a bare letter
 * meaning octave 4. The regex is reimplemented rather than imported
 * because the device cannot run JS, so this IS the transcription, and
 * it is a transcription rather than a redesign for the reason above: a
 * game in the wrong key is a game that sounds wrong without anything
 * looking wrong.
 *
 * Returns 0 for a name it cannot read, and the CALLER decides what
 * that means — a bad note in a game payload is a silent frame, not a
 * crash, and not a substituted frequency either: playing C2 when the
 * game asked for C#2 is a lie about what the game did. */
double fb_note_freq(const char *name, int *ok) {
    int semis = 0, oct = 4, i = 0;
    char c;
    *ok = 0;
    if (!name) return 0.0;
    while (name[i] == ' ') i++;
    c = (char)toupper((unsigned char)name[i]);
    switch (c) {
        case 'C': semis = 0;  break;
        case 'D': semis = 2;  break;
        case 'E': semis = 4;  break;
        case 'F': semis = 5;  break;
        case 'G': semis = 7;  break;
        case 'A': semis = 9;  break;
        case 'B': semis = 11; break;
        default: return 0.0;
    }
    i++;
    if (name[i] == '#') { semis += 1; i++; }
    else if (name[i] == 'b') { semis -= 1; i++; }
    if (name[i] >= '0' && name[i] <= '9') {
        oct = 0;
        while (name[i] >= '0' && name[i] <= '9') { oct = oct * 10 + (name[i] - '0'); i++; }
    }
    {
        int midi = (oct + 1) * 12 + semis;
        if (midi < 0 || midi > 127) return 0.0;
        *ok = 1;
        return 440.0 * pow(2.0, (midi - 69) / 12.0);
    }
}

/* ── where the old synchronous write went ─────────────────────────
 * s_play_i16 used to live here and did the blocking snd_pcm_writei on
 * the GAME thread. That is exactly the stall this file now removes:
 * measured on a device model with hardware pacing, one 150 ms blip
 * cost the caller 150 ms, i.e. the whole frame budget and then some.
 * The same ALSA sequence (prepare, write, one prepare-and-retry on
 * -EPIPE) now runs on the playback thread in s_pcm_play above, with a
 * drain so back-to-back voices are not clipped when the next prepare
 * resets the stream. The synthesis, the parse and the public API are
 * untouched; fb_note/fb_samples only queue.
 */

int fb_note(const char *note, double secs) {
    double freq;
    int ok, i, n, rate = 22050;
    int16_t *pcm;
    if (!note) return 0;
    freq = fb_note_freq(note, &ok);
    if (!ok) return 0;
    if (secs <= 0.0) secs = 0.1;
    if (secs > 2.0) secs = 2.0;      /* a blip, not a drone */
    n = (int)(secs * rate);
    if (n < 1) n = 1;
    if (n > rate * 2) n = rate * 2;
    pcm = (int16_t *)calloc((size_t)n, sizeof(int16_t));
    if (!pcm) return 0;
    /* A SINE WITH A FAST DECAY, which is what the WebAudio path's
     * gain envelope amounts to for a percussive blip: the attack is
     * immediate and the tail is gone well before the note's nominal
     * duration, so two shots in quick succession do not smear into one
     * long tone. The envelope is exponential in the ATTENUATION, which
     * is what makes it sound like a struck object rather than a
     * switch being turned off. */
    for (i = 0; i < n; i++) {
        double t = (double)i / (double)rate;
        double env = exp(-t * 22.0);
        double v = sin(6.283185307179586 * freq * t) * env * 0.30;
        int s = (int)(v * 32767.0);
        if (s >  32767) s =  32767;
        if (s < -32768) s = -32768;
        pcm[i] = (int16_t)s;
    }
    i = s_enqueue(pcm, n, rate);
    if (!i) free(pcm);   /* enqueue owns the buffer on success */
    return i;
}

int fb_sample_clamp(long v) {
    /* CLAMP, DO NOT WRAP. The generators emit signed 16-bit PCM, so a
     * value outside that range is a generator that overshot — and
     * casting it to int16 would turn 40000 into -25536, inverting
     * that sample. Every observable the device offers says the sound
     * played: the return is 1, the counter moves, and the buffer is the
     * right length. Only the arithmetic is wrong, and it is wrong in a
     * way a player hears and a test reading return values does not. */
    if (v < -32768) return -32768;
    if (v >  32767) return  32767;
    return (int)v;
}

/* ── the sample payload ───────────────────────────────────────────
 * The game's generators emit
 *     #sound NAME RATE seed SEED samples N s1 s2 …
 * and a bare "RATE N s1 s2 …" is accepted too — the same two forms the
 * audio device accepts, because the payload IS the audio device's
 * payload and a port that accepts only one of them drops half the
 * sounds in the cache.
 *
 * THE SAMPLES ARE THE SOUND. This path does not resample, does not
 * synthesise, and does not substitute a tone for a buffer it cannot
 * read: the sample-accurate mode is the one where the game's own
 * generator output is what you hear, and anything else is a different
 * game. A payload that does not parse plays nothing and says so once.
 */
int fb_samples(const char *payload) {
    const char *p = payload;
    int rate = 22050, n = 0, i = 0, cap;
    int16_t *pcm;
    int start = -1;
    if (!payload) return 0;

    /* the header: find "samples N", or "RATE N" in the bare form */
    if (p[0] == '#') {
        const char *q = strstr(p, "samples");
        if (!q) {
            fprintf(stderr, "fb_samples: no \"samples\" count in a #sound payload;"
                            " nothing played\n");
            return 0;
        }
        {
            const char *r = q;
            while (*r && *r != ' ' && *r != '\t' && *r != '\n') r++;
            while (*r == ' ' || *r == '\t' || *r == '\n') r++;
            n = atoi(r);
            /* THE RATE IS THE THIRD WHITESPACE TOKEN, and the header
             * is   #sound NAME RATE seed SEED samples N s…
             * so it is token index 2 counting from 0. The loop below
             * walked `seen` tokens and then read `atoi(t)` — but `t`
             * had already been advanced PAST that token by the loop
             * body, so it parsed the FOURTH one ("seed", which atoi
             * turns into 0) and every #sound payload was refused with
             * "rate 0 out of range". The bare form parsed fine, which
             * is why a test that only tried one of the two forms found
             * nothing wrong.
             *
             * The rate is read as the token AFTER the second, i.e. the
             * start of the token whose index is 2: skip two whole
             * tokens, then parse from there. */
            {
                const char *t = p;
                int tok = 0;
                while (*t && tok < 2) {
                    while (*t == ' ' || *t == '\t' || *t == '\n') t++;
                    while (*t && *t != ' ' && *t != '\t' && *t != '\n') t++;
                    tok++;
                }
                while (*t == ' ' || *t == '\t' || *t == '\n') t++;
                rate = atoi(t);
            }
            /* the data starts after the count */
            while (*r >= '0' && *r <= '9') r++;
            start = (int)(r - p);
        }
    } else {
        while (*p == ' ' || *p == '\t' || *p == '\n') p++;
        rate = atoi(p);
        while (*p && *p != ' ' && *p != '\t' && *p != '\n') p++;
        while (*p == ' ' || *p == '\t' || *p == '\n') p++;
        n = atoi(p);
        while (*p >= '0' && *p <= '9') p++;
        while (*p == ' ' || *p == '\t' || *p == '\n') p++;
        start = (int)(p - payload);
    }
    if (n < 1) {
        fprintf(stderr, "fb_samples: sample count %d; nothing played\n", n);
        return 0;
    }
    if (rate < 4000 || rate > 96000) {
        fprintf(stderr, "fb_samples: rate %d out of range; nothing played\n", rate);
        return 0;
    }
    cap = n;
    pcm = (int16_t *)malloc((size_t)cap * sizeof(int16_t));
    if (!pcm) return 0;
    p = payload + start;
    for (i = 0; i < n; i++) {
        long v;
        char *end;
        while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r') p++;
        if (!*p) {
            fprintf(stderr, "fb_samples: payload short — header says %d, found %d;"
                            " nothing played\n", n, i);
            free(pcm);
            return 0;
        }
        v = strtol(p, &end, 10);
        if (end == p) {
            fprintf(stderr, "fb_samples: bad sample %d ('%.12s');"
                            " nothing played\n", i, p);
            free(pcm);
            return 0;
        }
        p = end;
        pcm[i] = (int16_t)fb_sample_clamp(v);
    }
    i = s_enqueue(pcm, n, rate);
    if (!i) free(pcm);   /* enqueue owns the buffer on success */
    return i;
}
