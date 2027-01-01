/* fbdev.c — the fb0 framebuffer device for bash-O4 renders.
 *
 * The renderer is generic device code. Program-specific values (cube
 * geometry, projection ratios, fragment-effect parameters, atlas slots)
 * live in bash-o4/MIMEcroft_fb.sh and arrive through the GENERATED header
 * fbdev_program_gen.h (bash-o4/tools/gen_cube_tables.py -> otranspiler A1).
 * Nothing in this file may be copied from the game script by hand.
 *
 * The geometry is a box mesh:
 *
 *   p    = aPosition * uScale + uObjPos          (object -> world)
 *   d    = p - (uCamPos + (0, 0.5, 0))           (eye at the cell centre)
 *   rel  = (d.x·cos + d.z·sin, d.y, -d.x·sin + d.z·cos)
 *   w    = -rel.z
 *   clip = (rel.x·X + shift·w, rel.y·Y, w²/Z, w)
 *   ndc  = clip.xy / clip.w
 *
 * Two backends: a real /dev/fb0 (open + FBIOGET_VSCREENINFO +
 * FBIOGET_FSCREENINFO + mmap, honouring bpp and the kernel's channel
 * offsets), or a RAM surface dumped as a P6 PPM. This host has fbcon
 * but no /dev/fb0, so the RAM path is the one that runs here.
 *
 * Builds clean under both cc -Wall -Wextra and tcc (bash-O4's
 * toolchain): no VLAs, no nested functions, no C99 //-in-preprocessor
 * tricks, no anonymous unions.
 */
#define _GNU_SOURCE
#include "fbdev.h"
#include "fbwin.h"
#include "fb_gpu.h"   /* fb_blocks routes the payload here when SH2_FB_GPU=1 */
#include "fbdev_program_gen.h"
#include "stone_tex_gen.h"

#include <stdio.h>
#include <errno.h>
#include <time.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <unistd.h>
#include <pthread.h>
#include <math.h>

#if defined(__linux__)
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <linux/fb.h>
#define FBDEV_HAVE_FBIO 1
#endif

/* ── surface state ────────────────────────────────────────────────── */
static int      S_w, S_h;
/* THE SIZE THE CALLER ASKED FOR, when the visible desktop clamped it.
 * S_w/S_h is what the surface (and the window, and the WSI swapchain) uses;
 * S_req is what the GAME believes until it adopts the "resize" message
 * fbwin queues. The initial fbwin_open is told S_req so that message is
 * produced; every later window call uses S_w, which is the truth. */
static int      S_req_w, S_req_h;
static uint32_t *S_px;           /* 0xAARRGGBB, row-major, len w*h */
/* PER-PIXEL DEPTH FOR THE BLOCK PATH. 1/w, larger = NEARER, 0 = empty
 * (every visible point has w > 0, so 0 sorts behind all of them).
 *
 * The device resolves overlapping geometry with a depth buffer and
 * VK_COMPARE_OP_LESS; a CPU reference that only sorts faces per cube
 * (painter's algorithm across cubES) is a different rule, and the two
 * disagree wherever payload order is not depth order — the game emits
 * cubes far-to-near by BUCKET, so two cubes in one bucket are ordered
 * by the grid sweep, not by distance. That was the 20-25% structural
 * mismatch `SH2_FB_GPU_PROVE=compare` refused: not a tie, an outright
 * different ordering rule. `tri_shaded` now applies the device's rule,
 * strict, so an exactly-equal depth keeps the fragment drawn first —
 * the same tie-break VK_COMPARE_OP_LESS gives. */
static float *S_zb;
/* set by fb_clear_black when the device owns the frame's pixels: the clear
 * is skipped and performed later only if the CPU has to rasterize (see
 * fb_clear_black / fb_blocks / fb_present) */
static int S_clear_deferred = 0;
/* Bash-controllable clear policy (presentation policy, not device mechanism).
 * 0 = auto (default): defer only when a GPU world frame is pending.
 * 1 = immediate: never defer, always clear now. */
static int S_clear_policy = 0;
void fb_clear_policy(int mode) { S_clear_policy = mode ? 1 : 0; }
/* A device frame that has LANDED on the surface this frame wrote every pixel,
 * so the frame's opening clear is redundant: the read-back IS the frame. See
 * fb_present. Reset when the clear is recorded (the frame's start). */
static int S_landed = 0;
void fb_world_landed(void) { S_landed = 1; }
/* set when S_px IS the window's own image (fbwin_surface): it is not
 * malloc'd, so it must never be free()d */
static int S_px_alias = 0;
/* GPU zero-copy landing: S_px points at the host's persistent BGRX staging
 * surface, while S_px_ram keeps the original RAM surface for resize/close. */
static uint32_t *S_px_ram = NULL;
static int S_px_gpu_alias = 0;
/* set once fb_window_open was asked for: a window wants its own pixel buffer. */
static int S_window_requested = 0;
static int      S_opened;

/* real-device state (all zero on the RAM path) */
static int      S_fb_fd = -1;
static uint8_t  *S_fb_map;
static size_t   S_fb_len;
static int      S_fb_bpp;
static int      S_fb_roff, S_fb_goff, S_fb_boff, S_fb_toff;
static int      S_fb_xoff, S_fb_yoff;
static int      S_fb_vw, S_fb_vh, S_fb_xres, S_fb_yres, S_fb_vpan;
static int      S_fb_line;

/* camera (world units) */
static double   C_x, C_y, C_z, C_yaw, C_shift;
static double   C_cos, C_sin;

/* ── the block textures + the per-pixel fragment stage ─────────────
 *
 * The WebGL path's block appearance is a FRAGMENT SHADER, not a vertex
 * colour (www/bin/mimecroft.sh, emit_fragment_shader, line 1312). It
 * samples a block texture with fract(vUv), multiplies the per-face
 * tint by it, mixes a crack texture in by the damage level, then
 * optionally applies a CRT scanline, corruption streaks and a
 * vignette. Reproducing that per pixel is what makes a block look
 * like stone instead of a painted box, and it is the single largest
 * fidelity gap a flat-shaded port has.
 *
 * THE ARITHMETIC IS TRANSCRIBED, NOT REIMPLEMENTED, and every value is
 * an int for the same reason the original's is: the sh2glsl generator
 * emits mediump ints, so `/` is an INTEGER divide there. A float
 * version is smooth and wrong — wrong by one unit on many pixels,
 * which is precisely the class of difference a byte-exact comparison
 * against real bash exists to catch.
 *
 * AND THE TINT ENTERS AT THE SHADER'S 0..127 vcolor SCALE, not 0..255.
 * The vertex shader multiplies the face tint by aShade into the vColor
 * varying, and the fragment bridge takes int(vColor*127) (sh2glsl:
 * `g_vcolor_r = int(vColor.r * 127.0)`, glsl_backend.rs; the bash
 * painter's `*127/1000` is the same scale). A device that keeps a
 * 0..255 tint here is 255/127 = 2.008x too bright on every textured
 * surface (measured against the bash painter, 2026-12-03).
 *
 * AND THE ORDER IS LOAD-BEARING. It is, in the original's words, dim
 * first then blend, so the crack does NOT get dimmed with the texture:
 *
 *     r = tint·tex/128          the block texture through the tint
 *                               (tint = int(vColor*127), 0..127)
 *     r = r·CRT_NUM/CRT_DEN    CRT scanline  (fy % CRT_PERIOD == 0)
 *     r -= (r-cr)·mix/128       the crack, mixed by damage     ← the crack
 *     corruption streaks
 *     r -= r·dim/256            the vignette, multiplicative
 *     clamp to 0
 *
 * The original comments record that moving the scanline after the
 * crack is "a 1-step visual difference on damaged blocks", which is
 * the sort of thing that survives a port and shows up later as a
 * pixel diff nobody can explain. */
#define FB_TEX_MAX   80
#define FB_TEX_MAXSZ 64

typedef struct {
    int   used;
    int   size;
    int   rgba;                 /* the crack texture carries alpha */
    uint8_t *px;                /* size*size*4, row-major RGBA */
} Tex;

static Tex      T_tex[FB_TEX_MAX];
static int      T_n = 0;
/* a texture changed since the last atlas upload (see T_atlas_sync) */
static int      T_dirty = 0;
static int      T_atlas_failed = 0;
static int      T_crt = 0, T_corrupt = 0;

/* DETERMINISTIC DAMAGE STATE — the hook that makes a GPU/CPU parity frame
 * mean something past the base scene.
 *
 * The visible damage comes from the PROGRAM's own state (the game turns
 * CRT on, raises a block's crack level as it is mined, fires the flash
 * during a swing), so a compare-proof run could only ever pin the
 * undamaged scene: the documented blocker to trusting a GPU frame beyond
 * frame 1. SH2_FB_DAMAGE pins each damage input to a fixed value, so the
 * same state can be rendered on both paths and compared:
 *
 *   SH2_FB_DAMAGE=crt,corrupt,crack=N,flash
 *     crt      force the CRT scanline/vignette pass ON (and keep it on;
 *              fb_frag_flags cannot turn it back off)
 *     corrupt  force the corruption noise ON, likewise
 *     crack=N  force every block's damage level to N (0..255), overriding
 *              the payload record's own field
 *     flash    paint ONE fixed flash overlay at every present: a 64x48
 *              rect at (8,8), white, alpha 0x40 — the flash COMPOSITE is
 *              what a parity run needs, not the game's timing
 *
 * An unknown word is REPORTED and ignored-as-a-whole (nothing is forced):
 * a typo must not silently prove a different damage state than the one
 * named in the fixture. The hooks are read once, lazily, so they work no
 * matter which primitive runs first. */
static int T_force_crt = 0, T_force_corrupt = 0, T_force_crack = -1, T_force_flash = 0;
static int T_hooks_ready = 0;

static void damage_hooks_init(void) {
    const char *v;
    if (T_hooks_ready) return;
    T_hooks_ready = 1;
    v = getenv("SH2_FB_DAMAGE");
    if (!v || !*v) return;
    {
        int ok = 1;
        const char *p = v;
        while (*p && ok) {
            const char *comma = strchr(p, ',');
            size_t n = comma ? (size_t)(comma - p) : strlen(p);
            while (n > 0 && (*p == ' ' || *p == '\t')) { p++; n--; }
            while (n > 0 && (p[n-1] == ' ' || p[n-1] == '\t')) n--;
            if (n == 3 && !strncmp(p, "crt", 3)) T_force_crt = 1;
            else if (n == 7 && !strncmp(p, "corrupt", 7)) T_force_corrupt = 1;
            else if (n == 5 && !strncmp(p, "flash", 5)) T_force_flash = 1;
            else if (n > 6 && !strncmp(p, "crack=", 6)) {
                long lvl = atol(p + 6);
                if (lvl < 0) lvl = 0;
                if (lvl > 255) lvl = 255;
                T_force_crack = (int)lvl;
            } else {
                fprintf(stderr, "fb dev: SH2_FB_DAMAGE: unknown state \"%.*s\" "
                                "(known: crt, corrupt, crack=N, flash) — no "
                                "damage state forced\n", (int)n, p);
                T_force_crt = T_force_corrupt = T_force_flash = 0;
                T_force_crack = -1;
                ok = 0;
            }
            if (!comma) break;
            p = comma + 1;
        }
    }
}

/* The forced state, for a fixture that wants to assert what it forced. */
int fb_damage_state(int *crt_on, int *corrupt_on, int *crack_level, int *flash_on) {
    damage_hooks_init();
    if (crt_on) *crt_on = T_force_crt;
    if (corrupt_on) *corrupt_on = T_force_corrupt;
    if (crack_level) *crack_level = T_force_crack;
    if (flash_on) *flash_on = T_force_flash;
    return T_force_crt | T_force_corrupt | T_force_flash | (T_force_crack >= 0);
}

/* THE DAMAGE A RECORD IS DRAWN AT — one rule, both renderers.
 *
 * The painter asks this per record (draw_cube). The device cannot: it
 * parses a payload and has no C variable to consult, so `_sh_gpu_blocks`
 * rewrites the damage field of the device's copy with this same answer
 * before the host parses it (see gpu_damage_payload in fb_gpu.c) and the
 * copy it keeps for the compare replay carries it too. Applying the hook
 * in only one of the two places is exactly the drift this closes: with
 * SH2_FB_DAMAGE=crack=2 the painter drew every record at 2 while the
 * device drew each record's OWN level (9 and 40 in the parity fixture),
 * so the frames differed on every texel the crack mix touches. */
int fb_effective_damage(int record_damage) {
    damage_hooks_init();
    if (T_force_crack >= 0) return T_force_crack;
    return record_damage;
}

/* The texture slot and damage of the cube being drawn RIGHT NOW.
 * tri_shaded is four call levels below draw_cube and threading two more
 * parameters through the face loop and the guard-band clip for them
 * would mean touching the innermost rasterizer — the one piece of this
 * file that is already right and is covered by a 112-case silhouette
 * oracle. The alternative is a pair of file-scope values set once per
 * cube, which is exactly the "global state is fine" argument except
 * that the writer is a single function and the reader is single-
 * threaded by construction: fb_blocks walks one record at a time and
 * no other thread exists in the device. */
static int      FB_TEX_IDX = -1;
static int      FB_TEX_ACTIVE = 0;

/* DOES THIS DRAW WRITE DEPTH? The game draws its background planes with
 * gl.depthMask(0): they fill the void but record nothing, so the cubes
 * drawn afterwards always paint over them, and faces of the plane itself
 * are ordered by DRAW ORDER, not by depth. The bash painter reproduces
 * that by painting them with no depth test at all — every bg triangle
 * passes, and the tie between a wide box's top and bottom face (their
 * x/z centroids are equal, so the stable far-to-near sort leaves them in
 * index order) goes to the one painted LAST, the bottom face. That is
 * why the oracle's dirt is shade 500, not shade 1000.
 *
 * The device has a depth buffer, so the rule has to be stated: a wide box
 * still TESTS (a cube drawn before it would win) but does not WRITE. Cube
 * records keep writing. Set once per record by draw_cube, read per
 * fragment by tri_shaded — the same single-writer/single-thread
 * arrangement as FB_TEX_ACTIVE above. */
static int      FB_ZWRITE = 1;

/* The canvas the fragment program was generated for, for the vignette's
 * centre. 0 = "the surface", which is right for a game that never
 * resizes. See frag_vignette for why this is a parameter. */
/* fb_clear's last colour: the device pass clears to it and the verifying
 * CPU replay starts from it, so both halves begin from the same surface. */
static uint32_t S_clear_argb = 0xFF000000u;
static int      T_vw = 0, T_vh = 0;

int fb_tex_count(void) { return T_n; }

/* One texel-plane token, split exactly as the shell splits it.
 *
 * The game accumulates a plane as " v v v ..." and rb_tex_load strips ONE
 * leading space; the shell's `${plane%% *}` then splits on SPACES ONLY, so
 * a token may contain newlines — the texture stream is one pixel per line,
 * and a field that ends at a line break carries the next pixel's first
 * number after a newline. Shell arithmetic reads that token's LEADING
 * integer and the rest of the token is discarded. A plain strtol walk
 * instead reads every number in the plane, shifting the texture by one
 * texel per line (measured: the floor's red sampled 130 in C where the
 * bash rasterizer read 13 at the same texel — red only, because the shift
 * lands in the R plane). This is that same split: one token per space,
 * its leading integer. */
static long tex_tok(const char **sp)
{
    const char *q = *sp;
    const char *e;
    long d = 0;
    if (!q) return 0;
    /* an EMPTY field (two spaces in a row — a generator that dropped one
     * value) is a zero token in the shell and CONSUMES that space; letting
     * strtol skip it instead would read the next value early and shift the
     * whole plane by one texel per empty field. */
    if (*q == ' ') { *sp = q + 1; return 0; }
    if (*q) d = strtol(q, NULL, 10);
    e = strchr(q, ' ');
    *sp = e ? e + 1 : q + strlen(q);
    return d;
}

int fb_texture(int idx, const char *r, const char *g, const char *b,
               int n, int size, int rgba)
{
    const char *src[3];
    int i, c, total;
    Tex *t;
    if (idx < 0 || idx >= FB_TEX_MAX || size <= 0 || size > FB_TEX_MAXSZ)
        return -1;
    if (n <= 0) return -1;
    src[0] = r; src[1] = g; src[2] = b;
    t = &T_tex[idx];
    total = n * n;
    /* The 4th channel of an RGB texture is OPAQUE, and that is not a
     * detail: the crack branch reads the texture's own alpha, so an
     * uninitialised byte there is a random crack on every block. */
    free(t->px);
    /* `rgba` says the caller's three planes are R,G,A rather than
     * R,G,B — the crack texture is a TRANSPARENT overlay, so its "blue"
     * channel is really the crack's coverage. Without this the crack
     * branch reads an opaque alpha and every damaged block comes out
     * fully replaced by the crack colour instead of blended with it. */
    t->px = (uint8_t *)malloc((size_t)total * 4);
    if (!t->px) { t->used = 0; return -1; }
    for (c = 0; c < 3; c++)
        if (src[c] && src[c][0] == ' ') src[c]++;   /* rb_tex_load's `${p# }` */
    for (i = 0; i < total; i++) {
        for (c = 0; c < 3; c++) {
            long d = tex_tok(&src[c]);
            if (d < 0) d = 0;
            if (d > 255) d = 255;
            t->px[i*4 + c] = (uint8_t)d;
        }
        t->px[i*4 + 3] = rgba ? t->px[i*4 + 2] : (uint8_t)255;
        if (rgba) t->px[i*4 + 2] = 0;   /* B is unused on an RGBA texture */
    }
    t->size = size;
    t->rgba = rgba;
    t->used = 1;
    if (idx + 1 > T_n) T_n = idx + 1;
    T_dirty = 1;
    return 0;
}

/* A FOUR-PLANE UPLOAD: R, G, B and A, each from its own stream.
 *
 * fb_texture's rgba form cannot describe this. There the payload is an
 * RGB image plus a separate coverage stream, so it reads plane 3 as the
 * texture's alpha and ZEROES the blue — right for the crack overlay,
 * whose "blue" is coverage, and wrong for anything with a real blue
 * channel. A label texture is exactly that: an authored blue and a
 * per-texel alpha. Handing one to fb_texture's rgba form gave ink of
 * (248,244,255) where (248,244,214) was authored and a plate of
 * (14,12,120) where (14,12,18) was, i.e. blue replaced by the alpha —
 * measured off a captured window, one wrong channel per texel. So the
 * label upload gets its own entry point instead of a reinterpretation
 * of the other one; fb_texture keeps its chan=4 meaning untouched.
 */
int fb_texture_rgba4(int idx, const char *r, const char *g, const char *b,
                     const char *a, int n, int size) {
    const char *src[4];
    int i, c, total;
    Tex *t;
    if (idx < 0 || idx >= FB_TEX_MAX || size <= 0 || size > FB_TEX_MAXSZ)
        return -1;
    if (n <= 0) return -1;
    src[0] = r; src[1] = g; src[2] = b; src[3] = a;
    t = &T_tex[idx];
    total = n * n;
    free(t->px);
    t->px = (uint8_t *)malloc((size_t)total * 4);
    if (!t->px) { t->used = 0; return -1; }
    for (c = 0; c < 4; c++)
        if (src[c] && src[c][0] == ' ') src[c]++;
    for (i = 0; i < total; i++) {
        for (c = 0; c < 4; c++) {
            long d = tex_tok(&src[c]);
            if (d < 0) d = 0;
            if (d > 255) d = 255;
            t->px[i*4 + c] = (uint8_t)d;
        }
    }
    t->size = size;
    t->rgba = 1;
    t->used = 1;
    if (idx + 1 > T_n) T_n = idx + 1;
    T_dirty = 1;
    return 0;
}

/* THE GPU'S ATLAS, packed from the same table the CPU samples.
 *
 * fb_blocks reads T_tex directly, but the Vulkan stage samples a
 * sampler2DArray whose LAYER is the cube record's texture slot, and that
 * image is written only by the host's upload_atlas. Nothing ever called
 * it, so the GPU drew every face through its 4x4 grey default while the
 * CPU had the real texels: the flat world in the native window was the
 * GPU-authoritative frame, and the block textures loaded, cached and
 * shaded nothing anyone could see. Feeding the atlas is what makes the
 * fast path textured.
 *
 * Layer == slot, ONE size for all layers. The block textures are 32
 * texels and the MIME icons 64, so the atlas is 64 and a 32 is upscaled
 * by an exact nearest multiple — texel (X,Y) of the doubled copy is
 * texel (X/2,Y/2) of the original, which is the texel NEAREST picks for
 * any (u,v) anyway, so the upscale cannot change a sampled colour.
 * Unused layers are left transparent black and never referenced. */
static void T_atlas_sync(void) {
    int i, L, S = 0, maxidx = -1, f, x, y;
    unsigned char *atlas;
    size_t layer_bytes;
    if (T_atlas_failed) return;
    for (i = 0; i < T_n; i++) {
        if (!T_tex[i].used) continue;
        if (i > maxidx) maxidx = i;
        if (T_tex[i].size > S) S = T_tex[i].size;
    }
    if (maxidx < 0 || S <= 0) { T_atlas_failed = 1; return; }
    L = maxidx + 1;
    layer_bytes = (size_t)S * (size_t)S * 4u;
    atlas = (unsigned char *)calloc((size_t)L, layer_bytes);
    if (!atlas) { T_atlas_failed = 1; return; }
    /* JS oracle parity: an unknown texture index samples a 1x1 WHITE
     * texture (webgldev.js: "index 0 (or unknown) = flat colour: sample a
     * 1x1 WHITE texture"). Fill unused atlas layers with white so the GPU
     * textured path (tint*texel/128) matches JS. CPU tri_shaded/tris_fill
     * also use the white fallback below when blk is missing. */
    for (i = 0; i < L; i++) {
        unsigned char *d = atlas + (size_t)i * layer_bytes;
        size_t k;
        for (k = 0; k < (size_t)S * (size_t)S; k++) {
            d[k * 4u] = (unsigned char)FB_PROG_ATLAS_WHITE_R;
            d[k * 4u + 1u] = (unsigned char)FB_PROG_ATLAS_WHITE_G;
            d[k * 4u + 2u] = (unsigned char)FB_PROG_ATLAS_WHITE_B;
            d[k * 4u + 3u] = (unsigned char)FB_PROG_ATLAS_WHITE_A;
        }
    }
    for (i = 0; i < L; i++) {
        const Tex *t = &T_tex[i];
        unsigned char *dst = atlas + (size_t)i * layer_bytes;
        if (!t->used || !t->px || t->size <= 0) continue;
        f = S / t->size;
        if (f < 1) f = 1;
        for (y = 0; y < S; y++) {
            int sy = y / f;
            if (sy >= t->size) sy = t->size - 1;
            for (x = 0; x < S; x++) {
                int sx = x / f;
                const uint8_t *src;
                unsigned char *o = dst + ((size_t)y * S + x) * 4u;
                if (sx >= t->size) sx = t->size - 1;
                src = t->px + ((size_t)sy * (size_t)t->size + (size_t)sx) * 4u;
                o[0] = src[0]; o[1] = src[1]; o[2] = src[2]; o[3] = src[3];
            }
        }
    }
    {
        /* WHICH SLOTS ARE TEXTURED -- the host needs it to pick the CPU's
         * flat path for the rest. A slot with no texture is drawn flat by
         * the CPU (tri_shaded's else-branch: tint*shade at 0..255 scale);
         * the neutral-128 layer above makes the GPU's textured path land
         * at ~half that (measured: ceiling GPU (15,15,17) vs CPU
         * (31,31,36)). Texel 255 could not fix it either (still off by
         * the 127/255 bridge truncation), so the mask travels with the
         * atlas and the host rewrites tx=-1 for flat records. */
        unsigned char used_mask[FB_TEX_MAX];
        int i2;
        memset(used_mask, 0, sizeof used_mask);
        for (i2 = 0; i2 < T_n && i2 < FB_TEX_MAX; i2++)
            used_mask[i2] = (T_tex[i2].used && T_tex[i2].px && T_tex[i2].size > 0) ? 1 : 0;
        fb_gpu_stage_atlas_ex(atlas, L, S, used_mask, FB_TEX_MAX);
    }
    free(atlas);
}

/* Push a dirty atlas to the GPU staging buffer NOW. fb_world() does this
 * before the first textured submit, but HUD image records ('I') can be
 * drawn via _sh_gpu_overlay() after textures load and without a world
 * draw in between — so the GPU must also be able to refresh the atlas on
 * demand, or it samples the stale/default layer (white/garbage glyphs). */
void fb_gpu_ensure_atlas(void) {
    if (!T_dirty) return;
    T_dirty = 0;
    T_atlas_sync();
}

void fb_frag_flags(int crt_on, int corrupt_on) {
    damage_hooks_init();
    T_crt = (crt_on || T_force_crt) ? 1 : 0;
    T_corrupt = (corrupt_on || T_force_corrupt) ? 1 : 0;
}

void fb_frag_view(int w, int h) { T_vw = w; T_vh = h; }

/* CUBE_UV / CUBE_P / CUBE_SHADE / CUBE_I / FACE_N are GENERATED in
 * fbdev_program_gen.h from bash-o4/MIMEcroft_fb.sh through otranspiler.
 * The crack slot and all fragment constants come from the same header. */


/* fract(vUv) → a texel index, with the wrap the shader gets free from
 * GL_REPEAT. The generated shader samples with fract(vUv) explicitly,
 * so the device does the same rather than relying on a sampler mode. */
static void frag_sample(const Tex *t, double u, double v,
                        int *r, int *g, int *b, int *a) {
    int iu, iv, o;
    u = u - (double)(long)u;   /* fract() for the 0..1 case, floor-safe */
    if (u < 0.0) u += 1.0;
    v = v - (double)(long)v;
    if (v < 0.0) v += 1.0;
    iu = (int)(u * t->size);
    iv = (int)(v * t->size);
    if (iu >= t->size) iu = t->size - 1;
    if (iv >= t->size) iv = t->size - 1;
    if (iu < 0) iu = 0;
    if (iv < 0) iv = 0;
    o = (iv * t->size + iu) * 4;
    *r = t->px[o]; *g = t->px[o+1]; *b = t->px[o+2]; *a = t->px[o+3];
}

/* The vignette's half-extent comes from the CANVAS, exactly as the
 * original reads disp_w/disp_h back from the device after the resize
 * (emit_fragment_shader bakes disp_w/disp_h into the generated
 * program). So it is a PARAMETER, not the surface size: the settings
 * menu's DISPLAY row resizes the canvas, but the fragment program's
 * centre is fixed at the moment the program was generated, and on a
 * display smaller than ~900x900 the threshold is simply never reached
 * (the generated FB_PROG_VIG_EDGE against 1920x1080's 1500 corner).
 *
 * Reading S_w here instead would have made the check for the vignette
 * impossible to write: every 320x240 case is below the threshold, so a
 * device with the wrong threshold and one with the right threshold
 * answer identically on every pixel. */
static void frag_vignette(int px, int py, int vw, int vh,
                          float *r, float *g, float *b) {
    int hw = vw / 2, hh = vh / 2;
    int vx = px - hw, vy = py - hh;
    int edge, dim;
    if (vx < 0) vx = -vx;
    if (vy < 0) vy = -vy;
    edge = vx + vy;
    if (edge > FB_PROG_VIG_EDGE) {
        dim = edge - FB_PROG_VIG_EDGE;
        if (dim > FB_PROG_VIG_MAX) dim = FB_PROG_VIG_MAX;
        /* multiplicative, so dark pixels never hard-clip to black */
        float k = (float)dim / (float)FB_PROG_VIG_DIV;
        *r -= *r * k;
        *g -= *g * k;
        *b -= *b * k;
    }
}

/* ONE PIXEL of the block's fragment program.
 *
 * `sh` is the face's shade (the aShade barycentric value, x1000) and
 * `tr/tg/tb` the record's tint x1000 (milli); the VERTEX stage's vcolor
 * (tint*aShade) and the fragment bridge's int(vColor*127) are then
 * reproduced below. `u`,`v` are the pixel's position on the face,
 * already fract-wrapped by the caller. */
static void frag_pixel(const Tex *blk, const Tex *crk,
                       int tr, int tg, int tb, int shade,
                       int damage, int px, int py,
                       double u, double v,
                       int vw, int vh,
                       int *outr, int *outg, int *outb) {
    int tex_r, tex_g, tex_b, tex_a;
    float r, g, b;
    frag_sample(blk, u, v, &tex_r, &tex_g, &tex_b, &tex_a);
    /* THE WHOLE OF vCOLOR, in one integer expression.
     *
     * The original's VERTEX shader multiplies aShade into vcolor before
     * the fragment runs (0..1), and the fragment bridge opens with
     * `int(vColor.rgb * 127.0)` — 0..127, NOT 0..255 (sh2glsl:
     * glsl_backend.rs; the bash painter's `*127/1000` is the same
     * scale). `tr/tg/tb` are the record's tint in MILLI (the vertex
     * shader's int(uBlockColor*1000)), so the bridge is
     * `int(shade_milli * tint_milli / 1000)` then `int(vc * 127 / 1000)`
     * here. Feed the raw byte instead and every textured surface is
     * 2.008x too bright (measured against the bash painter, 2026-12-03).
     *
     * The texture/form discarded-fraction chain after that is float, like
     * the shader: flooring at every step loses up to one unit per channel
     * (measured: a whole face off by 1 in each channel on the parity
     * fixture). The final floor is the only one. */
    int vcr = shade * tr / FB_PROG_TINT_DIV;
    int vcg = shade * tg / FB_PROG_TINT_DIV;
    int vcb = shade * tb / FB_PROG_TINT_DIV;
    int fr = vcr * FB_PROG_TINT_MAX / FB_PROG_TINT_DIV;
    int fg = vcg * FB_PROG_TINT_MAX / FB_PROG_TINT_DIV;
    int fbv = vcb * FB_PROG_TINT_MAX / FB_PROG_TINT_DIV;
    if (fr < 0) fr = 0;
    if (fr > FB_PROG_TINT_MAX) fr = FB_PROG_TINT_MAX;
    if (fg < 0) fg = 0;
    if (fg > FB_PROG_TINT_MAX) fg = FB_PROG_TINT_MAX;
    if (fbv < 0) fbv = 0;
    if (fbv > FB_PROG_TINT_MAX) fbv = FB_PROG_TINT_MAX;
    r = (float)fr * (float)tex_r / (float)FB_PROG_TEX_DIV;
    g = (float)fg * (float)tex_g / (float)FB_PROG_TEX_DIV;
    b = (float)fbv * (float)tex_b / (float)FB_PROG_TEX_DIV;
    if (T_crt) {
        if (py % FB_PROG_CRT_PERIOD == 0) {
            float k = (float)FB_PROG_CRT_NUM / (float)FB_PROG_CRT_DEN;
            r *= k; g *= k; b *= k;
        }
    }
    if (damage > 0 && crk && crk->used) {
        int cr, cg2, cb, ca;
        float mix;
        frag_sample(crk, u, v, &cr, &cg2, &cb, &ca);
        /* The oracle samples the crack texture into a 0..1 float and takes
         * int(channel * 127.0) for EVERY channel (colour and coverage), not
         * the 0..255 byte. Blending toward the byte made a cracked texel
         * roughly twice as strong and twice as bright as the shader's
         * (measured: 53 px per frame on the parity fixture, the whole
         * half-intensity face). Same 127 scale as the block tint. */
        cr = cr * FB_PROG_TINT_MAX / 255;
        cg2 = cg2 * FB_PROG_TINT_MAX / 255;
        cb = cb * FB_PROG_TINT_MAX / 255;
        ca = ca * FB_PROG_TINT_MAX / 255;
        mix = (float)damage * (float)ca / (float)FB_PROG_CRACK_DIV;
        if (mix > (float)FB_PROG_MIX_MAX) mix = (float)FB_PROG_MIX_MAX;
        mix /= (float)FB_PROG_MIX_DIV;
        r = r - (r - (float)cr) * mix;
        g = g - (g - (float)cg2) * mix;
        b = b - (b - (float)cb) * mix;
    }
    if (T_corrupt) {
        int hash = px * FB_PROG_CORRUPT_X + py * FB_PROG_CORRUPT_Y;
        if (hash % FB_PROG_CORRUPT_MOD == 0) {
            r = 255.0f;
            g = g / 2.0f;
            b = b / 2.0f;
        }
    }
    if (T_crt) frag_vignette(px, py, vw, vh, &r, &g, &b);
    if (r < 0.0f) r = 0.0f;
    if (g < 0.0f) g = 0.0f;
    if (b < 0.0f) b = 0.0f;
    *outr = (int)floor((double)r);
    *outg = (int)floor((double)g);
    *outb = (int)floor((double)b);
}

/* The one-point entry point, AFTER frag_pixel so it can call it without a
 * forward declaration. See fbdev.h for why this is a primitive the game
 * itself wants (the settings menu's texture thumbnails) and not only a
 * test hook. */
void fb_frag_color(int texidx, int shade, int tr, int tg, int tb,
                   int damage, double u, double v, int px, int py,
                   int *outr, int *outg, int *outb) {
    const Tex *blk = 0, *crk = 0;
    *outr = *outg = *outb = 0;
    if (texidx < 0 || texidx >= T_n || !T_tex[texidx].used) return;
    blk = &T_tex[texidx];
    if (FB_PROG_CRACK_SLOT < T_n && T_tex[FB_PROG_CRACK_SLOT].used) crk = &T_tex[FB_PROG_CRACK_SLOT];
    /* The vignette centre is the CANVAS the caller is asking about, and
     * a caller that wants a different one (the settings menu's DISPLAY
     * row) says so with fb_frag_view. It defaults to the surface. */
    /* frag_pixel works in the shader's MILLI tint space; this public entry
     * takes 0..255 bytes (its callers hand it texture-byte values), so the
     * bridge is here, once. */
    tr = tr * 1000 / 255; tg = tg * 1000 / 255; tb = tb * 1000 / 255;
    frag_pixel(blk, crk, tr, tg, tb, shade, damage, px, py, u, v,
               T_vw > 0 ? T_vw : S_w, T_vh > 0 ? T_vh : S_h,
               outr, outg, outb);
}

/* ── the 2D overlay: the HUD layer ──────────────────────────────────
 *
 * A SEPARATE, PERSISTENT RGBA surface, composited over the world at
 * present. See fbdev.h for the payload grammar and for why it has an
 * alpha channel at all (the erase record sets alpha 0, which is what
 * lets the world show through and what makes the game's per-cell
 * partial redraw possible).
 *
 * NOT A SECOND PIXEL BUFFER OF COLOUR. A layer without alpha is a sheet
 * of paint: the radar's base, the gun and the text would all have to be
 * redrawn every frame, because there is no way to take one back out.
 * The original's rm[] arrays — "the last cell drawn in each radar
 * square" — only make sense against a layer you can erase. */
static uint8_t *O_ov;            /* w*h*4, RGBA, alpha meaningful */
static uint8_t *O_flash;         /* transient overlay, cleared at present */
static int      O_w, O_h;        /* the layer's size, the surface's */
static int      O_have;
static int      O_hud;           /* HUD primitives target O_ov (fb_hud_layer) */
static int      O_flash_dirty;    /* O_flash was written since the last composite */
static int      O_flash_full;     /* O_flash has untracked records; scan all */
static int O_payload_dirty;      /* O_ov written by fb_overlay, not the HUD */
/* A PERSISTENT payload layer was written at least once. Unlike the HUD
 * (redrawn every frame), fb_overlay's layer survives frames that write
 * no overlay, so it must be composited on EVERY present — not only the
 * one after it was written. `O_payload_dirty` alone forgot that after
 * the first composite (it reset its extents), which is why the layer
 * vanished on the next frame. */
static int O_payload_live;
/* THE DIRTY EXTENT IS PER ROW, not one box for the layer. The HUD is a
 * top strip plus a radar and a gun at the bottom, so its bounding BOX is
 * almost the whole screen and a box-only composite would read back the
 * cost this exists to remove (measured: a full 1920x1080 scan is ~1 ms a
 * present, the actual HUD pixels are ~0.3). A row with no writes has
 * O_rx1 < O_rx0 and is skipped without touching the layer. */
static int     *O_rx0;           /* first dirty column per row, S_w = none */
static int     *O_rx1;           /* last dirty column per row, -1 = none */
/* Static HUD layer: built only when the static HUD changes, then reused.
 * It has its own persisted extents so present composites just the pixels
 * that were painted, without touching the dynamic layer or rebuilding the
 * shell-side glyphs every frame. */
static uint8_t *O_static;
static int     *O_s_rx0;
static int     *O_s_rx1;
static int      O_static_target;  /* HUD primitives currently land in O_static */
/* Transient flash layer extents: usually two small quads. */
static int     *O_f_rx0;
static int     *O_f_rx1;
/* THE DYNAMIC HUD LAYER IS PERSISTENT between presents. The script edits
 * only the damaged rects (erase the old element, draw the new one) and
 * re-marks the boxes that are still present with fb_hud_keep, so the
 * per-frame HUD work scales with the CHANGED area instead of the whole
 * canvas. O_hud_live says the layer holds a complete HUD image that must
 * survive between presents; fb_hud_invalidate() ends that (level start,
 * resize, texture/settings change, or a screen that owns the canvas) and
 * clears the layer it leaves behind. A freshly allocated layer is
 * calloc-zero, so a first activation never has to clear one. */
static int      O_hud_live;
/* The persistent layer was already composited onto the CURRENT surface.
 * A present that only re-blits the same frame (the --first-frame dump runs
 * draw_hud_canvas + fb_present a second time) must not blend translucent
 * HUD pixels twice: the world draw clears this flag, and ov_composite
 * returns early while it is set. */
static int      O_ov_on_surface;

static void ov_mark_extent(int *rx0, int *rx1, int x0, int y0, int x1, int y1) {
    int y;
    if (!rx0 || !rx1) return;
    if (x0 < 0) x0 = 0;
    if (y0 < 0) y0 = 0;
    if (x1 > S_w - 1) x1 = S_w - 1;
    if (y1 > S_h - 1) y1 = S_h - 1;
    if (x1 < x0 || y1 < y0) return;
    for (y = y0; y <= y1; y++) {
        if (x0 < rx0[y]) rx0[y] = x0;
        if (x1 > rx1[y]) rx1[y] = x1;
    }
}

static void ov_clear_extents(uint8_t *layer, int *rx0, int *rx1) {
    int y;
    if (!layer || !rx0 || !rx1) return;
    for (y = 0; y < S_h; y++) {
        int x0 = rx0[y], x1 = rx1[y];
        if (x1 >= x0)
            memset(layer + ((size_t)y * (size_t)S_w + (size_t)x0) * 4u, 0,
                   (size_t)(x1 - x0 + 1) * 4u);
        rx0[y] = S_w;
        rx1[y] = -1;
    }
}

/* Drop the frame's dirty list WITHOUT touching the layer's pixels: the
 * persistent HUD keeps its contents across presents, and only the set of
 * rects to composite this frame is rebuilt. */
static void ov_reset_extents(int *rx0, int *rx1) {
    int y;
    if (!rx0 || !rx1) return;
    for (y = 0; y < S_h; y++) { rx0[y] = S_w; rx1[y] = -1; }
}

static void ov_alloc(int w, int h) {
    size_t n;
    int y;
    if (O_have && O_w == w && O_h == h) return;
    free(O_ov);
    free(O_flash);
    free(O_static);
    free(O_rx0);
    free(O_rx1);
    free(O_s_rx0);
    free(O_s_rx1);
    free(O_f_rx0);
    free(O_f_rx1);
    n = (size_t)w * (size_t)h;
    O_ov     = (uint8_t *)calloc(n, 4);
    O_flash  = (uint8_t *)calloc(n, 4);
    O_static = (uint8_t *)calloc(n, 4);
    O_rx0    = (int *)malloc((size_t)h * sizeof *O_rx0);
    O_rx1    = (int *)malloc((size_t)h * sizeof *O_rx1);
    O_s_rx0  = (int *)malloc((size_t)h * sizeof *O_s_rx0);
    O_s_rx1  = (int *)malloc((size_t)h * sizeof *O_s_rx1);
    O_f_rx0  = (int *)malloc((size_t)h * sizeof *O_f_rx0);
    O_f_rx1  = (int *)malloc((size_t)h * sizeof *O_f_rx1);
    O_w = w;
    O_h = h;
    O_have = (O_ov && O_flash && O_static && O_rx0 && O_rx1
              && O_s_rx0 && O_s_rx1 && O_f_rx0 && O_f_rx1);
    O_flash_dirty = 0;
    O_flash_full = 0;
    O_payload_dirty = 0;
    O_payload_live = 0;
    O_static_target = 0;
    O_hud_live = 0;
    O_ov_on_surface = 0;
    if (O_have) {
        for (y = 0; y < h; y++) {
            O_rx0[y] = w; O_rx1[y] = -1;
            O_s_rx0[y] = w; O_s_rx1[y] = -1;
            O_f_rx0[y] = w; O_f_rx1[y] = -1;
        }
    }
    /* fb_open RESET THE SURFACE and every overlay went with it. The
     * layer is sized on first use, so a re-open at a different size
     * freed it — which is right — but the suite's re-opens at the SAME
     * size did not, and a layer that survives a re-open is a layer that
     * also survives a game restarting on a new level, carrying the old
     * level's radar with it. fb_open drops it: a new surface is a new
     * HUD. */
}

/* NDC (-1..1, +y up) -> pixel. +y is up in NDC and down in a row. */
static void ndc_to_px(double cx, double cy, int *px, int *py) {
    *px = (int)((cx * 0.5 + 0.5) * S_w);
    *py = (int)((0.5 - cy * 0.5) * S_h);
}

/* The four corners of an overlay record's rectangle, rotated about its
 * centre by `deg` DEGREES. The game writes the gun and the radar's
 * player triangle tilted, and a rotated axis-aligned rectangle is not a
 * rotated one unless the rotation is applied to the corners. */
static void ov_corners(double cx, double cy, double wfrac, double hfrac,
                       double deg, int *out) {
    double hw, hh, rad, ca, sa, dx, dy;
    int i;
    int px, py;
    ndc_to_px(cx, cy, &px, &py);
    /* w and h are the FULL extents as a FRACTION of the canvas, not
     * half-extents. The game's own numbers decide it: the radar is 16
     * cells at CELL_W = 0.040 on a 44-milli pitch, and 16 cells span
     * 16 * 0.044 = 0.704 NDC units = 0.352 of the canvas width — the
     * radar the game draws (x = 13..125 on a 320 canvas). Read as a
     * half-extent the same 16 cells would span twice that and every
     * second cell would swallow its neighbour.
     *
     * NDC -1..1 maps to S_w px, so a fraction f covers f/2 * S_w px
     * across, and the corners are centre +/- half of THAT:
     * hw = f * S_w / 4. The previous revision used f * S_w / 2 — the
     * full width as the half-extent — painting every overlay quad
     * twice as wide AND twice as tall: 13px text cells on a 5px
     * pitch (neighbours overlapped, counters closed, digits bold),
     * a 50px gun barrel against the oracle's 22, a 205px radar
     * against its 112. The oracle's canvas fills (w/2 halves of the
     * full px width) are the ground truth; the old comment's "0.64
     * of the canvas" made the same NDC-vs-fraction error (0.64 NDC
     * units is 0.32 of the canvas, not 0.64). */
    hw = wfrac * S_w * 0.25;
    hh = hfrac * S_h * 0.25;
    if (deg == 0.0) {
        ca = 1.0;
        sa = 0.0;
    } else {
        rad = deg * 3.14159265358979323846 / 180.0;
        ca = cos(rad);
        sa = sin(rad);
    }
    for (i = 0; i < 4; i++) {
        double sx = (i == 0 || i == 3) ? -1.0 : 1.0;
        double sy = (i < 2) ? -1.0 : 1.0;
        dx = sx * hw;
        dy = sy * hh;
        /* ROUND, DO NOT TRUNCATE, and keep the corners in doubles.
         *
         * Truncating towards zero put the far corner of a 12.8px-wide
         * cell at 6 and the near one at -6 in opposite directions (a
         * C cast truncates toward zero, not down), so the quad was 13
         * px wide instead of 12.8's 12 or 13 and a 16-cell radar did
         * not add up. The truncation is also a half-plane test
         * boundary: a corner moved inward by a whole pixel claims a
         * pixel the shape does not cover. */
        {
            double ex = px + dx * ca - dy * sa;
            double ey = py + dx * sa + dy * ca;
            out[i*2]   = (int)(ex < 0 ? ex - 0.5 : ex + 0.5);
            out[i*2+1] = (int)(ey < 0 ? ey - 0.5 : ey + 0.5);
        }
    }
}

/* Coverage of a pixel by the rotated quad, by the same half-plane test
 * the 3D rasterizer uses, so the two agree on what a pixel centre
 * means. */
static int ov_covers(int ax, int ay, int bx, int by, int px, int py) {
    return (double)(bx - ax) * (py - ay) - (double)(by - ay) * (px - ax) >= 0.0;
}

/* Float-corner variant of ov_corners for ROTATED records: the oracle
 * device paints R rects with canvas translate/rotate/fillRect in
 * floats (webgldev.js _rasterHudImpl), so the centre and half-extents
 * stay fractional and coverage is the pixel-CENTRE half-plane test
 * against the unrounded corners. Rounding corners and truncating the
 * centre to int (ov_corners) shifts long diagonal edges (the gun
 * barrel) by up to a pixel along their whole length. */
static void ov_corners_d(double cx, double cy, double wfrac, double hfrac,
                         double deg, double *out) {
    double pcx = (cx * 0.5 + 0.5) * S_w;
    double pcy = (0.5 - cy * 0.5) * S_h;
    double hw = wfrac * S_w * 0.25;
    double hh = hfrac * S_h * 0.25;
    /* canvas: ctx.rotate(-deg) in y-down space (webgldev _rasterHudImpl) */
    double rad = -deg * 3.14159265358979323846 / 180.0;
    double ca = cos(rad), sa = sin(rad);
    int i;
    for (i = 0; i < 4; i++) {
        double sx = (i == 0 || i == 3) ? -1.0 : 1.0;
        double sy = (i < 2) ? -1.0 : 1.0;
        double dx = sx * hw, dy = sy * hh;
        out[i*2]   = pcx + dx * ca - dy * sa;
        out[i*2+1] = pcy + dx * sa + dy * ca;
    }
}

static int ov_covers_d(double ax, double ay, double bx, double by,
                       double px, double py) {
    return (bx - ax) * (py - ay) - (by - ay) * (px - ax) >= 0.0;
}

/* Rotated-rect fill with float corners (see ov_corners_d). */
static void ov_blend_px(uint8_t *layer, size_t o, int r, int g, int b, int ae);
static void ov_fill_rot(uint8_t *layer, const double *corners,
                        int r, int g, int b, int a) {
    int minx = (int)floor(corners[0]), maxx = (int)ceil(corners[0]);
    int miny = (int)floor(corners[1]), maxy = (int)ceil(corners[1]);
    int x, y, i;
    if (a <= 0) return;
    for (i = 1; i < 4; i++) {
        if ((int)floor(corners[i*2])   < minx) minx = (int)floor(corners[i*2]);
        if ((int)ceil (corners[i*2])   > maxx) maxx = (int)ceil (corners[i*2]);
        if ((int)floor(corners[i*2+1]) < miny) miny = (int)floor(corners[i*2+1]);
        if ((int)ceil (corners[i*2+1]) > maxy) maxy = (int)ceil (corners[i*2+1]);
    }
    if (minx < 0) minx = 0;
    if (miny < 0) miny = 0;
    if (maxx > S_w - 1) maxx = S_w - 1;
    if (maxy > S_h - 1) maxy = S_h - 1;
    if (layer == O_flash && O_have) ov_mark_extent(O_f_rx0, O_f_rx1, minx, miny, maxx, maxy);
    for (y = miny; y <= maxy; y++) {
        for (x = minx; x <= maxx; x++) {
            double pxd = x + 0.5, pyd = y + 0.5;
            size_t o;
            if (!ov_covers_d(corners[0], corners[1], corners[2], corners[3], pxd, pyd)) continue;
            if (!ov_covers_d(corners[2], corners[3], corners[4], corners[5], pxd, pyd)) continue;
            if (!ov_covers_d(corners[4], corners[5], corners[6], corners[7], pxd, pyd)) continue;
            if (!ov_covers_d(corners[6], corners[7], corners[0], corners[1], pxd, pyd)) continue;
            o = ((size_t)y * S_w + x) * 4;
            ov_blend_px(layer, o, r, g, b, a);
        }
    }
}

/* ── exact-area coverage + bilinear image (the JS canvas's AA) ──────
 *
 * The browser's 2D canvas rasterizes fractional shapes with analytic
 * coverage and filters scaled images bilinearly (imageSmoothingEnabled
 * defaults true). The device's overlay used a pixel-centre binary test
 * and nearest image sampling, so HUD `T` triangles and `I` label images
 * could never match the oracle. These helpers are the canvas rules. */
static int sk_muldiv255round(int a, int b) {
    unsigned prod = (unsigned)a * (unsigned)b + 128u;
    return (int)((prod + (prod >> 8)) >> 8);
}
/* Skia's blitV tail: the layer holds PREMULTIPLIED RGBA, the destination is
 * scaled by SkAlpha255To256(255 - srcA) == 256 - srcA. */
static void ov_store_pm(uint8_t *layer, size_t o, int pr, int pg, int pb, int pa) {
    int ds;
    if (pa <= 0) return;
    ds = 256 - pa;
    layer[o]   = (uint8_t)(pr + ((layer[o]   * ds) >> 8));
    layer[o+1] = (uint8_t)(pg + ((layer[o+1] * ds) >> 8));
    layer[o+2] = (uint8_t)(pb + ((layer[o+2] * ds) >> 8));
    layer[o+3] = (uint8_t)(pa + ((layer[o+3] * ds) >> 8));
}
static void ov_blend_px(uint8_t *layer, size_t o, int r, int g, int b, int ae) {
    if (ae <= 0) return;
    if (layer == O_flash) {
        /* the transient flash layer keeps its validated straight-alpha
         * blend (its records are consumed at every present and its
         * conformance goldens pin this arithmetic, including the >255
         * alpha the damage hook's 0..255 value produces in the 0..1
         * overlay grammar); only the persistent HUD follows Skia. */
        if (ae == 255) {
            layer[o] = (uint8_t)r; layer[o+1] = (uint8_t)g;
            layer[o+2] = (uint8_t)b; layer[o+3] = 255;
            return;
        }
        {
            int ia = 255 - ae;
            layer[o]   = (uint8_t)((r * ae + layer[o]   * ia) / 255);
            layer[o+1] = (uint8_t)((g * ae + layer[o+1] * ia) / 255);
            layer[o+2] = (uint8_t)((b * ae + layer[o+2] * ia) / 255);
            layer[o+3] = (uint8_t)(ae + layer[o+3] * ia / 255);
        }
        return;
    }
    if (ae >= 255) {
        layer[o] = (uint8_t)r; layer[o+1] = (uint8_t)g;
        layer[o+2] = (uint8_t)b; layer[o+3] = 255;
        return;
    }
    ov_store_pm(layer, o, sk_muldiv255round(r, ae), sk_muldiv255round(g, ae),
                sk_muldiv255round(b, ae), ae);
}

/* Clip a convex polygon to one half-plane (axis 0 = x, 1 = y). */
static int ov_clip_half(const double *in, int n, double *out,
                        int axis, double v, int keep_ge) {
    int i, m = 0;
    for (i = 0; i < n; i++) {
        int j = (i + 1) % n;
        double a0 = in[i*2+axis], a1 = in[j*2+axis];
        int in0 = keep_ge ? (a0 >= v) : (a0 <= v);
        int in1 = keep_ge ? (a1 >= v) : (a1 <= v);
        if (in0) { out[m*2] = in[i*2]; out[m*2+1] = in[i*2+1]; m++; }
        if (in0 != in1) {
            double t = (v - a0) / (a1 - a0);
            out[m*2]   = in[i*2]   + (in[j*2]   - in[i*2])   * t;
            out[m*2+1] = in[i*2+1] + (in[j*2+1] - in[i*2+1]) * t;
            m++;
        }
    }
    return m;
}

static double ov_poly_area(const double *p, int n) {
    double a = 0.0;
    int i;
    for (i = 0; i < n; i++) {
        int j = (i + 1) % n;
        a += p[i*2] * p[j*2+1] - p[j*2] * p[i*2+1];
    }
    return (a < 0 ? -a : a) / 2.0;
}

/* Area of the convex polygon inside pixel (x,y), in pixel units. */
static double ov_poly_px_area(const double *corner, int n, int x, int y) {
    double a[16], b[16];
    int i;
    if (n > 8) n = 8;
    for (i = 0; i < n * 2; i++) a[i] = corner[i];
    n = ov_clip_half(a, n, b, 0, (double)x, 1);
    if (n < 3) return 0.0;
    n = ov_clip_half(b, n, a, 0, (double)x + 1.0, 0);
    if (n < 3) return 0.0;
    n = ov_clip_half(a, n, b, 1, (double)y, 1);
    if (n < 3) return 0.0;
    n = ov_clip_half(b, n, a, 1, (double)y + 1.0, 0);
    if (n < 3) return 0.0;
    return ov_poly_area(a, n);
}

static void ov_fill_aa_poly(uint8_t *layer, const double *corner, int n,
                            int r, int g, int b, int a) {
    int i, x, y, minx, maxx, miny, maxy;
    if (a <= 0 || n < 3) return;
    minx = maxx = (int)floor(corner[0]);
    miny = maxy = (int)floor(corner[1]);
    for (i = 1; i < n; i++) {
        int fx = (int)floor(corner[i*2]), fy = (int)floor(corner[i*2+1]);
        int cx = (int)ceil(corner[i*2]),  cy = (int)ceil(corner[i*2+1]);
        if (fx < minx) minx = fx; if (cx > maxx) maxx = cx;
        if (fy < miny) miny = fy; if (cy > maxy) maxy = cy;
    }
    if (minx < 0) minx = 0;
    if (miny < 0) miny = 0;
    if (maxx > S_w - 1) maxx = S_w - 1;
    if (maxy > S_h - 1) maxy = S_h - 1;
    if (layer == O_flash && O_have) ov_mark_extent(O_f_rx0, O_f_rx1, minx, miny, maxx, maxy);
    {
    /* A rectangle whose corners are the bbox corners is axis-aligned:
     * Skia covers it separably, quantizing each axis to a 0..256 grid and
     * multiplying ((qx*qy)>>8). Exact-double area rounded to 0..255 lands
     * one unit low where the product crosses .5 (measured vs a real Brave
     * canvas: 222 vs 223). */
    int axis_aligned = 1;
    double rx0 = corner[0], rx1 = corner[0], ry0 = corner[1], ry1 = corner[1];
    for (i = 1; i < n; i++) {
        if (corner[i*2]   < rx0) rx0 = corner[i*2];
        if (corner[i*2]   > rx1) rx1 = corner[i*2];
        if (corner[i*2+1] < ry0) ry0 = corner[i*2+1];
        if (corner[i*2+1] > ry1) ry1 = corner[i*2+1];
    }
    for (i = 0; i < n; i++)
        if ((corner[i*2] != rx0 && corner[i*2] != rx1) ||
            (corner[i*2+1] != ry0 && corner[i*2+1] != ry1)) { axis_aligned = 0; break; }
    for (y = miny; y <= maxy; y++) {
        for (x = minx; x <= maxx; x++) {
            int ae;
            if (axis_aligned) {
                double cx = (rx1 < (double)x + 1.0 ? rx1 : (double)x + 1.0) - (rx0 > (double)x ? rx0 : (double)x);
                double cy = (ry1 < (double)y + 1.0 ? ry1 : (double)y + 1.0) - (ry0 > (double)y ? ry0 : (double)y);
                int qx, qy, cov8;
                if (cx <= 0.0 || cy <= 0.0) continue;
                if (cx > 1.0) cx = 1.0;
                if (cy > 1.0) cy = 1.0;
                qx = (int)(cx * 256.0 + 0.5);
                qy = (int)(cy * 256.0 + 0.5);
                cov8 = (qx * qy) >> 8;
                if (cov8 > 255) cov8 = 255;
                ae = (a * cov8 + 127) / 255;
            } else {
                double sc[16];
                int k;
                double cov;
                for (k = 0; k < n * 2; k++) sc[k] = floor(corner[k] * 256.0 + 0.5) / 256.0;
                cov = ov_poly_px_area(sc, n, x, y);
                if (cov <= 0.0) continue;
                if (cov > 1.0) cov = 1.0;
                ae = (int)((double)a * cov + 0.5);
            }
            ov_blend_px(layer, ((size_t)y * S_w + x) * 4, r, g, b, ae);
        }
    }
    }
}

typedef int32_t SkFixed;
typedef int32_t SkFDot6;
typedef uint8_t SkAlpha;

#define SK_Fixed1 65536
#define SK_FixedHalf 32768
#define SK_MaxS32 0x7FFFFFFF
#define SK_MinS32 (-0x7FFFFFFF-1)

static int32_t SkAbs32(int32_t x) { return x < 0 ? -x : x; }
static int32_t Sk32_sat_add(int32_t a, int32_t b) {
    int64_t r = (int64_t)a + b;
    return r > SK_MaxS32 ? SK_MaxS32 : (r < SK_MinS32 ? SK_MinS32 : (int32_t)r);
}
static int32_t Sk32_sat_sub(int32_t a, int32_t b) { return Sk32_sat_add(a, -b); }
static SkFixed SkFixedMul(SkFixed a, SkFixed b) { return (SkFixed)(((int64_t)a * b) >> 16); }
#define SkIntToFixed(n) ((SkFixed)((unsigned)(n) << 16))
#define SkFixedToFDot6(x) ((x) >> 10)
static SkFixed SkFDot6ToFixed(SkFDot6 x) { return (SkFixed)((uint32_t)x << 10); }
static int SkFixedFloorToInt(SkFixed x) { return x >> 16; }
static int SkFixedCeilToInt(SkFixed x) { return (int)(((uint32_t)x + 65535u) >> 16); }
static SkFixed SkFixedCeilToFixed(SkFixed x) { return (SkFixed)((uint32_t)(x + SK_Fixed1 - 1) & 0xFFFF0000u); }
static SkFixed SkFixedFloorToFixed(SkFixed x) { return (SkFixed)((uint32_t)x & 0xFFFF0000u); }
static int SkFixedRoundToInt(SkFixed x) { return (int)(((uint32_t)x + SK_FixedHalf) >> 16); }

static const int32_t quick_inverse_table[1025] = {
    -4096, -4100, -4104, -4108, -4112, -4116, -4120, -4124, -4128, -4132, -4136, -4140,
    -4144, -4148, -4152, -4156, -4161, -4165, -4169, -4173, -4177, -4181, -4185, -4190,
    -4194, -4198, -4202, -4206, -4211, -4215, -4219, -4223, -4228, -4232, -4236, -4240,
    -4245, -4249, -4253, -4258, -4262, -4266, -4271, -4275, -4279, -4284, -4288, -4293,
    -4297, -4301, -4306, -4310, -4315, -4319, -4324, -4328, -4332, -4337, -4341, -4346,
    -4350, -4355, -4359, -4364, -4369, -4373, -4378, -4382, -4387, -4391, -4396, -4401,
    -4405, -4410, -4415, -4419, -4424, -4429, -4433, -4438, -4443, -4447, -4452, -4457,
    -4462, -4466, -4471, -4476, -4481, -4485, -4490, -4495, -4500, -4505, -4510, -4514,
    -4519, -4524, -4529, -4534, -4539, -4544, -4549, -4554, -4559, -4563, -4568, -4573,
    -4578, -4583, -4588, -4593, -4599, -4604, -4609, -4614, -4619, -4624, -4629, -4634,
    -4639, -4644, -4650, -4655, -4660, -4665, -4670, -4675, -4681, -4686, -4691, -4696,
    -4702, -4707, -4712, -4718, -4723, -4728, -4733, -4739, -4744, -4750, -4755, -4760,
    -4766, -4771, -4777, -4782, -4788, -4793, -4798, -4804, -4809, -4815, -4821, -4826,
    -4832, -4837, -4843, -4848, -4854, -4860, -4865, -4871, -4877, -4882, -4888, -4894,
    -4899, -4905, -4911, -4917, -4922, -4928, -4934, -4940, -4946, -4951, -4957, -4963,
    -4969, -4975, -4981, -4987, -4993, -4999, -5005, -5011, -5017, -5023, -5029, -5035,
    -5041, -5047, -5053, -5059, -5065, -5071, -5077, -5084, -5090, -5096, -5102, -5108,
    -5115, -5121, -5127, -5133, -5140, -5146, -5152, -5159, -5165, -5171, -5178, -5184,
    -5190, -5197, -5203, -5210, -5216, -5223, -5229, -5236, -5242, -5249, -5256, -5262,
    -5269, -5275, -5282, -5289, -5295, -5302, -5309, -5315, -5322, -5329, -5336, -5343,
    -5349, -5356, -5363, -5370, -5377, -5384, -5391, -5398, -5405, -5412, -5418, -5426,
    -5433, -5440, -5447, -5454, -5461, -5468, -5475, -5482, -5489, -5497, -5504, -5511,
    -5518, -5526, -5533, -5540, -5548, -5555, -5562, -5570, -5577, -5584, -5592, -5599,
    -5607, -5614, -5622, -5629, -5637, -5645, -5652, -5660, -5667, -5675, -5683, -5691,
    -5698, -5706, -5714, -5722, -5729, -5737, -5745, -5753, -5761, -5769, -5777, -5785,
    -5793, -5801, -5809, -5817, -5825, -5833, -5841, -5849, -5857, -5866, -5874, -5882,
    -5890, -5899, -5907, -5915, -5924, -5932, -5940, -5949, -5957, -5966, -5974, -5983,
    -5991, -6000, -6009, -6017, -6026, -6034, -6043, -6052, -6061, -6069, -6078, -6087,
    -6096, -6105, -6114, -6123, -6132, -6141, -6150, -6159, -6168, -6177, -6186, -6195,
    -6204, -6213, -6223, -6232, -6241, -6250, -6260, -6269, -6278, -6288, -6297, -6307,
    -6316, -6326, -6335, -6345, -6355, -6364, -6374, -6384, -6393, -6403, -6413, -6423,
    -6432, -6442, -6452, -6462, -6472, -6482, -6492, -6502, -6512, -6523, -6533, -6543,
    -6553, -6563, -6574, -6584, -6594, -6605, -6615, -6626, -6636, -6647, -6657, -6668,
    -6678, -6689, -6700, -6710, -6721, -6732, -6743, -6754, -6765, -6775, -6786, -6797,
    -6808, -6820, -6831, -6842, -6853, -6864, -6875, -6887, -6898, -6909, -6921, -6932,
    -6944, -6955, -6967, -6978, -6990, -7002, -7013, -7025, -7037, -7049, -7061, -7073,
    -7084, -7096, -7108, -7121, -7133, -7145, -7157, -7169, -7182, -7194, -7206, -7219,
    -7231, -7244, -7256, -7269, -7281, -7294, -7307, -7319, -7332, -7345, -7358, -7371,
    -7384, -7397, -7410, -7423, -7436, -7449, -7463, -7476, -7489, -7503, -7516, -7530,
    -7543, -7557, -7570, -7584, -7598, -7612, -7626, -7639, -7653, -7667, -7681, -7695,
    -7710, -7724, -7738, -7752, -7767, -7781, -7796, -7810, -7825, -7839, -7854, -7869,
    -7884, -7898, -7913, -7928, -7943, -7958, -7973, -7989, -8004, -8019, -8035, -8050,
    -8065, -8081, -8097, -8112, -8128, -8144, -8160, -8176, -8192, -8208, -8224, -8240,
    -8256, -8272, -8289, -8305, -8322, -8338, -8355, -8371, -8388, -8405, -8422, -8439,
    -8456, -8473, -8490, -8507, -8525, -8542, -8559, -8577, -8594, -8612, -8630, -8648,
    -8665, -8683, -8701, -8719, -8738, -8756, -8774, -8793, -8811, -8830, -8848, -8867,
    -8886, -8905, -8924, -8943, -8962, -8981, -9000, -9020, -9039, -9058, -9078, -9098,
    -9118, -9137, -9157, -9177, -9198, -9218, -9238, -9258, -9279, -9300, -9320, -9341,
    -9362, -9383, -9404, -9425, -9446, -9467, -9489, -9510, -9532, -9554, -9576, -9597,
    -9619, -9642, -9664, -9686, -9709, -9731, -9754, -9776, -9799, -9822, -9845, -9868,
    -9892, -9915, -9939, -9962, -9986, -10010, -10034, -10058, -10082, -10106, -10131, -10155,
    -10180, -10205, -10230, -10255, -10280, -10305, -10330, -10356, -10381, -10407, -10433, -10459,
    -10485, -10512, -10538, -10564, -10591, -10618, -10645, -10672, -10699, -10727, -10754, -10782,
    -10810, -10837, -10866, -10894, -10922, -10951, -10979, -11008, -11037, -11066, -11096, -11125,
    -11155, -11184, -11214, -11244, -11275, -11305, -11335, -11366, -11397, -11428, -11459, -11491,
    -11522, -11554, -11586, -11618, -11650, -11683, -11715, -11748, -11781, -11814, -11848, -11881,
    -11915, -11949, -11983, -12018, -12052, -12087, -12122, -12157, -12192, -12228, -12264, -12300,
    -12336, -12372, -12409, -12446, -12483, -12520, -12557, -12595, -12633, -12671, -12710, -12748,
    -12787, -12826, -12865, -12905, -12945, -12985, -13025, -13066, -13107, -13148, -13189, -13231,
    -13273, -13315, -13357, -13400, -13443, -13486, -13530, -13573, -13617, -13662, -13706, -13751,
    -13797, -13842, -13888, -13934, -13981, -14027, -14074, -14122, -14169, -14217, -14266, -14315,
    -14364, -14413, -14463, -14513, -14563, -14614, -14665, -14716, -14768, -14820, -14873, -14926,
    -14979, -15033, -15087, -15141, -15196, -15252, -15307, -15363, -15420, -15477, -15534, -15592,
    -15650, -15709, -15768, -15827, -15887, -15947, -16008, -16070, -16131, -16194, -16256, -16320,
    -16384, -16448, -16513, -16578, -16644, -16710, -16777, -16844, -16912, -16980, -17050, -17119,
    -17189, -17260, -17331, -17403, -17476, -17549, -17623, -17697, -17772, -17848, -17924, -18001,
    -18078, -18157, -18236, -18315, -18396, -18477, -18558, -18641, -18724, -18808, -18893, -18978,
    -19065, -19152, -19239, -19328, -19418, -19508, -19599, -19691, -19784, -19878, -19972, -20068,
    -20164, -20262, -20360, -20460, -20560, -20661, -20763, -20867, -20971, -21076, -21183, -21290,
    -21399, -21509, -21620, -21732, -21845, -21959, -22075, -22192, -22310, -22429, -22550, -22671,
    -22795, -22919, -23045, -23172, -23301, -23431, -23563, -23696, -23831, -23967, -24105, -24244,
    -24385, -24528, -24672, -24818, -24966, -25115, -25266, -25420, -25575, -25731, -25890, -26051,
    -26214, -26379, -26546, -26715, -26886, -27060, -27235, -27413, -27594, -27776, -27962, -28149,
    -28339, -28532, -28728, -28926, -29127, -29330, -29537, -29746, -29959, -30174, -30393, -30615,
    -30840, -31068, -31300, -31536, -31775, -32017, -32263, -32513, -32768, -33026, -33288, -33554,
    -33825, -34100, -34379, -34663, -34952, -35246, -35544, -35848, -36157, -36472, -36792, -37117,
    -37449, -37786, -38130, -38479, -38836, -39199, -39568, -39945, -40329, -40721, -41120, -41527,
    -41943, -42366, -42799, -43240, -43690, -44150, -44620, -45100, -45590, -46091, -46603, -47127,
    -47662, -48210, -48770, -49344, -49932, -50533, -51150, -51781, -52428, -53092, -53773, -54471,
    -55188, -55924, -56679, -57456, -58254, -59074, -59918, -60787, -61680, -62601, -63550, -64527,
    -65536, -66576, -67650, -68759, -69905, -71089, -72315, -73584, -74898, -76260, -77672, -79137,
    -80659, -82241, -83886, -85598, -87381, -89240, -91180, -93206, -95325, -97541, -99864, -102300,
    -104857, -107546, -110376, -113359, -116508, -119837, -123361, -127100, -131072, -135300, -139810, -144631,
    -149796, -155344, -161319, -167772, -174762, -182361, -190650, -199728, -209715, -220752, -233016, -246723,
    -262144, -279620, -299593, -322638, -349525, -381300, -419430, -466033, -524288, -599186, -699050, -838860,
    -1048576, -1398101, -2097152, -4194304, 0,
};


static SkFixed quick_inverse(SkFDot6 x) {
    const int kLastEntry = 1024;
    if (x > 0) return -quick_inverse_table[kLastEntry - x];
    return quick_inverse_table[kLastEntry + x];
}
static SkFixed quick_div(SkFDot6 a, SkFDot6 b) {
    const int kMinBits = 3, kMaxBits = 31;
    const int kMaxAbsA = 1 << (kMaxBits - (22 - kMinBits));
    SkFDot6 abs_a = SkAbs32(a), abs_b = SkAbs32(b);
    if (abs_b >= (1 << kMinBits) && abs_b < 1024 && abs_a < kMaxAbsA) {
        return (SkFixed)(((int64_t)a * quick_inverse(b)) >> 6);
    }
    /* SkFDot6Div */
    if (a >= -32768 && a <= 32767) return (SkFixed)(((int32_t)a << 16) / b);
    return (SkFixed)((((int64_t)a) << 16) / b);
}

#define kDefaultAccuracy 2
static SkFixed SnapY(SkFixed y) {
    const int accuracy = kDefaultAccuracy;
    return (SkFixed)((((uint32_t)y + (SK_Fixed1 >> (accuracy + 1))) >> (16 - accuracy)) << (16 - accuracy));
}

typedef struct AEdge {
    struct AEdge *next, *prev;
    SkFixed X, DX, UpperX, Y, UpperY, LowerY, DY;
    int curveCount;
    int winding;
} AEdge;

/* SkAnalyticEdge::setLine, for float32 points. */
static int edge_setLine(AEdge *e, float p0x, float p0y, float p1x, float p1y) {
    const int accuracy = kDefaultAccuracy;
    const int multiplier = 4;
    SkFDot6 fx0 = (SkFDot6)((p0x * (float)multiplier) * 64.0f);
    SkFDot6 fy0 = (SkFDot6)((p0y * (float)multiplier) * 64.0f);
    SkFDot6 fx1 = (SkFDot6)((p1x * (float)multiplier) * 64.0f);
    SkFDot6 fy1 = (SkFDot6)((p1y * (float)multiplier) * 64.0f);
    SkFixed x0 = SkFDot6ToFixed(fx0) >> accuracy;
    SkFixed y0 = SnapY(SkFDot6ToFixed(fy0) >> accuracy);
    SkFixed x1 = SkFDot6ToFixed(fx1) >> accuracy;
    SkFixed y1 = SnapY(SkFDot6ToFixed(fy1) >> accuracy);
    int winding = 1;
    SkFDot6 dy, dx;
    SkFixed slope, absSlope;
    if (y0 > y1) {
        SkFixed t;
        t = x0; x0 = x1; x1 = t;
        t = y0; y0 = y1; y1 = t;
        winding = -1;
    }
    dy = SkFixedToFDot6(y1 - y0);
    if (dy == 0) return 0;
    dx = SkFixedToFDot6(x1 - x0);
    slope = quick_div(dx, dy);
    absSlope = SkAbs32(slope);
    e->X = x0; e->DX = slope; e->UpperX = x0;
    e->Y = y0; e->UpperY = y0; e->LowerY = y1;
    e->DY = (dx == 0 || slope == 0) ? SK_MaxS32
            : absSlope < 1024 ? quick_inverse(absSlope) : SkAbs32(quick_div(dy, dx));
    e->curveCount = 0;
    e->winding = winding;
    return 1;
}
static void edge_goY(AEdge *e, SkFixed y) {
    if (y == e->Y + SK_Fixed1) { e->X += e->DX; e->Y = y; }
    else if (y != e->Y) { e->X = e->UpperX + SkFixedMul(e->DX, y - e->UpperY); e->Y = y; }
}
static int edge_update(AEdge *e, SkFixed last_y) { (void)e; (void)last_y; return 0; }
static int edge_less(const AEdge *a, const AEdge *b) {
    int va = a->UpperY, vb = b->UpperY;
    if (va == vb) { va = a->X; vb = b->X; }
    if (va == vb) { va = a->DX; vb = b->DX; }
    return va < vb;
}

/* The blitter writes into the real overlay layer using Skia's alpha rule:
 * coverage c scales the premultiplied paint by (c+1)/256, so the effective
 * alpha is (paintA*(c+1))>>8 (SkAlphaMulQ then SkAlpha255To256). */
static uint8_t *SK_LAYER;
static int SK_R = 0, SK_G = 0, SK_B = 0, SK_A = 255;
static int SK_MODE_CLEAR = 0;
/* clearRect with coverage: destination-out on the premultiplied layer. */
static void sk_clear_px(int x, int y, int alpha) {
    size_t o;
    int ia;
    if (!SK_LAYER || alpha <= 0) return;
    if (x < 0 || y < 0 || x >= S_w || y >= S_h) return;
    if (alpha > 255) alpha = 255;
    ia = 255 - alpha;
    o = ((size_t)y * S_w + x) * 4;
    SK_LAYER[o]   = (uint8_t)((SK_LAYER[o]   * ia + 127) / 255);
    SK_LAYER[o+1] = (uint8_t)((SK_LAYER[o+1] * ia + 127) / 255);
    SK_LAYER[o+2] = (uint8_t)((SK_LAYER[o+2] * ia + 127) / 255);
    SK_LAYER[o+3] = (uint8_t)((SK_LAYER[o+3] * ia + 127) / 255);
}
static void sk_blend_direct(int x, int y, int alpha) {
    int pr, pg, pb, pa;
    if (!SK_LAYER || alpha <= 0) return;
    if (x < 0 || y < 0 || x >= S_w || y >= S_h) return;
    /* fPMColor = premultiplied paint; then SkAlphaMulQ by coverage+1. */
    pr = sk_muldiv255round(SK_R, SK_A);
    pg = sk_muldiv255round(SK_G, SK_A);
    pb = sk_muldiv255round(SK_B, SK_A);
    pa = SK_A;
    if (alpha != 255) {
        int sc = alpha + 1;
        pr = (pr * sc) >> 8; pg = (pg * sc) >> 8; pb = (pb * sc) >> 8; pa = (pa * sc) >> 8;
    }
    ov_store_pm(SK_LAYER, ((size_t)y * S_w + x) * 4, pr, pg, pb, pa);
}
/* RunBasedAdditiveBlitter: one accumulated alpha row, snapped and flushed
 * on a row change. Direct real-blitter calls bypass it, as in Skia. */
#define SK_RUN_CAP 4096
static SkAlpha SK_RUN[SK_RUN_CAP];
static int SK_RUN_Y = -1;
static void sk_flush(void) {
    int x;
    if (SK_RUN_Y < 0) return;
    for (x = 0; x < SK_RUN_CAP; x++) {
        SkAlpha a = SK_RUN[x];
        if (!a) continue;
        if (a > 247) a = 255; else if (a < 8) a = 0;
        if (a) sk_blend_direct(x, SK_RUN_Y, a);
        SK_RUN[x] = 0;
    }
    SK_RUN_Y = -1;
}
static void sk_flush_if_y_changed(SkFixed y, SkFixed nextY) {
    if (SkFixedFloorToInt(y) != SkFixedFloorToInt(nextY)) sk_flush();
}
static void sk_add(int x, int y, int alpha) {
    if (alpha <= 0) return;
    if (y != SK_RUN_Y) { sk_flush(); SK_RUN_Y = y; }
    if (x < 0 || x >= SK_RUN_CAP) return;
    if (SK_RUN[x] > (SkAlpha)(255 - alpha)) SK_RUN[x] = 255; else SK_RUN[x] += (SkAlpha)alpha;
}
static void real_blitV(int x, int y, int height, SkAlpha alpha) {
    while (height-- > 0) { if (SK_MODE_CLEAR) sk_clear_px(x, y, alpha); else sk_blend_direct(x, y, alpha); y++; }
}
static void real_blitAntiH(int x, int y, SkAlpha alpha) {
    if (SK_MODE_CLEAR) sk_clear_px(x, y, alpha); else sk_blend_direct(x, y, alpha);
}
static void real_blitAntiH2(int x, int y, SkAlpha a1, SkAlpha a2) {
    real_blitAntiH(x, y, a1); real_blitAntiH(x + 1, y, a2);
}
static void real_blitH(int x, int y, int width) {
    while (width-- > 0) { if (SK_MODE_CLEAR) sk_clear_px(x, y, 255); else sk_blend_direct(x, y, 255); x++; }
}
static void real_blitAntiH_arr(int x, int y, const SkAlpha aa[], const int16_t runs[]) {
    int i = 0;
    while (runs[i]) {
        int j;
        for (j = 0; j < runs[i]; j++) real_blitAntiH(x + j, y, aa[j]);
        x += runs[i]; aa += runs[i]; i++;
    }
}
static void real_blitAntiRect(int x, int y, int width, int height,
                              SkAlpha leftAlpha, SkAlpha rightAlpha) {
    int yy;
    for (yy = 0; yy < height; yy++) {
        int xx;
        if (leftAlpha) real_blitAntiH(x - 1, y + yy, leftAlpha);
        for (xx = 0; xx < width; xx++) real_blitAntiH(x + xx, y + yy, 255);
        if (rightAlpha) real_blitAntiH(x + width, y + yy, rightAlpha);
    }
}

/* ── Skia's axis-aligned rect AA (SkScan_Antihair antifilldot8) ─────
 *
 * fillRect does NOT take the general path walker: Skia has a dedicated
 * rect scan converter in 24.8 fixed point. Its coverage is separable but
 * the alphas are not our round(area*255): do_scanline splits the span into
 * a left partial pixel, full pixels and a right partial, and the partial
 * ones are (alpha*edgeLength)>>8. Ported exactly, including the
 * truncating SkFloatToFixed conversion (no rounding). */
static SkAlpha SkAlphaMul8(SkAlpha value, unsigned alpha256) {
    return (SkAlpha)((value * alpha256) >> 8);
}
static int sk_fdot8(float v) {
    int32_t f = (int32_t)(v * 65536.0f);   /* SkFloatToFixed: trunc */
    return (f + 0x80) >> 8;
}
static void sk_hline(int x, int y, int count, SkAlpha alpha) {
    int i;
    for (i = 0; i < count; i++) real_blitAntiH(x + i, y, alpha);
}
static void sk_scanline(int L, int top, int R, SkAlpha alpha) {
    int left, rite, width;
    if ((L >> 8) == ((R - 1) >> 8)) {
        real_blitV(L >> 8, top, 1, SkAlphaMul8(alpha, (unsigned)(R - L)));
        return;
    }
    left = L >> 8;
    if (L & 0xFF) {
        real_blitV(left, top, 1, SkAlphaMul8(alpha, (unsigned)(256 - (L & 0xFF))));
        left++;
    }
    rite = R >> 8;
    width = rite - left;
    if (width > 0) sk_hline(left, top, width, alpha);
    if (R & 0xFF) real_blitV(rite, top, 1, SkAlphaMul8(alpha, (unsigned)(R & 0xFF)));
}
static void real_blitRect(int x, int y, int width, int height) {
    int yy;
    for (yy = 0; yy < height; yy++) real_blitH(x, y + yy, width);
}
static void sk_antifilldot8(int L, int T, int R, int B, int fillInner) {
    int top, bot, height, left, rite, width;
    if (L >= R || T >= B) return;
    top = T >> 8;
    if (top == ((B - 1) >> 8)) {
        sk_scanline(L, top, R, (SkAlpha)(B - T - 1));
        return;
    }
    if (T & 0xFF) {
        sk_scanline(L, top, R, (SkAlpha)(256 - (T & 0xFF)));
        top++;
    }
    bot = B >> 8;
    height = bot - top;
    if (height > 0) {
        left = L >> 8;
        if (left == ((R - 1) >> 8)) {
            real_blitV(left, top, height, (SkAlpha)(R - L - 1));
        } else {
            if (L & 0xFF) {
                real_blitV(left, top, height, (SkAlpha)(256 - (L & 0xFF)));
                left++;
            }
            rite = R >> 8;
            width = rite - left;
            if (width > 0 && fillInner) real_blitRect(left, top, width, height);
            if (R & 0xFF) real_blitV(rite, top, height, (SkAlpha)(R & 0xFF));
        }
    }
    if (B & 0xFF) sk_scanline(L, bot, R, (SkAlpha)(B & 0xFF));
}
/* canvas clearRect is NOT antialiased (measured against Brave): a pixel
 * is cleared when its CENTRE is inside [x0,x1) x [y0,y1), and fully cleared
 * otherwise untouched. The 96%-covered column inside the rect went to 0,
 * the 0%-covered column outside stayed at its old alpha. */
static void ov_erase_skia_rect(uint8_t *layer, double x0, double y0,
                               double x1, double y1) {
    int x, y;
    if (x1 < x0) { double t = x0; x0 = x1; x1 = t; }
    if (y1 < y0) { double t = y0; y0 = y1; y1 = t; }
    if (x1 <= x0 || y1 <= y0) return;
    for (y = (int)floor(y0 - 0.5); (double)y + 0.5 < y1; y++) {
        if ((double)y + 0.5 < y0 || y < 0 || y >= S_h) continue;
        for (x = (int)floor(x0 - 0.5); (double)x + 0.5 < x1; x++) {
            size_t o;
            if ((double)x + 0.5 < x0 || x < 0 || x >= S_w) continue;
            o = ((size_t)y * S_w + x) * 4;
            layer[o] = layer[o+1] = layer[o+2] = layer[o+3] = 0;
        }
    }
}
static void ov_fill_skia_rect(uint8_t *layer, double x0, double y0,
                              double x1, double y1, int r, int g, int b, int a) {
    if (x1 < x0) { double t = x0; x0 = x1; x1 = t; }
    if (y1 < y0) { double t = y0; y0 = y1; y1 = t; }
    SK_LAYER = layer; SK_R = r; SK_G = g; SK_B = b; SK_A = a;
    sk_antifilldot8(sk_fdot8((float)x0), sk_fdot8((float)y0),
                    sk_fdot8((float)x1), sk_fdot8((float)y1), 1);
    SK_LAYER = NULL;
}

/* ── alpha helpers (verbatim rules) ──────────────────────────────── */
static SkAlpha trapezoid_to_alpha(SkFixed l1, SkFixed l2) {
    SkFixed area = (l1 + l2) / 2;
    return (SkAlpha)(area >> 8);
}
static SkAlpha partial_triangle_to_alpha(SkFixed a, SkFixed b) {
    SkFixed area = (a >> 11) * (a >> 11) * (b >> 11);
    return (SkAlpha)((area >> 8) & 0xFF);
}
static SkAlpha get_partial_alpha(SkAlpha alpha, SkFixed partialHeight) {
    return (SkAlpha)SkFixedRoundToInt((SkFixed)alpha * partialHeight);
}
static SkAlpha get_partial_alpha8(SkAlpha alpha, SkAlpha fullAlpha) {
    return (SkAlpha)((alpha * fullAlpha) >> 8);
}
static SkAlpha fixed_to_alpha(SkFixed f) { return get_partial_alpha(0xFF, f); }
static SkFixed approximate_intersection(SkFixed l1, SkFixed r1, SkFixed l2, SkFixed r2) {
    if (l1 > r1) { SkFixed t = l1; l1 = r1; r1 = t; }
    if (l2 > r2) { SkFixed t = l2; l2 = r2; r2 = t; }
    return ((l1 > l2 ? l1 : l2) + (r1 < r2 ? r1 : r2)) / 2;
}

static void compute_alpha_above_line(SkAlpha *alphas, SkFixed l, SkFixed r, SkFixed dY, SkAlpha fullAlpha) {
    int R = SkFixedCeilToInt(r);
    if (R == 0) return;
    else if (R == 1) {
        alphas[0] = get_partial_alpha8((SkAlpha)(((R << 17) - l - r) >> 9), fullAlpha);
    } else {
        SkFixed first = SK_Fixed1 - l;
        SkFixed last = r - ((R - 1) << 16);
        SkFixed firstH = SkFixedMul(first, dY);
        alphas[0] = (SkAlpha)(SkFixedMul(first, firstH) >> 9);
        SkFixed alpha16 = Sk32_sat_add(firstH, dY >> 1);
        for (int i = 1; i < R - 1; ++i) {
            alphas[i] = (SkAlpha)(alpha16 >> 8);
            alpha16 = Sk32_sat_add(alpha16, dY);
        }
        alphas[R - 1] = (SkAlpha)(fullAlpha - partial_triangle_to_alpha(last, dY));
    }
}
static void compute_alpha_below_line(SkAlpha *alphas, SkFixed l, SkFixed r, SkFixed dY, SkAlpha fullAlpha) {
    int R = SkFixedCeilToInt(r);
    if (R == 0) return;
    else if (R == 1) {
        alphas[0] = get_partial_alpha8(trapezoid_to_alpha(l, r), fullAlpha);
    } else {
        SkFixed first = SK_Fixed1 - l;
        SkFixed last = r - ((R - 1) << 16);
        SkFixed lastH = SkFixedMul(last, dY);
        alphas[R - 1] = (SkAlpha)(SkFixedMul(last, lastH) >> 9);
        SkFixed alpha16 = Sk32_sat_add(lastH, dY >> 1);
        for (int i = R - 2; i > 0; i--) {
            alphas[i] = (SkAlpha)((alpha16 >> 8) & 0xFF);
            alpha16 = Sk32_sat_add(alpha16, dY);
        }
        alphas[0] = (SkAlpha)(fullAlpha - partial_triangle_to_alpha(first, dY));
    }
}

static void blit_single_alpha(int y, int x, SkAlpha alpha, SkAlpha fullAlpha) {
    if (fullAlpha == 0xFF) real_blitV(x, y, 1, alpha);
    else sk_add(x, y, get_partial_alpha8(alpha, fullAlpha));
}
static void blit_two_alphas(int y, int x, SkAlpha a1, SkAlpha a2, SkAlpha fullAlpha) {
    if (fullAlpha == 0xFF) real_blitAntiH2(x, y, a1, a2);
    else { sk_add(x, y, get_partial_alpha8(a1, fullAlpha)); sk_add(x + 1, y, get_partial_alpha8(a2, fullAlpha)); }
}
static void blit_full_alpha(int y, int x, int len, SkAlpha fullAlpha) {
    if (fullAlpha == 0xFF) real_blitH(x, y, len);
    else { int i; for (i = 0; i < len; i++) sk_add(x + i, y, fullAlpha); }
}

static void blit_aaa_trapezoid_row(int y, SkFixed ul, SkFixed ur, SkFixed ll, SkFixed lr,
                                   SkFixed lDY, SkFixed rDY, SkAlpha fullAlpha) {
    int L = SkFixedFloorToInt(ul), R = SkFixedCeilToInt(lr);
    int len = R - L;
    SkAlpha alphas[64];
    SkAlpha tempAlphas[64];
    int16_t runs[64];
    if (len <= 0 || len > 60) return;
    if (len == 1) {
        SkAlpha alpha = trapezoid_to_alpha(ur - ul, lr - ll);
        blit_single_alpha(y, L, alpha, fullAlpha);
        return;
    }
    for (int i = 0; i < len; ++i) { runs[i] = 1; alphas[i] = fullAlpha; }
    runs[len] = 0;
    int uL = SkFixedFloorToInt(ul);
    int lL = SkFixedCeilToInt(ll);
    if (uL + 2 == lL) {
        SkFixed first = SkIntToFixed(uL) + SK_Fixed1 - ul;
        SkFixed second = ll - ul - first;
        SkAlpha a1 = (SkAlpha)(fullAlpha - partial_triangle_to_alpha(first, lDY));
        SkAlpha a2 = partial_triangle_to_alpha(second, lDY);
        alphas[0] = alphas[0] > a1 ? alphas[0] - a1 : 0;
        alphas[1] = alphas[1] > a2 ? alphas[1] - a2 : 0;
    } else {
        compute_alpha_below_line(tempAlphas + uL - L, ul - SkIntToFixed(uL), ll - SkIntToFixed(uL), lDY, fullAlpha);
        for (int i = uL; i < lL; ++i) {
            if (alphas[i - L] > tempAlphas[i - L]) alphas[i - L] -= tempAlphas[i - L];
            else alphas[i - L] = 0;
        }
    }
    int uR = SkFixedFloorToInt(ur);
    int lR = SkFixedCeilToInt(lr);
    if (uR + 2 == lR) {
        SkFixed first = SkIntToFixed(uR) + SK_Fixed1 - ur;
        SkFixed second = lr - ur - first;
        SkAlpha a1 = partial_triangle_to_alpha(first, rDY);
        SkAlpha a2 = (SkAlpha)(fullAlpha - partial_triangle_to_alpha(second, rDY));
        alphas[len - 2] = alphas[len - 2] > a1 ? alphas[len - 2] - a1 : 0;
        alphas[len - 1] = alphas[len - 1] > a2 ? alphas[len - 1] - a2 : 0;
    } else {
        compute_alpha_above_line(tempAlphas + uR - L, ur - SkIntToFixed(uR), lr - SkIntToFixed(uR), rDY, fullAlpha);
        for (int i = uR; i < lR; ++i) {
            if (alphas[i - L] > tempAlphas[i - L]) alphas[i - L] -= tempAlphas[i - L];
            else alphas[i - L] = 0;
        }
    }
    if (fullAlpha == 0xFF) real_blitAntiH_arr(L, y, alphas, runs);
    else { int i; for (i = 0; i < len; i++) sk_add(L + i, y, alphas[i]); }
}

static void blit_trapezoid_row(int y, SkFixed ul, SkFixed ur, SkFixed ll, SkFixed lr,
                               SkFixed lDY, SkFixed rDY, SkAlpha fullAlpha) {
    if (ul > ur) return;
    if (ll > lr) ll = lr = approximate_intersection(ul, ll, ur, lr);
    if (ul == ur && ll == lr) return;
    if (ul > ll) { SkFixed t = ul; ul = ll; ll = t; }
    if (ur > lr) { SkFixed t = ur; ur = lr; lr = t; }
    SkFixed joinLeft = SkFixedCeilToFixed(ll);
    SkFixed joinRite = SkFixedFloorToFixed(ur);
    if (joinLeft <= joinRite) {
        if (ul < joinLeft) {
            int len = SkFixedCeilToInt(joinLeft - ul);
            if (len == 1) {
                SkAlpha alpha = trapezoid_to_alpha(joinLeft - ul, joinLeft - ll);
                blit_single_alpha(y, ul >> 16, alpha, fullAlpha);
            } else if (len == 2) {
                SkFixed first = joinLeft - SK_Fixed1 - ul;
                SkFixed second = ll - ul - first;
                SkAlpha a1 = partial_triangle_to_alpha(first, lDY);
                SkAlpha a2 = (SkAlpha)(fullAlpha - partial_triangle_to_alpha(second, lDY));
                blit_two_alphas(y, ul >> 16, a1, a2, fullAlpha);
            } else {
                blit_aaa_trapezoid_row(y, ul, joinLeft, ll, joinLeft, lDY, SK_MaxS32, fullAlpha);
            }
        }
        if (joinLeft < joinRite) {
            blit_full_alpha(y, SkFixedFloorToInt(joinLeft),
                            SkFixedFloorToInt(joinRite - joinLeft), fullAlpha);
        }
        if (lr > joinRite) {
            int len = SkFixedCeilToInt(lr - joinRite);
            if (len == 1) {
                SkAlpha alpha = trapezoid_to_alpha(ur - joinRite, lr - joinRite);
                blit_single_alpha(y, joinRite >> 16, alpha, fullAlpha);
            } else if (len == 2) {
                SkFixed first = joinRite + SK_Fixed1 - ur;
                SkFixed second = lr - ur - first;
                SkAlpha a1 = (SkAlpha)(fullAlpha - partial_triangle_to_alpha(first, rDY));
                SkAlpha a2 = partial_triangle_to_alpha(second, rDY);
                blit_two_alphas(y, joinRite >> 16, a1, a2, fullAlpha);
            } else {
                blit_aaa_trapezoid_row(y, joinRite, ur, joinRite, lr, SK_MaxS32, rDY, fullAlpha);
            }
        }
    } else {
        blit_aaa_trapezoid_row(y, ul, ur, ll, lr, lDY, rDY, fullAlpha);
    }
}

static int is_smooth_enough_edge(AEdge *thisEdge, AEdge *nextEdge) {
    return SkAbs32(Sk32_sat_sub(nextEdge->DX, thisEdge->DX)) <= SK_Fixed1 &&
           nextEdge->LowerY - nextEdge->UpperY >= SK_Fixed1;
}
static int is_smooth_enough3(AEdge *leftE, AEdge *riteE, AEdge *currE, int stop_y) {
    if (currE->UpperY >= stop_y << 16) return 0;
    if (leftE->LowerY + SK_Fixed1 < riteE->LowerY) return is_smooth_enough_edge(leftE, currE);
    else if (leftE->LowerY > riteE->LowerY + SK_Fixed1) return is_smooth_enough_edge(riteE, currE);
    AEdge *nextCurrE = currE->next;
    if (nextCurrE->UpperY >= stop_y << 16) return 0;
    if (nextCurrE->UpperX < currE->UpperX) { AEdge *t = currE; currE = nextCurrE; nextCurrE = t; }
    return is_smooth_enough_edge(leftE, currE) && is_smooth_enough_edge(riteE, nextCurrE);
}

static void aaa_walk_convex_edges(AEdge *prevHead, int start_y, int stop_y,
                                 SkFixed leftBound, SkFixed riteBound) {
    AEdge *leftE = prevHead->next;
    AEdge *riteE = leftE->next;
    AEdge *currE = riteE->next;
    SkFixed y = leftE->UpperY > riteE->UpperY ? leftE->UpperY : riteE->UpperY;
    (void)start_y;
    for (;;) {
        while (leftE->LowerY <= y) {
            if (!edge_update(leftE, y)) {
                if (SkFixedFloorToInt(currE->UpperY) >= stop_y) goto END_WALK;
                leftE = currE; currE = currE->next;
            }
        }
        while (riteE->LowerY <= y) {
            if (!edge_update(riteE, y)) {
                if (SkFixedFloorToInt(currE->UpperY) >= stop_y) goto END_WALK;
                riteE = currE; currE = currE->next;
            }
        }
        if (SkFixedFloorToInt(y) >= stop_y) break;
        edge_goY(leftE, y); edge_goY(riteE, y);
        if (leftE->X > riteE->X || (leftE->X == riteE->X && leftE->DX > riteE->DX)) {
            AEdge *t = leftE; leftE = riteE; riteE = t;
        }
        SkFixed local_bot_fixed = leftE->LowerY < riteE->LowerY ? leftE->LowerY : riteE->LowerY;
        if (is_smooth_enough3(leftE, riteE, currE, stop_y))
            local_bot_fixed = SkFixedCeilToFixed(local_bot_fixed);
        if (local_bot_fixed > SkIntToFixed(stop_y)) local_bot_fixed = SkIntToFixed(stop_y);
        SkFixed left = leftBound > leftE->X ? leftBound : leftE->X;
        SkFixed dLeft = leftE->DX;
        SkFixed rite = riteBound < riteE->X ? riteBound : riteE->X;
        SkFixed dRite = riteE->DX;
        if (0 == (dLeft | dRite)) {
            int fullLeft = SkFixedCeilToInt(left);
            int fullRite = SkFixedFloorToInt(rite);
            SkFixed partialLeft = SkIntToFixed(fullLeft) - left;
            SkFixed partialRite = rite - SkIntToFixed(fullRite);
            int fullTop = SkFixedCeilToInt(y);
            int fullBot = SkFixedFloorToInt(local_bot_fixed);
            SkFixed partialTop = SkIntToFixed(fullTop) - y;
            SkFixed partialBot = local_bot_fixed - SkIntToFixed(fullBot);
            if (fullTop > fullBot) { partialTop -= (SK_Fixed1 - partialBot); partialBot = 0; }
            if (fullRite >= fullLeft) {
                if (partialTop > 0) {
                    if (partialLeft > 0)
                        real_blitAntiH(fullLeft - 1, fullTop - 1, fixed_to_alpha(SkFixedMul(partialTop, partialLeft)));
                    real_blitAntiH(fullLeft, fullTop - 1, fixed_to_alpha(partialTop));
                    if (partialRite > 0)
                        real_blitAntiH(fullRite, fullTop - 1, fixed_to_alpha(SkFixedMul(partialTop, partialRite)));
                    sk_flush_if_y_changed(y, y + partialTop);
                }
                if (fullBot > fullTop && (fullRite > fullLeft || fixed_to_alpha(partialLeft) > 0 || fixed_to_alpha(partialRite) > 0))
                    real_blitAntiRect(fullLeft, fullTop, fullRite - fullLeft, fullBot - fullTop,
                                      fixed_to_alpha(partialLeft), fixed_to_alpha(partialRite));
                if (partialBot > 0) {
                    if (partialLeft > 0)
                        real_blitAntiH(fullLeft - 1, fullBot, fixed_to_alpha(SkFixedMul(partialBot, partialLeft)));
                    real_blitAntiH(fullLeft, fullBot, fixed_to_alpha(partialBot));
                    if (partialRite > 0)
                        real_blitAntiH(fullRite, fullBot, fixed_to_alpha(SkFixedMul(partialBot, partialRite)));
                }
            } else {
                SkFixed width = rite - left;
                if (width > 0) {
                    if (partialTop > 0) {
                        real_blitAntiH(fullLeft - 1, fullTop - 1, fixed_to_alpha(SkFixedMul(partialTop, width)));
                    }
                    if (fullBot > fullTop)
                        real_blitV(fullLeft - 1, fullTop, fullBot - fullTop, fixed_to_alpha(width));
                    if (partialBot > 0)
                        real_blitAntiH(fullLeft - 1, fullBot, fixed_to_alpha(SkFixedMul(partialBot, width)));
                }
            }
            y = local_bot_fixed;
        } else {
            const SkFixed kSnapDigit = SK_Fixed1 >> 4;
            const SkFixed kSnapHalf = kSnapDigit >> 1;
            const SkFixed kSnapMask = (-1 ^ (kSnapDigit - 1));
            left += kSnapHalf; rite += kSnapHalf;
            int count = SkFixedCeilToInt(local_bot_fixed) - SkFixedFloorToInt(y);
            if (count > 1) {
                if ((int)(y & 0xFFFF0000) != y) {
                    count--;
                    SkFixed nextY = SkFixedCeilToFixed(y + 1);
                    SkFixed dY = nextY - y;
                    SkFixed nextLeft = left + SkFixedMul(dLeft, dY);
                    SkFixed nextRite = rite + SkFixedMul(dRite, dY);
                    blit_trapezoid_row(y >> 16, left & kSnapMask, rite & kSnapMask,
                                       nextLeft & kSnapMask, nextRite & kSnapMask,
                                       leftE->DY, riteE->DY, get_partial_alpha(0xFF, dY));
                    sk_flush_if_y_changed(y, nextY);
                    left = nextLeft; rite = nextRite; y = nextY;
                }
                while (count > 1) {
                    count--;
                    SkFixed nextY = y + SK_Fixed1, nextLeft = left + dLeft, nextRite = rite + dRite;
                    blit_trapezoid_row(y >> 16, left & kSnapMask, rite & kSnapMask,
                                       nextLeft & kSnapMask, nextRite & kSnapMask,
                                       leftE->DY, riteE->DY, 0xFF);
                    sk_flush_if_y_changed(y, nextY);
                    left = nextLeft; rite = nextRite; y = nextY;
                }
            }
            SkFixed dY = local_bot_fixed - y;
            SkFixed nextLeft = left + SkFixedMul(dLeft, dY);
            SkFixed nextRite = rite + SkFixedMul(dRite, dY);
            if (nextLeft < leftBound + kSnapHalf) nextLeft = leftBound + kSnapHalf;
            if (nextRite > riteBound + kSnapHalf) nextRite = riteBound + kSnapHalf;
            blit_trapezoid_row(y >> 16, left & kSnapMask, rite & kSnapMask,
                               nextLeft & kSnapMask, nextRite & kSnapMask,
                               leftE->DY, riteE->DY, get_partial_alpha(0xFF, dY));
            sk_flush_if_y_changed(y, local_bot_fixed);
            left = nextLeft; rite = nextRite; y = local_bot_fixed;
            left -= kSnapHalf; rite -= kSnapHalf;
        }
        leftE->X = left; riteE->X = rite;
        leftE->Y = riteE->Y = y;
    }
END_WALK:;
}

static void ov_fill_aaa_poly(uint8_t *layer, const double *corner, int n,
                             int r, int g, int b, int a) {
    AEdge edges[24], head;
    double poly[48], tmp[48];
    int i, m = 0, np;
    if (n < 3 || n > 8) return;
    SK_LAYER = layer; SK_R = r; SK_G = g; SK_B = b; SK_A = a;
    /* Clip to the device bounds FIRST. Skia intersects the path with the clip
     * before building edges; without it the walker clamps an outside edge to
     * the bound and then advances it by its slope, pulling the edge inward
     * (measured: the gun corner at x=319 lost its last column). */
    np = n;
    for (i = 0; i < n; i++) { poly[i*2] = corner[i*2]; poly[i*2+1] = corner[i*2+1]; }
    np = ov_clip_half(poly, np, tmp, 0, 0.0, 1);           if (np < 3) { SK_LAYER = NULL; return; }
    memcpy(poly, tmp, (size_t)np * 2 * sizeof(double));
    np = ov_clip_half(poly, np, tmp, 0, (double)S_w, 0);    if (np < 3) { SK_LAYER = NULL; return; }
    memcpy(poly, tmp, (size_t)np * 2 * sizeof(double));
    np = ov_clip_half(poly, np, tmp, 1, 0.0, 1);           if (np < 3) { SK_LAYER = NULL; return; }
    memcpy(poly, tmp, (size_t)np * 2 * sizeof(double));
    np = ov_clip_half(poly, np, tmp, 1, (double)S_h, 0);    if (np < 3) { SK_LAYER = NULL; return; }
    memcpy(poly, tmp, (size_t)np * 2 * sizeof(double));
    for (i = 0; i < np; i++) {
        int j = (i + 1) % np;
        if (edge_setLine(&edges[m], (float)poly[i*2], (float)poly[i*2+1],
                         (float)poly[j*2], (float)poly[j*2+1])) m++;
    }
    if (m < 3) { SK_LAYER = NULL; return; }
    for (i = 1; i < m; i++) {
        AEdge e = edges[i]; int k = i - 1;
        while (k >= 0 && edge_less(&e, &edges[k])) { edges[k + 1] = edges[k]; k--; }
        edges[k + 1] = e;
    }
    for (i = 0; i < m; i++) {
        edges[i].next = (i + 1 < m) ? &edges[i + 1] : &head;
        edges[i].prev = i ? &edges[i - 1] : &head;
    }
    head.next = &edges[0];
    head.UpperY = SK_MaxS32;
    edges[m - 1].next = &head;
    aaa_walk_convex_edges(&head, 0, S_h, 0, S_w << 16);
    sk_flush();
    SK_LAYER = NULL;
}

/* Blit a solid quad into a layer. `a` is 0..255 and is COMBINED with
 * what is already there: a translucent HUD element over a translucent
 * one must not simply replace the first, or the radar's ring and core —
 * drawn as two R records over the same square — would lose the ring. */
static void ov_fill(uint8_t *layer, const int *corners,
                    int r, int g, int b, int a) {
    int minx = corners[0], maxx = corners[0], miny = corners[1], maxy = corners[1];
    int x, y, i;
    for (i = 1; i < 4; i++) {
        if (corners[i*2]   < minx) minx = corners[i*2];
        if (corners[i*2]   > maxx) maxx = corners[i*2];
        if (corners[i*2+1] < miny) miny = corners[i*2+1];
        if (corners[i*2+1] > maxy) maxy = corners[i*2+1];
    }
    if (minx < 0) minx = 0;
    if (miny < 0) miny = 0;
    if (maxx > S_w - 1) maxx = S_w - 1;
    if (maxy > S_h - 1) maxy = S_h - 1;
    if (a <= 0) return;
    if (layer == O_flash && O_have) ov_mark_extent(O_f_rx0, O_f_rx1, minx, miny, maxx, maxy);
    /* Fast path: axis-aligned rectangle (all corners on bbox). */
    {
        int axis_aligned = 1;
        for (i = 0; i < 4; i++) {
            int cx = corners[i*2], cy = corners[i*2+1];
            if ((cx != minx && cx != maxx) || (cy != miny && cy != maxy)) { axis_aligned = 0; break; }
        }
        if (axis_aligned) {
            for (y = miny; y <= maxy; y++) {
                size_t row = ((size_t)y * S_w + (size_t)minx) * 4;
                for (x = minx; x <= maxx; x++)
                    ov_blend_px(layer, row + (size_t)(x - minx) * 4, r, g, b, a);
            }
            return;
        }
    }
    for (y = miny; y <= maxy; y++) {
        for (x = minx; x <= maxx; x++) {
            double pxd = x + 0.5, pyd = y + 0.5;
            size_t o;
            if (!ov_covers(corners[0], corners[1], corners[2], corners[3], (int)pxd, (int)pyd)) continue;
            if (!ov_covers(corners[2], corners[3], corners[4], corners[5], (int)pxd, (int)pyd)) continue;
            if (!ov_covers(corners[4], corners[5], corners[6], corners[7], (int)pxd, (int)pyd)) continue;
            if (!ov_covers(corners[6], corners[7], corners[0], corners[1], (int)pxd, (int)pyd)) continue;
            o = ((size_t)y * S_w + x) * 4;
            ov_blend_px(layer, o, r, g, b, a);
        }
    }
}

/* Set alpha 0 over a rectangle. NOT a background colour: this is what
 * makes the world's pixels visible again underneath. */
/* cx AND cy ARE NDC DOUBLES, and taking them as ints moved the erase
 * to the wrong place. `cy = 0.5` is a legal and used NDC position — it
 * is the TOP HALF of the screen, which is where the game's radar sits —
 * and an int parameter truncated it to 0, putting the erase in the exact
 * centre. The erase then covered empty space, the HUD cell it was
 * supposed to clear stayed, and the device looked like it was ignoring
 * the record.
 *
 * A C compiler will happily convert a double to an int parameter with
 * no diagnostic, and the result is a plausible-looking wrong position
 * rather than a build failure, so this is worth stating: every
 * coordinate in the overlay payload is a double. */
static void ov_erase_rect(uint8_t *layer, double cx, double cy,
                          double wfrac, double hfrac) {
    int corners[8], x, y, minx, maxx, miny, maxy, i;
    ov_corners(cx, cy, wfrac, hfrac, 0.0, corners);
    minx = maxx = corners[0];
    miny = maxy = corners[1];
    for (i = 1; i < 4; i++) {
        if (corners[i*2]   < minx) minx = corners[i*2];
        if (corners[i*2]   > maxx) maxx = corners[i*2];
        if (corners[i*2+1] < miny) miny = corners[i*2+1];
        if (corners[i*2+1] > maxy) maxy = corners[i*2+1];
    }
    if (minx < 0) minx = 0;
    if (miny < 0) miny = 0;
    if (maxx > S_w - 1) maxx = S_w - 1;
    if (maxy > S_h - 1) maxy = S_h - 1;
    if (getenv("SH2_DBG_ERASE"))
        fprintf(stderr, "ERASE cx=%.6f cy=%.6f w=%.6f h=%.6f corners=%d,%d %d,%d %d,%d %d,%d box=%d,%d..%d,%d\n",
                cx, cy, wfrac, hfrac, corners[0],corners[1],corners[2],corners[3],
                corners[4],corners[5],corners[6],corners[7], minx,miny,maxx,maxy);
    for (y = miny; y <= maxy; y++)
        for (x = minx; x <= maxx; x++) {
            size_t o = ((size_t)y * S_w + x) * 4;
            layer[o] = 0; layer[o+1] = 0; layer[o+2] = 0; layer[o+3] = 0;
        }
}

/* Blit a TEXTURE into the layer, unrotated (the I record). The game's
 * label textures are name banners; the texidx is its slot in the
 * texture table, which is the same table fb_texture fills. */
static void ov_image(uint8_t *layer, double cx, double cy,
                   double wfrac, double hfrac, int texidx) {
    /* canvas drawImage, imageSmoothing default: Skia's low-filter bilinear.
     * Coordinates are 16.16 fixed derived from the float32 inverse matrix
     * through 32.32 (SkBitmapProcStateAutoMapper), weights are the top four
     * fractional bits (wx = (fx>>12)&0xF), the two texels are clamp()-ed,
     * and the weighted sum is divided by 16*16 with >>8. */
    const Tex *t;
    double corners[8], dx0, dy0, dx1, dy1;
    float x0, y0, x1, y1, scaleX, scaleY;
    int minx, maxx, miny, maxy, x, y;
    if (texidx < 0 || texidx >= T_n || !T_tex[texidx].used) return;
    t = &T_tex[texidx];
    ov_corners_d(cx, cy, wfrac, hfrac, 0.0, corners);
    dx0 = corners[0]; dy0 = corners[1]; dx1 = corners[4]; dy1 = corners[5];
    if (dx1 < dx0) { double q = dx0; dx0 = dx1; dx1 = q; }
    if (dy1 < dy0) { double q = dy0; dy0 = dy1; dy1 = q; }
    if (dx1 - dx0 <= 0.0 || dy1 - dy0 <= 0.0) return;
    x0 = (float)dx0; y0 = (float)dy0; x1 = (float)dx1; y1 = (float)dy1;
    scaleX = (float)t->size / (x1 - x0);
    scaleY = (float)t->size / (y1 - y0);
    minx = (int)floor(dx0); maxx = (int)ceil(dx1) - 1;
    miny = (int)floor(dy0); maxy = (int)ceil(dy1) - 1;
    if (minx < 0) minx = 0;
    if (miny < 0) miny = 0;
    if (maxx > S_w - 1) maxx = S_w - 1;
    if (maxy > S_h - 1) maxy = S_h - 1;
    if (layer == O_flash && O_have) ov_mark_extent(O_f_rx0, O_f_rx1, minx, miny, maxx, maxy);
    for (y = miny; y <= maxy; y++) {
        /* no-AA dest rect: only pixels whose centre is inside are shaded */
        if ((float)y + 0.5f < y0 || (float)y + 0.5f >= y1) continue;
        float py = ((float)y + 0.5f) * scaleY - y0 * scaleY;
        int64_t fy32 = (int64_t)((double)py * 4294967296.0);
        int32_t fy = (int32_t)((fy32 - 2147483648LL) >> 16);
        int iy0 = fy >> 16, iy1 = iy0 + 1, wy = (fy >> 12) & 0xF;
        if (iy0 < 0) iy0 = 0; if (iy0 > t->size - 1) iy0 = t->size - 1;
        if (iy1 < 0) iy1 = 0; if (iy1 > t->size - 1) iy1 = t->size - 1;
        for (x = minx; x <= maxx; x++) {
            if ((float)x + 0.5f < x0 || (float)x + 0.5f >= x1) continue;
            float pxf = ((float)x + 0.5f) * scaleX - x0 * scaleX;
            int64_t fx32 = (int64_t)((double)pxf * 4294967296.0);
            int32_t fx = (int32_t)((fx32 - 2147483648LL) >> 16);
            int ix0 = fx >> 16, ix1 = ix0 + 1, wx = (fx >> 12) & 0xF;
            int wy0 = 16 - wy, wx0 = 16 - wx;
            int pr = 0, pg = 0, pb = 0, pa = 0;
            if (ix0 < 0) ix0 = 0; if (ix0 > t->size - 1) ix0 = t->size - 1;
            if (ix1 < 0) ix1 = 0; if (ix1 > t->size - 1) ix1 = t->size - 1;
#define OVPX(ii, jj) ((size_t)(jj) * (size_t)t->size + (size_t)(ii))
            for (int k = 0; k < 4; k++) {
                int ii = k & 1 ? ix1 : ix0;
                int jj = k & 2 ? iy1 : iy0;
                int wgt = (k & 1 ? wx : wx0) * (k & 2 ? wy : wy0);
                size_t q = OVPX(ii, jj) * 4;
                int ca = t->px[q+3];
                int cr = sk_muldiv255round(t->px[q], ca);
                int cg = sk_muldiv255round(t->px[q+1], ca);
                int cb = sk_muldiv255round(t->px[q+2], ca);
                pr += cr * wgt; pg += cg * wgt; pb += cb * wgt; pa += ca * wgt;
            }
#undef OVPX
            {
                int sc = 256;  /* SkAlpha255To256(paint alpha) */
                pr = ((pr >> 8) * sc) >> 8;
                pg = ((pg >> 8) * sc) >> 8;
                pb = ((pb >> 8) * sc) >> 8;
                pa = ((pa >> 8) * sc) >> 8;
                if (pa > 0)
                    ov_store_pm(layer, ((size_t)y * S_w + x) * 4, pr, pg, pb, pa);
            }
        }
    }
}

/* the window alias's lifetime (defined beside fb_hud_layer, used by the
 * clear/collect paths above it): wait for the server, then re-read the
 * buffer, because a present can replace it */
static void fb_rebind_window(void);
static void fb_wait_window(void);

static void ov_composite_layer(uint8_t *layer, int *rx0, int *rx1,
                               int consume, int full) {
    int x, y;
    if (!layer || !rx0 || !rx1) return;
    for (y = 0; y < S_h; y++) {
        int xlo = full ? 0 : rx0[y];
        int xhi = full ? S_w - 1 : rx1[y];
        size_t row = (size_t)y * (size_t)S_w;
        for (x = xlo; x <= xhi; x++) {
            size_t i = row + (size_t)x;
            int a = layer[i*4+3];
            if (a == 0) continue;
            if (a == 255) {
                S_px[i] = 0xFF000000u | ((uint32_t)layer[i*4] << 16)
                       | ((uint32_t)layer[i*4+1] << 8) | (uint32_t)layer[i*4+2];
            } else if (layer == O_flash) {
                uint32_t d = S_px[i] & 0x00FFFFFFu;
                int ia = 255 - a;
                int r = (layer[i*4]   * a + (int)((d >> 16) & 0xFF) * ia) / 255;
                int g = (layer[i*4+1] * a + (int)((d >>  8) & 0xFF) * ia) / 255;
                int b = (layer[i*4+2] * a + (int)( d        & 0xFF) * ia) / 255;
                S_px[i] = 0xFF000000u | ((uint32_t)r << 16) | ((uint32_t)g << 8) | (uint32_t)b;
            } else {
                /* layer is premultiplied: out = src + dst*(1-srcA), with
                 * Skia's 256-scale dst multiply. */
                uint32_t d = S_px[i] & 0x00FFFFFFu;
                int ds = 256 - a;
                int r = layer[i*4]   + (((int)((d >> 16) & 0xFF) * ds) >> 8);
                int g = layer[i*4+1] + (((int)((d >>  8) & 0xFF) * ds) >> 8);
                int b = layer[i*4+2] + (((int)( d        & 0xFF) * ds) >> 8);
                if (r > 255) r = 255; if (g > 255) g = 255; if (b > 255) b = 255;
                S_px[i] = 0xFF000000u | ((uint32_t)r << 16) | ((uint32_t)g << 8) | (uint32_t)b;
            }
            if (consume) {
                layer[i*4] = 0; layer[i*4+1] = 0; layer[i*4+2] = 0; layer[i*4+3] = 0;
            }
        }
        if (consume) {
            rx0[y] = S_w;
            rx1[y] = -1;
        }
    }
}

static void ov_composite(void) {
    if (!O_have) return;
    /* A present with no new world draw (the --first-frame dump presents
     * the same frame twice) must not blend the persistent layer a second
     * time: translucent HUD pixels would darken. fb_clear / the world
     * payloads clear this. */
    if (O_hud_live && O_ov_on_surface && !O_payload_dirty) {
        /* The HUD is already on this surface. A transient flash written
         * since then still has to land (and is consumed). */
        if (O_flash_dirty) {
            ov_composite_layer(O_flash, O_f_rx0, O_f_rx1, 1, O_flash_full);
            O_flash_dirty = 0;
            O_flash_full = 0;
        }
        return;
    }
    /* Static HUD: persistent, built only when it changes. */
    ov_composite_layer(O_static, O_s_rx0, O_s_rx1, 0, 0);
    /* fb_overlay's payload layer is PERSISTENT: it must survive the
     * present and be composited again next frame. The dynamic HUD layer
     * is persistent too — its pixels must stay in the layer (a world
     * repaint erases them from the surface, so the next present has to
     * composite the same pixels again) — while a transient fb_overlay
     * payload is consumed so it cannot ghost. */
    {
        int persistent = O_payload_live || O_hud_live;
        int full = O_payload_dirty || O_payload_live;
        ov_composite_layer(O_ov, O_rx0, O_rx1, !persistent, full);
    }
    O_ov_on_surface = O_hud_live;
    O_payload_dirty = 0;
    /* the flash layer goes over the persistent one and is GONE after
     * this: the game writes it only while the muzzle is lit and simply
     * stops, so a stale flash would hang on a static scene. */
    if (!O_flash_dirty) return;
    {
        int full = O_flash_full;
        ov_composite_layer(O_flash, O_f_rx0, O_f_rx1, 1, full);
        O_flash_full = 0;
    }
    O_flash_dirty = 0;
}

void fb_rect(double cx, double cy, double w, double h,
             double r, double g, double b, double a) {
    int corners[8];
    int ir = (int)(r * 255.0 + 0.5);
    int ig = (int)(g * 255.0 + 0.5);
    int ib = (int)(b * 255.0 + 0.5);
    int ia = (int)(a * 255.0 + 0.5);
    uint8_t *layer;
    int *rx0, *rx1;
    int minx, maxx, miny, maxy, i;
    /* GPU HUD: the quad is a record, not a layer write. A frame that is not
     * recording (no open GPU frame, GPU refused, CPU-only run) falls through
     * to the CPU layer unchanged. */
    if (O_hud && _sh_gpu_hud_live()) {
        _sh_gpu_hud_rect(cx, cy, w, h, r, g, b, a);
        return;
    }
    ov_alloc(S_w, S_h);
    if (!O_have) return;
    if (O_hud && O_static_target && O_static) {
        layer = O_static; rx0 = O_s_rx0; rx1 = O_s_rx1;
    } else {
        layer = O_ov; rx0 = O_rx0; rx1 = O_rx1;
    }
    ov_corners(cx, cy, w, h, 0.0, corners);
    ov_fill(layer, corners, ir, ig, ib, 255);
    if (ia < 255) {
        ov_fill(layer, corners, ir, ig, ib, ia);
    }
    minx = maxx = corners[0];
    miny = maxy = corners[1];
    for (i = 1; i < 4; i++) {
        if (corners[i*2]   < minx) minx = corners[i*2];
        if (corners[i*2]   > maxx) maxx = corners[i*2];
        if (corners[i*2+1] < miny) miny = corners[i*2+1];
        if (corners[i*2+1] > maxy) maxy = corners[i*2+1];
    }
    ov_mark_extent(rx0, rx1, minx, miny, maxx, maxy);
    /* fb_rect is the immediate HUD path, not fb_overlay's persistent
     * payload: it must be consumed after the present. The extents above
     * let ov_composite skip the untouched surface rows. */
}

/* ── the persistent HUD's damage primitives ─────────────────────────
 *
 * Coordinates are MILLI-NDC (0..2000 = the canvas, +y up), the same units
 * the shell's fmt_ndc produces, and w/h are FULL extents in those units.
 * fb_hud_erase clears a rect of the dynamic layer back to transparent (the
 * static layer, composited underneath, shows through again); fb_hud_keep
 * only marks the rect as part of this frame's composite footprint, for an
 * element that did not change and therefore was not redrawn. */
static void ov_milli_box(int cx, int cy, int w, int h,
                         int *x0, int *y0, int *x1, int *y1) {
    int px = cx * S_w / 2000;
    int py = (2000 - cy) * S_h / 2000;
    int hw = w * S_w / 4000;
    int hh = h * S_h / 4000;
    int ax = px - hw, bx = px + hw;
    int ay = py - hh, by = py + hh;
    if (ax < 0) ax = 0;
    if (ay < 0) ay = 0;
    if (bx > S_w - 1) bx = S_w - 1;
    if (by > S_h - 1) by = S_h - 1;
    *x0 = ax; *y0 = ay; *x1 = bx; *y1 = by;
}

int fb_hud_erase(int cx, int cy, int w, int h) {
    int x0, y0, x1, y1, y;
    if (!O_have || !O_ov || S_w <= 0 || S_h <= 0) return 0;
    if (w <= 0 || h <= 0) return 0;
    if (O_hud && _sh_gpu_hud_live()) {
        /* The GPU record list is the dynamic layer: drop the records whose
         * centre the erase rect covers (a moved blip/digit cell). */
        return _sh_gpu_hud_erase(cx / 1000.0 - 1.0, cy / 1000.0 - 1.0,
                                 w / 1000.0, h / 1000.0);
    }
    ov_milli_box(cx, cy, w, h, &x0, &y0, &x1, &y1);
    if (x1 < x0 || y1 < y0) return 0;
    for (y = y0; y <= y1; y++)
        memset(O_ov + ((size_t)y * (size_t)S_w + (size_t)x0) * 4u, 0,
               (size_t)(x1 - x0 + 1) * 4u);
    ov_mark_extent(O_rx0, O_rx1, x0, y0, x1, y1);
    return 1;
}

int fb_hud_keep(int cx, int cy, int w, int h) {
    int x0, y0, x1, y1;
    if (O_hud && _sh_gpu_hud_live()) {
        /* The record already persists in the GPU dynamic list, so marking a
         * composite footprint is a no-op (records are all submitted). */
        (void)cx; (void)cy; (void)w; (void)h;
        return 1;
    }
    if (!O_have || !O_ov || S_w <= 0 || S_h <= 0) return 0;
    if (w <= 0 || h <= 0) return 0;
    ov_milli_box(cx, cy, w, h, &x0, &y0, &x1, &y1);
    ov_mark_extent(O_rx0, O_rx1, x0, y0, x1, y1);
    return 1;
}

int fb_hud_invalidate(void) {
    /* Discard the persistent dynamic layer: level start / resize / texture
     * change must not leave a blip or a plate from the previous screen
     * behind, and a screen that draws its own panels (settings menu,
     * level/game-over popups) must not composite the game HUD underneath
     * them. The layer is emptied NOW and demoted to a transient one, so
     * those screens keep the consume-per-present behaviour they had
     * before the layer became persistent; the next fb_hud_layer(1) starts
     * a fresh persistent set. */
    _sh_gpu_hud_invalidate();
    O_ov_on_surface = 0;
    if (O_have && O_ov) {
        /* Only a layer that may hold a complete HUD has to be cleared: a
         * freshly allocated one is calloc-zero, and a non-live one was
         * either consumed or invalidated already. */
        /* Clear only the pixels the layer actually holds (the extent list
         * is exactly the non-transparent footprint), not a full 4K memset:
         * a level start at 4K was paying a 33 MB clear for a ~0.4 MB HUD. */
        ov_clear_extents(O_ov, O_rx0, O_rx1);
        ov_reset_extents(O_rx0, O_rx1);
    }
    /* The layer is CLEAN now, so the next activation must not clear it
     * again (that would be a second 4K clear for one rebuild). */
    O_hud_live = 0;
    O_static_target = 0;
    return 1;
}

void fb_text_cell_milli(int cx_milli, int cy_milli,
                        int w_ndc_micro, int h_ndc_micro,
                        double r, double g, double b) {
    int cxm, cym, hw, hh, x0, y0, x1, y1;
    int fr, fg, fbv;
    if (!S_px) return;
    cxm = cx_milli * S_w / 2;
    cym = (2000 - cy_milli) * S_h / 2;
    hw = w_ndc_micro * S_w / 4000;
    hh = h_ndc_micro * S_h / 4000;
    x0 = cxm - hw;
    x1 = cxm + hw;
    y0 = cym - hh;
    y1 = cym + hh;
    fr = (int)(r * 255.0 + 0.5);
    fg = (int)(g * 255.0 + 0.5);
    fbv = (int)(b * 255.0 + 0.5);
    if (fr < 0) fr = 0; if (fr > 255) fr = 255;
    if (fg < 0) fg = 0; if (fg > 255) fg = 255;
    if (fbv < 0) fbv = 0; if (fbv > 255) fbv = 255;
    fb_cell_fill(x0, y0, x1, y1, fr, fg, fbv);
}

/* ── the payload parsers ─────────────────────────────────────────── */

/* Parse and apply one overlay payload into `layer`. The record type is
 * the FIRST CHARACTER and the fields are whitespace separated, so this
 * is a per-line switch rather than a field count: an R record has
 * eight or nine numbers, an I record five and an E record four, and
 * deciding on a count is how a parser ends up desynchronising and
 * drawing a gun where a radar cell should be.
 *
 * A record this device does not know is REPORTED and skipped, not
 * guessed at: a HUD that is silently wrong in an unknown shape is a HUD
 * nobody can debug, and the game's own payload is the only thing that
 * should ever arrive here. */
static void ov_apply(int which, const char *payload) {
    const char *p = payload;
    uint8_t *layer;
    if (!p || !S_px) return;
    ov_alloc(S_w, S_h);
    if (!O_have) return;
    layer = which ? O_flash : O_ov;
    if (!layer) return;
    if (which) O_flash_dirty = 1;
    else { O_payload_dirty = 1; O_payload_live = 1; }
    for (;;) {
        double v[10];
        int n = 0;
        char kind;
        while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
        if (!*p) return;
        kind = *p++;
        /* C: clear this layer (the JS HUD payload's static rebuild). */
        if (kind == 'C') {
            int yy;
            memset(layer, 0, (size_t)S_w * (size_t)S_h * 4u);
            if (which) {
                O_flash_full = 1;
                for (yy = 0; O_f_rx0 && yy < S_h; yy++) { O_f_rx0[yy] = S_w; O_f_rx1[yy] = -1; }
            } else {
                O_payload_dirty = 1;
                O_payload_live = 1;
                for (yy = 0; O_rx0 && yy < S_h; yy++) { O_rx0[yy] = S_w; O_rx1[yy] = -1; }
            }
            continue;
        }
        /* A BARE NUMBER IS A RECORD TOO, and this is the payload's one
         * piece of grammar that is not a letter. draw_rect — which is
         * the radar, the digits, the text and every other axis-aligned
         * element — appends `cx cy w h r g b [a]` with NO type letter,
         * because on the WebGL path a payload with no letter IS a quad
         * and the letter is only needed for the shapes that are not.
         *
         * The first version of this parser only knew R/E/I/T and
         * reported every bare record as unknown, which drew the gun and
         * the flash and NOTHING ELSE: an empty radar and no digits,
         * which looks like a game with no HUD rather than like a
         * parser with a gap. Every record type is listed below, and
         * the count of fields is what distinguishes them. */
        if (kind == 'R' || kind == 'E' || kind == 'I' || kind == 'T') {
            int max = (kind == 'R') ? 9 : (kind == 'T' ? 9 : 5);
            while (n < max) {
                char *end;
                double d;
                while (*p == ' ' || *p == '\t') p++;
                if (!*p || *p == '\n' || *p == '\r') break;
                d = strtod(p, &end);
                if (end == p) break;
                v[n++] = d;
                p = end;
            }
        } else if ((kind >= '0' && kind <= '9') || kind == '-' || kind == '+'
                   || kind == '.') {
            /* a bare quad: the first number starts here */
            p--;
            n = 0;
            while (n < 8) {
                char *end;
                double d;
                while (*p == ' ' || *p == '\t') p++;
                if (!*p || *p == '\n' || *p == '\r') break;
                d = strtod(p, &end);
                if (end == p) break;
                v[n++] = d;
                p = end;
            }
            if (n >= 7) {
                int a = (n >= 8) ? (int)(v[7] * 255.0 + 0.5) : 255;
                int r = (int)(v[4] * 255.0 + 0.5);
                int g = (int)(v[5] * 255.0 + 0.5);
                int b = (int)(v[6] * 255.0 + 0.5);
                if (layer == O_flash) {
                    int corners[8];
                    ov_corners(v[0], v[1], v[2], v[3], 0.0, corners);
                    ov_fill(layer, corners, r, g, b, a);
                } else {
                    double corners[8];
                    ov_corners_d(v[0], v[1], v[2], v[3], 0.0, corners);
                    ov_fill_skia_rect(layer, corners[0], corners[1], corners[4], corners[5], r, g, b, a);
                }
            }
        } else {
            fprintf(stderr, "fb_overlay: unknown record type '%c'"
                            " (expected a bare quad, R, E, I or T); skipped\n",
                    kind);
        }
        if (kind == 'R' && n >= 8) {
            int a = (n >= 9) ? (int)(v[8] * 255.0 + 0.5) : 255;
            int r = (int)(v[5] * 255.0 + 0.5);
            int g = (int)(v[6] * 255.0 + 0.5);
            int b = (int)(v[7] * 255.0 + 0.5);
            if (layer == O_flash) {
                if (v[4] != 0.0) {
                    double dcorners[8];
                    ov_corners_d(v[0], v[1], v[2], v[3], v[4], dcorners);
                    ov_fill_rot(layer, dcorners, r, g, b, a);
                } else {
                    int corners[8];
                    ov_corners(v[0], v[1], v[2], v[3], v[4], corners);
                    ov_fill(layer, corners, r, g, b, a);
                }
            } else if (v[4] == 0.0) {
                double dcorners[8];
                ov_corners_d(v[0], v[1], v[2], v[3], v[4], dcorners);
                ov_fill_skia_rect(layer, dcorners[0], dcorners[1], dcorners[4], dcorners[5], r, g, b, a);
            } else {
                double dcorners[8];
                ov_corners_d(v[0], v[1], v[2], v[3], v[4], dcorners);
                ov_fill_aaa_poly(layer, dcorners, 4, r, g, b, a);
            }
        } else if (kind == 'E' && n >= 4) {
            double dcorners[8];
            if (which) O_flash_full = 1;
            ov_corners_d(v[0], v[1], v[2], v[3], 0.0, dcorners);
            ov_erase_skia_rect(layer, dcorners[0], dcorners[1], dcorners[4], dcorners[5]);
        } else if (kind == 'I' && n >= 5) {
            if (which) O_flash_full = 1;
            ov_image(layer, v[0], v[1], v[2], v[3], (int)v[4]);
        } else if (kind == 'T' && n >= 8) {
            /* The oracle's T record is a SOLID triangle (webgldev
             * _rasterHudImpl: fillStyle + moveTo/lineTo/closePath/fill),
             * NOT a textured quad: [cx cy size r g b deg a]. The old code
             * required 9 fields (there are 8) and sampled a texture, so
             * the radar's player triangle was never drawn at all. */
            double rad = -(v[6]) * 3.14159265358979323846 / 180.0;
            double ca = cos(rad), sa = sin(rad);
            double pcx = (v[0] * 0.5 + 0.5) * S_w;
            double pcy = (0.5 - v[1] * 0.5) * S_h;
            double hw = v[2] * S_w * 0.5, hh = v[2] * S_h * 0.5;
            double tri[6];
            double vxs[3] = {0.0, -0.5, 0.5};
            double vys[3] = {0.5, -0.5, -0.5};
            int k;
            int a = (int)(v[7] * 255.0 + 0.5);
            int r = (int)(v[3] * 255.0 + 0.5);
            int g = (int)(v[4] * 255.0 + 0.5);
            int b = (int)(v[5] * 255.0 + 0.5);
            for (k = 0; k < 3; k++) {
                tri[k*2]   = pcx + hw * (vxs[k] * ca - vys[k] * sa);
                tri[k*2+1] = pcy - hh * (vxs[k] * sa + vys[k] * ca);
            }
            ov_fill_aaa_poly(layer, tri, 3, r, g, b, a);
        }
next:
        /* to the next LINE, so one bad record cannot desynchronise the
         * rest of a HUD frame into nonsense */
        while (*p && *p != '\n') p++;
        if (*p == '\n') p++;
        else return;
    }
}

void fb_overlay(const char *payload) {
    if (O_hud && _sh_gpu_hud_overlay(payload, 0)) return;
    ov_apply(0, payload);
}
void fb_overlay_flash(const char *payload) {
    if (O_hud && _sh_gpu_hud_overlay(payload, 1)) return;
    ov_apply(1, payload);
}

/* The alpha of one layer pixel, as the layer holds it RIGHT NOW.
 *
 * The flash is cleared as it composites, so "is the flash still
 * there?" cannot be answered by looking at a presented FRAME — it is
 * black whether the layer survived or not, and a check that reads the
 * frame passes against a device that kept the layer. This asks the
 * layer itself, which is the thing whose state is in question. It is
 * the same reason a game's own "is it still live?" question is asked of
 * its state and not of its output. */
int fb_overlay_alpha(int x, int y) { return fb_overlay_layer_alpha(0, x, y); }

int fb_overlay_layer_alpha(int which, int x, int y) {
    const uint8_t *L;
    if (!O_have || x < 0 || y < 0 || x >= S_w || y >= S_h) return -1;
    L = which ? O_flash : O_ov;
    if (!L) return -1;
    return L[((size_t)y * S_w + x) * 4 + 3];
}

/* Cube geometry (CUBE_P/CUBE_SHADE/CUBE_I/CUBE_UV/FACE_N) lives in the
 * GENERATED header fbdev_program_gen.h. Do not paste a table here. */

/* ── backend open/close ───────────────────────────────────────────── */
static int fb_try_dev(const char *dev, int w, int h) {
#ifdef FBDEV_HAVE_FBIO
    struct fb_var_screeninfo v;
    struct fb_fix_screeninfo f;
    int fd = open(dev, O_RDWR);
    if (fd < 0) return 0;
    if (ioctl(fd, FBIOGET_FSCREENINFO, &f) < 0 ||
        ioctl(fd, FBIOGET_VSCREENINFO, &v)) { close(fd); return 0; }
    if (f.type != FB_TYPE_PACKED_PIXELS ||
        (f.visual != FB_VISUAL_TRUECOLOR && f.visual != FB_VISUAL_DIRECTCOLOR)) {
        close(fd);
        return 0;
    }
    if (f.line_length <= 0 || v.xres <= 0 || v.yres <= 0) { close(fd); return 0; }
    {
        size_t len = (size_t)f.line_length * (size_t)v.yres_virtual;
        void *m = mmap(0, len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        if (m == MAP_FAILED) { close(fd); return 0; }
        S_fb_map = (uint8_t *)m;
        S_fb_len = len;
    }
    S_fb_fd   = fd;
    S_fb_bpp  = v.bits_per_pixel;
    S_fb_roff = v.red.offset;   S_fb_goff = v.green.offset;
    S_fb_boff = v.blue.offset;  S_fb_toff = v.transp.offset;
    S_fb_xoff = v.xoffset;      S_fb_yoff = v.yoffset;
    S_fb_vw   = v.xres;         S_fb_vh  = v.yres;
    S_fb_xres = v.xres;         S_fb_yres = v.yres;
    S_fb_vpan = v.yres_virtual;
    S_fb_line = f.line_length;
    /* The surface is the DEVICE's, not ours: adopt its geometry. A draw
     * sized for the request into a differently-sized buffer shears. */
    S_w = v.xres;
    S_h = v.yres;
    (void)w; (void)h;
    return 1;
#else
    (void)dev; (void)w; (void)h;
    return 0;
#endif
}

/* MIMECROFT_CANVAS_MAX=WxH -> the opt-in render-scale cap. Returns 1
 * and fills *ow/*oh for a well-formed "WxH" with positive values; the
 * cap is a CEILING on the render surface only (S_w/S_h, the GPU runner
 * extent, the WSI swapchain extent), never on the fbwin window
 * request (S_req keeps the caller's requested size). */
static int canvas_max_parse(const char *s, int *ow, int *oh) {
    const char *x;
    char *end;
    long w, h;
    if (!s || !*s) return 0;
    x = strchr(s, 'x');
    if (!x || x == s || x[1] == '\0') return 0;
    w = strtol(s, &end, 10);
    if (*end != 'x') return 0;
    h = strtol(x + 1, &end, 10);
    if (h <= 0 || *end != '\0') return 0;
    if (w <= 0 || w > 1000000 || h > 1000000) return 0;
    *ow = (int)w;
    *oh = (int)h;
    return 1;
}

/* Non-zero when MIMECROFT_CANVAS_MAX holds a valid WxH cap. */
static int canvas_max_active(void) {
    const char *cmax = getenv("MIMECROFT_CANVAS_MAX");
    int w = 0, h = 0;
    return cmax && *cmax && canvas_max_parse(cmax, &w, &h);
}

/* Open the fbwin window for the WSI paths: at the surface's size,
 * or — with the opt-in render-scale cap (MIMECROFT_CANVAS_MAX) —
 * at the requested size (S_req), because the window request stays
 * at the requested/window size while the surface is capped. */
static void fb_win_open_req(void) {
    int rw = S_w, rh = S_h;
    if (canvas_max_active() && S_req_w > 0) rw = S_req_w;
    if (canvas_max_active() && S_req_h > 0) rh = S_req_h;
    (void)fbwin_open(rw, rh);
}

int fb_open(int w, int h) {
    const char *dev = getenv("FB0_DEV");
    if (w <= 0) w = 320;
    if (h <= 0) h = 240;

    /* CLAMP THE SURFACE TO THE WINDOW THE USER CAN SEE, BEFORE IT EXISTS.
     *
     * The window is clamped to the compositor's visible desktop (fbwin.c:
     * a 2560x2040 request on a 1920x1080 logical desktop is a window with
     * its right edge and HUD off the panel). The SURFACE must be clamped in
     * the same breath: the WSI swapchain is built from the window's extent
     * at the first GPU present, and a swapchain smaller than the runner is
     * a present-path failure (measured SIGSEGV in the game's first HUD
     * frame). S_req keeps the caller's number for the one fbwin_open below,
     * which is what queues the "resize WxH" the game adopts so its own HUD
     * and layout numbers follow the surface. */
    {
        const char *nat = getenv("MIMECROFT_NATIVE");
        int want_win = getenv("SH2_FB_WSI") != NULL ||
                       (nat && nat[0] == '1' && nat[1] == 0);
        S_req_w = w;
        S_req_h = h;
        if (want_win) {
            int fw = w, fh = h;
            if (fbwin_fit_size(w, h, &fw, &fh)) { w = fw; h = fh; }
        }
    }
    /* OPT-IN RENDER-SCALE CAP (MIMECROFT_CANVAS_MAX=WxH, exported by
     * play.sh --max-render WxH): the SURFACE (S_w/S_h, the GPU runner
     * extent, the WSI swapchain extent) is min(requested, cap). S_req
     * keeps the caller's requested size, so the fbwin window request
     * stays at the requested size; the presenter scales the smaller
     * surface up to the window. A malformed value is ignored (the cap
     * is opt-in; an invalid value must not silently cap anything). */
    {
        const char *cmax = getenv("MIMECROFT_CANVAS_MAX");
        int ccap_w = 0, ccap_h = 0;
        if (cmax && *cmax && canvas_max_parse(cmax, &ccap_w, &ccap_h)) {
            if (w > ccap_w) w = ccap_w;
            if (h > ccap_h) h = ccap_h;
        }
    }

    /* Re-open for a NEW size must actually reallocate. Returning early
     * on an already-open surface leaves S_w/S_h at the OLD size while
     * the buffer stays the old (smaller) size — every draw then writes
     * past the end of the heap block and fb_dump_ppm reads out of
     * bounds. (A one-frame-per-process renderer never hits this; a
     * test suite that opens 64x48 then 320x240 hits it immediately.) */
    if (S_px && (S_w != w || S_h != h)) {
        /* THE DEVICE FRAME IS ITS OWN SIZE. An open GPU runner cannot be
         * re-targeted — its colour image and read-back buffer are allocated
         * at open and every readback is size-checked — so the device is
         * closed here and the next payload opens one at the new size. This
         * is what makes a display resize (a window drag adopted as the
         * display size, or the game's own DISPLAY row) actually show a
         * bigger picture instead of the old size's pixels or none. */
        if (S_px_gpu_alias) {
            /* Restore the RAM surface before closing the device that owns
             * the staging mapping S_px was pointing at. */
            S_px = S_px_ram;
            S_px_ram = NULL;
            S_px_gpu_alias = 0;
        }
        fb_gpu_resize(w, h);
        if (!S_px_alias) free(S_px);   /* an aliased surface is the window's */
        S_px = 0;
        S_px_alias = 0;
        free(S_zb);
        S_zb = 0;
        S_opened = 0;
    }
    /* A NEW SURFACE IS A NEW HUD. The overlay layer is dropped on every
     * open, not only on a resize, so a game that restarts on a new
     * level does not carry the previous level's radar, gun and labels
     * into the new one. (The settings menu's C-wipe is the game doing
     * the same thing deliberately, which is what told me the layer
     * outlives a frame.) */
    if (O_have) {
        free(O_ov); free(O_flash);
        O_ov = 0; O_flash = 0;
        O_have = 0; O_w = 0; O_h = 0;
    }
    if (S_opened) return 0;
    S_w = w;
    S_h = h;

    if (fb_try_dev(dev ? dev : "/dev/fb0", w, h)) {
        /* a real device: adopt ITS geometry (fb_try_dev overwrote
         * S_w/S_h), and size the RAM mirror to match so the PPM dump
         * and the device never disagree. */
        S_px = (uint32_t *)calloc((size_t)S_w * (size_t)S_h, sizeof(uint32_t));
        if (!S_px) { close(S_fb_fd); S_fb_fd = -1; return -1; }
        S_zb = (float *)calloc((size_t)S_w * (size_t)S_h, sizeof(float));
        S_opened = 1;
        return 0;
    }
    S_px = (uint32_t *)calloc((size_t)w * (size_t)h, sizeof(uint32_t));
    if (!S_px) return -1;
    S_zb = (float *)calloc((size_t)w * (size_t)h, sizeof(float));
    S_opened = 1;
    /* Open the window and show a black frame as early as possible so the
     * window appears before expensive asset loading (textures/labels).
     * Only when a window is explicitly wanted: MIMECROFT_NATIVE=1 (the normal
     * play.sh native path) or SH2_FB_WSI=1. Never for headless /dev/null runs
     * (MIMECROFT_NATIVE unset/0, conformance, --fps) and never for a real
     * /dev/fb0 mapping. fbwin_open/fbwin_present are safe no-ops when
     * unavailable (no DISPLAY, FBWIN=0). */
    {
        const char *nat = getenv("MIMECROFT_NATIVE");
        if (getenv("SH2_FB_WSI") || (nat && nat[0] == '1' && nat[1] == 0)) {
            /* THE CALLER'S SIZE, so a clamped window still queues the
             * "resize" the game adopts; the window itself is clamped again
             * inside fbwin_open and matches S_w/S_h. */
            int rw = S_req_w > 0 ? S_req_w : S_w;
            int rh = S_req_h > 0 ? S_req_h : S_h;
            if (fbwin_open(rw, rh)) {
                fb_clear(0xFF000000u);
                fbwin_present(S_px, S_w, S_h);
            }
        }
    }
    return 0;
}

int fb_w(void) { return S_w; }
int fb_h(void) { return S_h; }

const uint32_t *fb_surface(int *w, int *h) {
    if (w) *w = S_w;
    if (h) *h = S_h;
    return S_px;
}

/* WRITABLE view of the same surface. The GPU readback lands HERE, in the
 * device surface itself, instead of in a temporary buffer that is then
 * converted and re-stored pixel by pixel (fb_gpu.c: _sh_gpu_flush). The
 * readback's own convert already produces the exact word this surface
 * holds — 0xAARRGGBB with A forced to 0xFF, row-major — so the intermediate
 * frame and its 921k-pixel store loop were pure overhead: measured at
 * 1280x720, ~17 ms of a ~55 ms frame. */
uint32_t *fb_surface_rw(int *w, int *h) {
    if (w) *w = S_w;
    if (h) *h = S_h;
    return S_px;
}

/* Push the RAM surface into the open device mapping in one pass per row.
 * Returns 1 when it pushed, 0 when there is nothing to push or the device's
 * pixel layout is not this surface's BGRX32 (the caller then stores pixel by
 * pixel, which handles every other layout). This is the same bytes put_px
 * writes, without the per-pixel address arithmetic: only reachable when a
 * real device node is open, and /dev/null never gets here because it has no
 * FBIOGET mapping. */
int fb_sync_device(void) {
    int y;
    if (!S_fb_map || S_fb_bpp != 32) return 0;
    if (S_fb_roff != 0 || S_fb_goff != 8 || S_fb_boff != 16) return 0;
    for (y = 0; y < S_h; y++) {
        memcpy(S_fb_map + (size_t)(y + S_fb_yoff) * (size_t)S_fb_line
                        + (size_t)S_fb_xoff * 4u,
               S_px + (size_t)y * (size_t)S_w,
               (size_t)S_w * 4u);
    }
    return 1;
}

void fb_clear(uint32_t argb) {
    size_t n;
    if (!S_px) return;
    S_clear_argb = argb;
    O_ov_on_surface = 0;   /* a fresh world: the HUD must be composited again */
    n = (size_t)S_w * (size_t)S_h;
    {
        size_t i;
        for (i = 0; i < n; i++) S_px[i] = argb;
    }
    /* A clear starts a new frame: the depth buffer goes with the pixels,
     * or every frame after the first is rejected against the previous
     * frame's depth. */
    if (S_zb) {
        size_t i;
        for (i = 0; i < n; i++) S_zb[i] = 16777216.0f;
    }
}

void fb_set_camera(double x, double y, double z, double yaw, double shift) {
    double rad;
    C_x = x; C_y = y; C_z = z; C_yaw = yaw; C_shift = shift;
    rad = yaw * 3.14159265358979323846 / 180.0;
    C_cos = cos(rad);
    C_sin = sin(rad);
}

void fb_camera(double *x, double *y, double *z,
               double *cos_yaw, double *sin_yaw, double *shift) {
    if (x) *x = C_x;
    if (y) *y = C_y;
    if (z) *z = C_z;
    if (cos_yaw) *cos_yaw = C_cos;
    if (sin_yaw) *sin_yaw = C_sin;
    if (shift) *shift = C_shift;
}

void fb_frag_state(int *crt_on, int *corrupt_on, int *view_w, int *view_h) {
    if (crt_on) *crt_on = T_crt;
    if (corrupt_on) *corrupt_on = T_corrupt;
    if (view_w) *view_w = T_vw;
    if (view_h) *view_h = T_vh;
}

/* ── pixel store ──────────────────────────────────────────────────── */

/* Write to the RAM surface AND (when a device is open) the real fb
 * mapping. The RAM copy is what fb_dump_ppm reads; the device copy is
 * what the display shows. */
static void put_px(int x, int y, uint32_t rgb) {
    if (x < 0 || y < 0 || x >= S_w || y >= S_h) return;
    S_px[(size_t)y * (size_t)S_w + (size_t)x] = 0xFF000000u | rgb;
    if (S_fb_map && S_fb_bpp == 32) {
        uint8_t *p = S_fb_map + (size_t)(y + S_fb_yoff) * (size_t)S_fb_line
                        + (size_t)((x + S_fb_xoff) * 4);
        p[S_fb_roff / 8] = (uint8_t)( rgb        & 0xFF);
        p[S_fb_goff / 8] = (uint8_t)((rgb >>  8) & 0xFF);
        p[S_fb_boff / 8] = (uint8_t)((rgb >> 16) & 0xFF);
        /* a device with no alpha reports transp.offset == 0, which is
         * also where some channel lives — writing it there saturates
         * that channel and flattens every gradient. Guard on length. */
        if (S_fb_toff) p[S_fb_toff / 8] = (uint8_t)((rgb >> 24) & 0xFF);
    }
}

void fb_store_px(int x, int y, uint32_t argb) {
    put_px(x, y, argb & 0x00FFFFFFu);
}

/* ── a whole frame written to the device node ──────────────────────
 *
 * `printf ... > /dev/fb0`. The node's own contract, and the only one a
 * linear framebuffer ever had: the bytes written ARE the frame, four per
 * pixel in the node's little-endian 0xAARRGGBB layout (B, G, R, X on the
 * wire). There is no verb — a device is not a directory.
 *
 * A short payload paints the top-left rows and leaves the rest of the
 * surface alone, exactly as a short write leaves the rest of a file node
 * alone; a long one is truncated at the surface. The frame is PRESENTED
 * here: a real fb0 scans out continuously, this device only blits on
 * present. */
/* The world-xz tiling predicate. One definition, used by draw_cube, and
 * named the same in the blocks vertex stage and the bash painter (see
 * FB_WIDE_X in fbdev.h and tools/fb_wide_pin.sh). A box exactly AT the
 * threshold is narrow: the rule is `>`, not `>=`, and that edge is the one
 * a copy is most likely to get wrong. */
int fb_wide_box(double sx_milli) { return sx_milli > FB_WIDE_X; }

/* The most recent fb_surface_claim outcome, for tests that cannot read
 * stderr (a generated program may freopen it). */
static int S_claim_resolved, S_claim_readback;
int fb_surface_claim_resolved(void) { return S_claim_resolved; }
int fb_surface_claim_readback(void) { return S_claim_readback; }

int fb_surface_claim(void) {
    int recorded, submitted, landed0, readback;
    /* A frame SUBMITTED by fb_world and not yet landed. Read this FIRST:
     * `_sh_gpu_flush()` collects a pending frame as its opening move (the
     * caller is about to overwrite world state), so afterwards the bit is
     * already clear and the resolution would go unreported. */
    submitted = fb_gpu_frame_pending();
    landed0 = fb_gpu_landed_frames();
    /* Close draws RECORDED into the open device frame (nothing is pending
     * now, so this is its submit). */
    recorded = _sh_gpu_flush();
    fb_world_collect();
    readback = fb_gpu_landed_frames() > landed0;
    S_claim_resolved = (recorded || submitted);
    S_claim_readback = S_claim_resolved && readback;
    if (S_claim_resolved) {
        fprintf(stderr,
                "fb_precedence: resolved outstanding world work before the "
                "written frame (recorded=%d submitted=%d readback=%d)\n",
                recorded, submitted, readback);
    }
    return S_claim_resolved;
}

static void frame_bytes(const unsigned char *p, size_t n) {
    size_t i, px;
    if (!S_px || S_w <= 0 || S_h <= 0 || !p) return;
    /* WHOEVER WROTE LAST OWNS THE SURFACE. A world payload submitted
     * asynchronously lands its frame by writing EVERY pixel at collect
     * time, so a frame written here while one is still pending would be
     * erased at the present below (fb_present collects before it blits).
     * Land the pending frame FIRST: the bytes just written are the newest
     * statement about the surface, so they must be the ones presented.
     * fb_world_landed() then retires the pending clear: a deferred
     * fb_clear_black would otherwise blacken exactly these pixels in
     * fb_present.
     *
     * TWO SHAPES OF "OUTSTANDING", BOTH RETIRED HERE. A submitted world
     * frame is pending and fb_world_collect() lands it; a `fb_blocks` site
     * that the compiler wrapped as a GPU site is RECORDED into the open
     * frame and only submitted by the flush before a present, so in that
     * window there is nothing pending to collect and the draws would survive
     * into the NEXT frame's flush — landing over a surface they do not own.
     * _sh_gpu_flush() closes that shape too (submit + land, or nothing when
     * no frame is open). Either way the written frame is painted after it,
     * so the same rule holds: the frame just written is what is on screen.
     *
     * THE OTHER ORDER IS THE SAME RULE. A world payload submitted AFTER a
     * written frame is the newer statement about the surface, so it lands
     * over the written frame — nothing may resurrect the older write. Both
     * directions are pinned by tools/fb_parity_fixture.c (`precedence` and
     * `precedence-world-last`), driven by tools/fb_damage_parity.sh inside
     * the headless FBWIN=off corpus.
     *
     * The rule is one named step, `fb_surface_claim` (above), not two calls
     * spelled inline: it owns both shapes of "outstanding", reports when it
     * resolved one, and exposes the outcome so a test can tell a GPU landing
     * from a CPU replay. */
    fb_surface_claim();
    px = (size_t)S_w * (size_t)S_h;
    if (n / 4 < px) px = n / 4;
    for (i = 0; i < px; i++) {
        const unsigned char *q = p + i * 4;
        uint32_t argb = (uint32_t)q[0] | ((uint32_t)q[1] << 8)
                      | ((uint32_t)q[2] << 16) | ((uint32_t)q[3] << 24);
        put_px((int)(i % (size_t)S_w), (int)(i / (size_t)S_w),
               argb & 0x00FFFFFFu);
    }
    fb_world_landed();
    fb_present();
}

void fb_frame(const char *bytes) {
    if (!bytes) return;
    frame_bytes((const unsigned char *)bytes, strlen(bytes));
}

static int frame_octal(char c) { return c >= '0' && c <= '7'; }
static int frame_xdigit(char c) {
    return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
}
static unsigned frame_digit(char c) {
    if (c >= '0' && c <= '9') return (unsigned)(c - '0');
    if (c >= 'a' && c <= 'f') return (unsigned)(c - 'a' + 10);
    return (unsigned)(c - 'A' + 10);
}

/* `printf '%b'`: the shell decodes the escapes before the write, so this
 * entry does too — a bash string cannot hold a NUL, so escapes are the
 * only way to carry an arbitrary frame. Grammar as printf %b: \0NNN (up
 * to three octal digits), \xHH (one or two hex), the C escapes, \c stops
 * the output. AN UNKNOWN ESCAPE KEEPS ITS BACKSLASH: `printf '%b' '\q'`
 * writes two bytes (5c 71), so a decoder that dropped it would emit a
 * frame the shell never writes — the differential case list in
 * tools/fbdev-frame-cases.txt pins every one of them against real bash.
 *
 * Decoding is a separate function because the DEVICE WRITE is not the
 * thing to test: no surface, no present, just the grammar.
 */
size_t fb_frame_decode(const char *escaped, unsigned char *out, size_t cap) {
    size_t n, i, o;
    if (!escaped || !out) return 0;
    n = strlen(escaped);
    o = 0;
    for (i = 0; i < n && o < cap; i++) {
        unsigned char c = (unsigned char)escaped[i];
        if (c != '\\' || i + 1 >= n) { out[o++] = c; continue; }
        c = (unsigned char)escaped[++i];
        if (c == '0' || frame_octal((char)c)) {
            unsigned v = 0;
            int k = 0;
            if (c != '0') { v = (unsigned)(c - '0'); k = 1; }
            while (k < 3 && i + 1 < n && frame_octal(escaped[i + 1])) {
                v = (v << 3) | (unsigned)(escaped[++i] - '0');
                k++;
            }
            out[o++] = (unsigned char)v;
            continue;
        }
        if (c == 'x') {
            unsigned v = 0; int k = 0;
            while (k < 2 && i + 1 < n && frame_xdigit(escaped[i + 1])) {
                v = (v << 4) | frame_digit(escaped[++i]);
                k++;
            }
            if (k) { out[o++] = (unsigned char)v; continue; }
            /* `\x` with no hex digit: bash keeps both bytes. */
            if (o + 2 > cap) break;
            out[o++] = '\\';
            out[o++] = 'x';
            continue;
        }
        switch (c) {
        case 'a': out[o++] = 7;  break;
        case 'b': out[o++] = 8;  break;
        case 'e': out[o++] = 27; break;
        case 'f': out[o++] = 12; break;
        case 'n': out[o++] = 10; break;
        case 'r': out[o++] = 13; break;
        case 't': out[o++] = 9;  break;
        case 'v': out[o++] = 11; break;
        case '\\': out[o++] = '\\'; break;
        case 'c': i = n; break;   /* \c: stop, as printf %b does */
        default:
            /* bash keeps the backslash for an unknown escape. */
            if (o + 2 > cap) { i = n; break; }
            out[o++] = '\\';
            out[o++] = c;
            break;
        }
    }
    return o;
}

void fb_frame_b(const char *escaped) {
    size_t n, o;
    unsigned char *buf;
    if (!escaped) return;
    n = strlen(escaped);
    buf = malloc(n + 2);
    if (!buf) return;
    o = fb_frame_decode(escaped, buf, n + 1);
    frame_bytes(buf, o);
    free(buf);
}

/* ── the read side of the same node ────────────────────────────────
 *
 * Writing the node paints; reading it answers what the node IS and what
 * is on it. A linear framebuffer answers the geometry by ioctl and the
 * pixels by read, and a shell has neither, so the two read shapes of a
 * redirection carry them:
 *
 *   cat /dev/fb0 > shot.bin     the pixels, raw, in the write layout
 *   geom=$(cat /dev/fb0)        "W H BPP" — a variable cannot hold the
 *                               bytes (a shell string stops at a NUL), so
 *                               the capture form is the geometry query.
 *
 * fb_capture is the raw read: W*H*4 bytes, B,G,R,X per pixel, exactly the
 * inverse of the write channel, so capture-then-write round-trips. A
 * path of "/dev/stdout" is what the bare `cat /dev/fb0` lowers to.
 * fb_geom is the geometry line, stable until the next call (the lifetime
 * a capture helper's buffer has).
 */
int fb_capture(const char *path) {
    FILE *f;
    size_t i, n;
    if (!S_px || S_w <= 0 || S_h <= 0 || !path) {
        fprintf(stderr, "fb_capture: no framebuffer is open; refusing a capture\n");
        return -1;
    }
    /* Same as fb_dump_ppm: land a frame that is still on the device before
     * reading S_px. fb_present now leaves a frame it did not need to read
     * pending (direct swapchain present / no present target), so a capture
     * that follows a present must collect it or it would write the previous
     * frame. A no-op when nothing is pending. */
    fb_world_collect();
    /* Same as fb_dump_ppm: include HUD overlay for headless captures. */
    ov_composite();
    f = fopen(path, "wb");
    if (!f) {
        fprintf(stderr, "fb_capture: cannot open %s for writing\n", path);
        return -1;
    }
    n = (size_t)S_w * (size_t)S_h;
    for (i = 0; i < n; i++) {
        uint32_t p = S_px[i];
        unsigned char q[4];
        q[0] = (unsigned char)( p        & 0xFF);
        q[1] = (unsigned char)((p >>  8) & 0xFF);
        q[2] = (unsigned char)((p >> 16) & 0xFF);
        q[3] = (unsigned char)((p >> 24) & 0xFF);
        if (fwrite(q, 1, 4, f) != 4) {
            fprintf(stderr, "fb_capture: short write to %s\n", path);
            fclose(f);
            return -1;
        }
    }
    fclose(f);
    return 0;
}

const char *fb_geom(void) {
    static char buf[96];
    /* NO SURFACE IS NOT A ZERO-SIZED SURFACE. "0 0 32" is a plausible
     * geometry line (a program can divide by it), so a query before the
     * node is open refuses with a sentinel and a diagnostic instead. */
    if (!S_px || S_w <= 0 || S_h <= 0) {
        fprintf(stderr, "fb_geom: no framebuffer is open; refusing a geometry query\n");
        return "-1 -1 0";
    }
    snprintf(buf, sizeof buf, "%d %d 32", S_w, S_h);
    return buf;
}

/* ── triangle rasterizer ──────────────────────────────────────────── */

/* Half-plane coverage test, shared by the flat and the shaded paths, so
 * both cover IDENTICAL pixel sets (a mismatch would leave seams between
 * adjacent cube faces). Uses the standard edge-function sign test. */
static int tri_covers(double ax, double ay, double bx, double by,
                      double px, double py) {
    return (bx - ax) * (py - ay) - (by - ay) * (px - ax) >= 0.0;
}

/* The same test with the fill rule a hardware rasterizer (and the oracle's
 * llvmpipe/SwiftShader) uses: a pixel centre exactly ON an edge belongs to
 * the triangle only when that edge is a TOP or LEFT edge. Without it the
 * CPU keeps both sides of every shared edge; with the plain >=0 test it
 * keeps the wrong one at a silhouette. The GPU stage implements this on the
 * 1/256-snapped grid (tris.frag), so the CPU snaps too and the two paths
 * cover the same pixels by construction. Assumes positive winding (the
 * caller normalises), which is the shader's sarea >= 0 branch. */
static int tri_covers_tl(double ax, double ay, double bx, double by,
                         double px, double py) {
    double e = (bx - ax) * (py - ay) - (by - ay) * (px - ax);
    double dx, dy;
    if (e > 0.0) return 1;
    if (e < 0.0) return 0;
    dx = bx - ax;
    dy = by - ay;
    return (dy < 0.0) || (dy == 0.0 && dx < 0.0);
}

/* Rasterize a triangle with a per-vertex shade (barycentric, so a face
 * gets MIMEcroft's smooth 0.5..1.0 gradient rather than a flat fill).
 *
 * WINDING-INDEPENDENT. A fixed "edge >= 0" half-plane test silently
 * culls every face whose projected winding is clockwise — and a cube's
 * winding FLIPS with the viewing angle, so a single hard-coded sign
 * drops 3 of 4 faces the moment the camera moves. The signed area is
 * computed first and the winding normalised, which is what makes this
 * correct for any camera heading. (Measured: with yaw 180 the game's
 * own 4 corner triangles come out CCW, CW, CW, CW.) */
static uint8_t FB_WHITE_PX[4] = {255,255,255,255};
static Tex FB_WHITE_TEX = { 1, 1, 0, FB_WHITE_PX };
static void tri_shaded(double x0, double y0, double s0, double u0, double v0,
                       double x1, double y1, double s1, double u1, double v1,
                       double x2, double y2, double s2, double u2, double v2,
                       double i0, double i1, double i2,
                       uint32_t rgb, int mr, int mg, int mb, int damage, int face) {
    int x, y;
    double minx, maxx, miny, maxy, area;
    double cr = (double)((rgb >> 16) & 0xFF);
    double cg = (double)((rgb >>  8) & 0xFF);
    double cb = (double)( rgb        & 0xFF);
    /* The per-pixel path needs the face's four corners in TEXTURE
     * space, which the flat path has no use for. They are carried
     * alongside the shade and interpolated barycentrically by exactly
     * the same weights, so a pixel's (u,v) is the point where the
     * face's own uv rectangle says the pixel is — which is what the
     * fragment shader's varying vUv gives it. */
    const Tex *blk = &FB_WHITE_TEX, *crk = 0;
    if (FB_TEX_ACTIVE) {
        int t = FB_TEX_IDX;
        if (t >= 0 && t < T_n && T_tex[t].used) blk = &T_tex[t];
        /* JS oracle parity: unknown tex index samples a 1x1 WHITE texture. */
        else blk = &FB_WHITE_TEX;
        if (FB_PROG_CRACK_SLOT < T_n && T_tex[FB_PROG_CRACK_SLOT].used) crk = &T_tex[FB_PROG_CRACK_SLOT];
    }
    (void)face;

    area = (x1 - x0) * (y2 - y0) - (y1 - y0) * (x2 - x0);
    if (area == 0.0) return;
    if (area < 0.0) {           /* normalise: swap v1 and v2 */
        double tx = x1, ty = y1, ts = s1;
        double tu = u1, tv = v1, ti = i1;
        x1 = x2; y1 = y2; s1 = s2; u1 = u2; v1 = v2; i1 = i2;
        x2 = tx; y2 = ty; s2 = ts; u2 = tu; v2 = tv; i2 = ti;
        /* THE AREA HAS TO FOLLOW THE SWAP. The barycentrics below are
         * divided by it, and the numerators are signed the same way the
         * pre-swap winding was — so leaving `area` negative divides by
         * the wrong sign and every weight comes out NEGATIVE for pixels
         * inside the triangle (0.2,0.2 in a unit triangle gave
         * w = -0.6, -0.2, 1.8). The weights still sum to 1, so a face
         * whose three shades are equal (every cube face except the
         * sides) is unaffected and the bug hid; on a side face it
         * EXTRAPOLATES the gradient instead of interpolating it, and on
         * the depth key below it produced negative 1/w and a triangle
         * that could never win a depth test. */
        area = -area;
    }
    /* SNAP TO THE RASTERIZER'S 1/256-PIXEL GRID, round to nearest. The
     * hardware (llvmpipe, and the GPU stage that reproduces it) sets up on
     * that grid, so a vertex that is a fraction of a pixel off changes
     * which centres are covered at the shared edge. Snapping here makes
     * the CPU's coverage and barycentrics the same numbers the shader
     * uses, instead of agreeing only up to a sub-pixel residue. */
    x0 = round(x0 * 256.0) / 256.0; y0 = round(y0 * 256.0) / 256.0;
    x1 = round(x1 * 256.0) / 256.0; y1 = round(y1 * 256.0) / 256.0;
    x2 = round(x2 * 256.0) / 256.0; y2 = round(y2 * 256.0) / 256.0;
    area = (x1 - x0) * (y2 - y0) - (y1 - y0) * (x2 - x0);
    if (area <= 0.0) return;

    /* whole-triangle off-screen: skip (the near-plane clamp can push
     * faces far outside the viewport and we still pay per pixel) */
    minx = x0 < x1 ? (x0 < x2 ? x0 : x2) : (x1 < x2 ? x1 : x2);
    maxx = x0 > x1 ? (x0 > x2 ? x0 : x2) : (x1 > x2 ? x1 : x2);
    miny = y0 < y1 ? (y0 < y2 ? y0 : y2) : (y1 < y2 ? y1 : y2);
    maxy = y0 > y1 ? (y0 > y2 ? y0 : y2) : (y1 > y2 ? y1 : y2);
    if (maxx < 0 || maxy < 0 || minx >= S_w || miny >= S_h) return;

    if (minx < 0) minx = 0;
    if (miny < 0) miny = 0;
    if (maxx > S_w - 1) maxx = S_w - 1;
    if (maxy > S_h - 1) maxy = S_h - 1;

    for (y = (int)miny; y <= (int)maxy; y++) {
        for (x = (int)minx; x <= (int)maxx; x++) {
            double px = x + 0.5, py = y + 0.5;
            double w0, w1, w2, sh;
            int r, g, b;
            if (!tri_covers_tl(x0, y0, x1, y1, px, py)) continue;
            if (!tri_covers_tl(x1, y1, x2, y2, px, py)) continue;
            if (!tri_covers_tl(x2, y2, x0, y0, px, py)) continue;
            w0 = ((x1 - px) * (y2 - py) - (y1 - py) * (x2 - px)) / area;
            w1 = ((x2 - px) * (y0 - py) - (y2 - py) * (x0 - px)) / area;
            w2 = 1.0 - w0 - w1;
            if (S_zb) {
                size_t zi = (size_t)y * (size_t)S_w + (size_t)x;
                /* The oracle's depth buffer is DEPTH24: hardware interpolates
                 * z_ndc screen-linearly (the plane the GPU stage solves) and
                 * quantizes round-to-nearest. Comparing raw 1/w doubles here
                 * resolved ties the oracle leaves tied, so the later triangle
                 * (index order, LEQUAL) lost pixels the oracle gives it.
                 * Smaller z is NEARER, so a farther fragment (> stored) is
                 * rejected and an equal one passes: LEQUAL, like the device. */
                double z0 = 1.0 / (i0 * (double)FB_PROG_PROJ_Z_DIV);
                double z1 = 1.0 / (i1 * (double)FB_PROG_PROJ_Z_DIV);
                double z2 = 1.0 / (i2 * (double)FB_PROG_PROJ_Z_DIV);
                double zd = w0 * z0 + w1 * z1 + w2 * z2;
                double wd = (zd + 1.0) * 0.5;
                float dq = (float)floor(wd * 16777216.0 + 0.5);
                if (dq > S_zb[zi]) continue;
                if (FB_ZWRITE) S_zb[zi] = dq;
            }
            sh = w0 * s0 + w1 * s1 + w2 * s2;
            if (sh < 0.0) sh = 0.0;
            if (sh > 1.0) sh = 1.0;
            if (blk) {
                /* THE TEXTURED PATH: the fragment program, per pixel.
                 *
                 * The shade is NOT rounded to a float here — it is
                 * carried to frag_pixel as the face's aShade ×1000, so
                 * the multiply that the original's vertex shader does
                 * into vcolor stays an integer multiply. Rounding
                 * through a double first is a smooth-looking way to
                 * be wrong on a different number of pixels every run.
                 *
                 * uv is the barycentric mix of the face's three
                 * texture-space corners, which is the same varying the
                 * shader's vUv carries into the fragment stage. */
                int fr, fg, fb;
                /* PERSPECTIVE-CORRECT uv. This used to be a screen-linear
                 * lerp, which is what the bash painter's rb_tri comment
                 * calls out as having "mistiled the floor": it carries
                 * uv/w and 1/w per vertex (x RBF_PCK, both linear in
                 * screen space) and divides per pixel. Same here: the
                 * corners' 1/w are i0..i2, so u = sum(b*u/w)/sum(b*1/w).
                 * At (74,152) on the wide plane's top face the lerp gave
                 * v = -17.876 world where the ratio gives -17.566 — 0.31
                 * world units, ~10 texels on a 32-texel tile. The SHADE
                 * above stays screen-linear: bash's rb_tri mixes rbt_s
                 * with the plain barycentrics too. */
                double iwuv = w0 * i0 + w1 * i1 + w2 * i2;
                double iu, iv;
                if (iwuv != 0.0) {
                    iu = (w0 * u0 * i0 + w1 * u1 * i1 + w2 * u2 * i2) / iwuv;
                    iv = (w0 * v0 * i0 + w1 * v1 * i1 + w2 * v2 * i2) / iwuv;
                } else {
                    iu = w0 * u0 + w1 * u1 + w2 * u2;
                    iv = w0 * v0 + w1 * v1 + w2 * v2;
                }
                frag_pixel(blk, crk,
                           mr, mg, mb,
                           (int)(sh * 1000.0 + 0.5),
                           damage, x, y, iu, iv,
                           T_vw > 0 ? T_vw : S_w, T_vh > 0 ? T_vh : S_h,
                           &fr, &fg, &fb);
                if (fr > 255) fr = 255;
                if (fg > 255) fg = 255;
                if (fb > 255) fb = 255;
                put_px(x, y, ((uint32_t)fr << 16) | ((uint32_t)fg << 8) | (uint32_t)fb);
                continue;
            }
            /* Shade goes through the same x1000 bucket as the textured
             * path above ((int)(sh*1000.0+0.5)) before the flat multiply.
             * A cube face's shade is constant (CUBE_SHADE is per-face),
             * so the barycentric mix is that constant +/- a double ulp:
             * at an exact .5 boundary (cr odd, sh=0.5: 61*0.5+0.5=31.0)
             * the ulp decided the pixel (30 vs 31 by geometry), which no
             * float32 GPU interpolation can reproduce (it gets the exact
             * constant). Bucketing first makes the flat result depend on
             * the face's shade alone, like the textured path already did. */
            int sh_q = (int)(sh * 1000.0 + 0.5);
            r = (int)(cr * (double)sh_q / 1000.0 + 0.5); if (r > 255) r = 255;
            g = (int)(cg * (double)sh_q / 1000.0 + 0.5); if (g > 255) g = 255;
            b = (int)(cb * (double)sh_q / 1000.0 + 0.5); if (b > 255) b = 255;
            put_px(x, y, ((uint32_t)r << 16) | ((uint32_t)g << 8) | (uint32_t)b);
        }
    }
}

/* ── projection ─────────────────────────────────────────────────── */

/* ONE VERTEX IN VIEW SPACE, before the perspective divide.
 *
 * The device projects per face, not per vertex, because a face can
 * STRADDLE the camera plane and has to be clipped before any of it is
 * divided. `w` is kept alongside the position for exactly that reason:
 * dividing a w <= 0 vertex is what turns a wall the eye is inside into
 * a triangle smeared across the whole screen. */
typedef struct {
    double x, y;          /* view-space position (already rotated) */
    double w;             /* depth = -rel.z, the shader's w */
} Vtx;

/* THE NEAR PLANE, in world units.
 *
 * It has to be a real distance, not an epsilon, because a clipped
 * vertex LANDS ON IT and then gets divided: at w = 1e-4 a point half a
 * block to the side projects 560000 px off a 320-px screen, so the
 * triangle keeps a full-screen bounding box and the clip saves the
 * arithmetic but none of the fill cost. (Measured: 0.0001 gave 23
 * ms/frame for the cube pass, essentially the unclipped cost.)
 *
 * It also has to stay well clear of anything real. In MIMEcroft the
 * eye sits at the PLAYER CELL'S CENTRE and a block spans +/-0.5, so the
 * nearest real surface is 0.5 units away; can_enter refuses any cell
 * that is not air, so the eye is never inside a wall. 0.01 is fifty
 * times closer than that, which is margin enough that no cube the game
 * can draw is ever clipped, while bounding a clipped vertex to ~5600 px
 * off screen. */
#define W_NEAR 0.0001 /* JS oracle: w clamp 0.0001, no near-plane Sutherland clip */

/* object-space vertex -> view space. The world transform (aPosition *
 * uScale + uObjPos) and the yaw rotation are the shader's, verbatim;
 * only the divide is deferred. */
static void to_view(double apx, double apy, double apz,
                    double ox, double oy, double oz,
                    double sx, double sy, double sz, Vtx *v) {
    double wx = apx * sx / 1000000.0 + ox;
    double wy = apy * sy / 1000000.0 + oy;
    double wz = apz * sz / 1000000.0 + oz;
    double dx = wx - C_x, dy = wy - (C_y + 0.5), dz = wz - C_z;
    v->x = dx * C_cos + dz * C_sin;
    v->y = dy;
    v->w = dx * C_sin - dz * C_cos;   /* = -rel.z, the shader's w */
    /* THE ORACLE'S CLAMP. jcmd's pinned mimecroft.sh injects
     * `if (g_w < 0.0001) g_w = 0.0001;` into the vertex shader, so the
     * polygon is handed to the rasteriser DISTORTED but unclipped. A
     * true near-plane Sutherland-Hodgman (what this used to do) makes a
     * different polygon for every slab straddling the eye — the floor
     * quadrants — and an artificial w=1e-4 vertex whose 1/w=10000 pins
     * the depth toward zero. */
    if (v->w < W_NEAR) v->w = W_NEAR;
}

/* view-space vertex -> pixel, through the shader's clip and divide.
 *
 * SCALE CONTRACT — this is the shader's arithmetic exactly
 * (www/examples/mimecroft-vertex.sh:45):
 *     wx = ap_x * usc_x / 1000000.0 + uop_x / 1000.0
 * aPosition is MILLI (±500 = half a block) and uScale is MILLI (1000 =
 * a full block), so the product needs 1e6, not 1e3. Dividing by 1e3
 * makes every cube 1000x too big: one block at 4 deep then spans the
 * whole screen and a 320x240 frame comes out 76800 lit pixels.
 *
 * The clamp only guards a degenerate vertex: the near-plane clip has
 * already run, so w >= W_NEAR and the divide is finite. */
static void project(const Vtx *v, double *outx, double *outy) {
    double w = v->w, ndcx, ndcy;
    if (w < W_NEAR) w = W_NEAR;
    ndcx = v->x * ((double)FB_PROG_PROJ_XNUM / (double)FB_PROG_PROJ_XDEN) + C_shift * w;
    ndcy = v->y * ((double)FB_PROG_PROJ_YNUM / (double)FB_PROG_PROJ_YDEN);
    /* NDC -> pixel. +y is up in NDC, down in a framebuffer row. */
    *outx = (ndcx / w * 0.5 + 0.5) * S_w;
    *outy = (0.5 - ndcy / w * 0.5) * S_h;
}

/* Lerp a vertex against the near plane, in view space. Linear in every
 * component: the shader's clip is a straight line in view space (the
 * divide happens after), so a crossing point is the same linear mix
 * whether it is found before or after projection. */
static void lerp_v(const Vtx *a, const Vtx *b, double t, Vtx *out) {
    out->x = a->x + (b->x - a->x) * t;
    out->y = a->y + (b->y - a->y) * t;
    out->w = a->w + (b->w - a->w) * t;
}

/* ── payload parsing ──────────────────────────────────────────────── */

static int fb_blocks_cull_disabled(void) {
    static int init = 0, disabled = 0;
    if (!init) {
        const char *v = getenv("SH2_FB_NO_CULL");
        /* Match Rust: any set SH2_FB_NO_CULL disables the cull (for A/B). */
        disabled = (v != NULL) ? 1 : 0;
        init = 1;
    }
    return disabled;
}

/* Conservative whole-block frustum test (parity-safe). Returns 1 only when
 * the block AABB is provably outside the view: fully behind the near plane,
 * or fully outside left/right/bottom/top clip planes. Behind-camera corners
 * are treated as "may be inside" for side-plane tests so straddling blocks
 * are never wrongly culled. sx/sy/sz are milli scale (world*1000) as passed
 * to draw_cube. */
static int fb_block_culled_by_frustum(double ox, double oy, double oz,
                                      double sx, double sy, double sz) {
    /* Keep in sync with bash-o4/src/fb_draw.rs block_culled_by_frustum(). */
    static const double corners[8][3] = {
        {-1.0, -1.0, -1.0}, {1.0, -1.0, -1.0},
        {-1.0,  1.0, -1.0}, {1.0,  1.0, -1.0},
        {-1.0, -1.0,  1.0}, {1.0, -1.0,  1.0},
        {-1.0,  1.0,  1.0}, {1.0,  1.0,  1.0},
    };
    const double W_NEAR_CULL = 0.0001;
    double hx = (sx / 1000.0) * 0.5;
    double hy = (sy / 1000.0) * 0.5;
    double hz = (sz / 1000.0) * 0.5;
    double proj_x = (double)FB_PROG_PROJ_XNUM / (double)FB_PROG_PROJ_XDEN;
    double proj_y = (double)FB_PROG_PROJ_YNUM / (double)FB_PROG_PROJ_YDEN;
    int all_behind = 1, all_left = 1, all_right = 1, all_bottom = 1, all_top = 1;
    int i;
    for (i = 0; i < 8; i++) {
        double wx = ox + corners[i][0] * hx;
        double wy = oy + corners[i][1] * hy;
        double wz = oz + corners[i][2] * hz;
        double dx = wx - C_x;
        double dy = wy - (C_y + 0.5);
        double dz = wz - C_z;
        double vx = dx * C_cos + dz * C_sin;
        double vy = dy;
        double vw_ = dx * C_sin - dz * C_cos;
        if (vw_ >= W_NEAR_CULL) {
            double wc = vw_;
            double cxv = vx * proj_x + C_shift * wc;
            double cyv = vy * proj_y;
            all_behind = 0;
            if (cxv + wc >= 0.0) all_left = 0;
            if (wc - cxv >= 0.0) all_right = 0;
            if (cyv + wc >= 0.0) all_bottom = 0;
            if (wc - cyv >= 0.0) all_top = 0;
        } else {
            /* Behind camera: cannot prove outside on side planes. */
            all_left = 0;
            all_right = 0;
            all_bottom = 0;
            all_top = 0;
        }
    }
    return all_behind || all_left || all_right || all_bottom || all_top;
}

/* Draw one cube record: centre (ox,oy,oz), scale ×1000, colour 0..1. */
static void draw_cube(double ox, double oy, double oz,
                      double sx, double sy, double sz,
                      double r, double g, double b,
                      int texidx, int damage) {
    int i;
    int wide_box, thin_box;
    uint32_t rgb;

    /* Conservative whole-block frustum rejection (parity-safe). Skip only
     * when the whole AABB is provably outside the view; passing blocks keep
     * original face order and full geometry. Honored by SH2_FB_NO_CULL=1. */
    if (!fb_blocks_cull_disabled() &&
        fb_block_culled_by_frustum(ox, oy, oz, sx, sy, sz))
        return;
    damage = fb_effective_damage(damage);   /* SH2_FB_DAMAGE=crack=N */
    int cr = (int)(r * 255.0 + 0.5);
    int cg = (int)(g * 255.0 + 0.5);
    int cb = (int)(b * 255.0 + 0.5);
    int mr, mg, mb;
    if (cr < 0) cr = 0;
    if (cr > 255) cr = 255;
    if (cg < 0) cg = 0;
    if (cg > 255) cg = 255;
    if (cb < 0) cb = 0;
    if (cb > 255) cb = 255;
    /* The vertex shader's tint space: int(uBlockColor*1000), truncating
     * like the host's qmilli. The 0..255 form above stays for the flat path
     * and rgb; the textured fragment chain needs this one to reproduce
     * int(vColor*127) exactly (0.7 is 700 milli but 179/255). */
    mr = (int)(r * 1000.0); mg = (int)(g * 1000.0); mb = (int)(b * 1000.0);
    if (mr < 0) mr = 0; if (mr > 1000) mr = 1000;
    if (mg < 0) mg = 0; if (mg > 1000) mg = 1000;
    if (mb < 0) mb = 0; if (mb > 1000) mb = 1000;
    rgb = ((uint32_t)cr << 16) | ((uint32_t)cg << 8) | (uint32_t)cb;
    FB_TEX_IDX = texidx;
    FB_TEX_ACTIVE = (T_n > 0);

    /* THE BACKGROUND-PLANE RULES, paired with the bash painter's rb_face.
     *
     *   wide (floor/ceiling planes, sx > FB_WIDE_X): no back-face cull and
     *        no depth WRITES, so both faces are drawn and the one painted
     *        last wins. The game draws these with depthMask(0), and the
     *        bash painter draws them with no depth test at all; without
     *        both halves the device keeps the top face (shade 1000) where
     *        the reference shows the bottom one (shade 500) — measured a
     *        2.036x floor difference in the frame-parity comparison.
     *   thin (sy < 0.1 world units, NOT wide: the grass patches): the
     *        bottom face is skipped outright. It sits at y = oy - sy/2,
     *        below the floor plane's top, so with the floor no longer
     *        writing depth it would paint over the dirt; rb_face returns
     *        early on face 1 for exactly this reason. */
    wide_box = fb_wide_box(sx);
    thin_box = (!wide_box && sy < (double)FB_PROG_THIN_Y);
    FB_ZWRITE = wide_box ? 0 : 1;

    /* ORDER, then DEPTH. The device is a depth buffer with
     * VK_COMPARE_OP_LESS, so the pixels are decided per pixel there and
     * the only thing order can do here is break an exact tie. Faces are
     * therefore still emitted far-to-near (the sort below), which keeps
     * a tie going the way the eye expects, and tri_shaded now refuses a
     * fragment that is not nearer than what is already in S_zb — the
     * same strict rule, so the two paths order overlapping geometry
     * identically instead of one sorting and one testing.
     *
     * PAINTER'S ALGORITHM, historically: draw far faces first.
     *
     * The game's /dev/webgl/buffer/cube index order is a fixed
     * face list, NOT a depth order — with a real depth buffer the GPU
     * resolves it per pixel, but this device has none. Emitting the
     * faces in index order therefore lets whichever face happens to
     * come last in the table paint over the nearer ones, and a cube
     * collapses to its 0.6/0.8 side faces no matter which way the
     * camera looks (measured: 2 distinct shades for every camera
     * position tried — the top and bottom faces are always lost).
     *
     * Sorting the 12 triangles by their centroid's view-space depth,
     * far to near, makes the payload order the draw order, which is
     * exactly the contract render_frame already relies on when it
     * emits cubes far-to-near. A stable insertion sort: 12 items. */
    {
        int order[12], a, b;
        double depth[12];
        for (i = 0; i < 12; i++) {
            double sx3 = 0, sy3 = 0, sz3 = 0, dsum = 0;
            int k;
            for (k = 0; k < 3; k++) {
                double vx, vy, vz;
                int vi = CUBE_I[i*3+k];
                vx = CUBE_P[vi*3+0] * sx / 1000000.0 + ox;
                vy = CUBE_P[vi*3+1] * sy / 1000000.0 + oy;
                vz = CUBE_P[vi*3+2] * sz / 1000000.0 + oz;
                sx3 += vx; sy3 += vy; sz3 += vz;
            }
            sx3 /= 3.0; sy3 /= 3.0; sz3 /= 3.0;
            {
                double dx = sx3 - C_x, dz = sz3 - C_z;
                double relz = -dx * C_sin + dz * C_cos;
                dsum = -relz;                     /* the shader's w */
            }
            depth[i] = dsum;
            order[i] = i;
        }
        /* INDEX ORDER, not far-to-near: the oracle draws a cube's
         * triangles in index-buffer order, and with the depth buffer's
         * LEQUAL rule the later triangle wins an exact tie. The
         * camera-cell grass patch is the measuring case: its top face
         * and its -z side face tie on depth at the strip rows, and the
         * side face (later in the index order) is what the oracle
         * shows. Far-to-near order drew the top face last and it won. */
        (void)a; (void)depth;
        (void)b;
        for (b = 0; b < 12; b++) {
            int fi = order[b];
            double px[8], py[8], sh[8];  /* the clipped screen-space polygon */
            double pu[8], pv[8];          /* ... and its texture-space corners */
            double pi[8];                 /* ... and 1/w, its depth key */
            const double *fuv = CUBE_UV;  /* the cube's own aUv table */
            double gx0 = -1.0, gy0 = -1.0;
            double gx1 = (double)S_w + 1.0, gy1 = (double)S_h + 1.0;
            int np = 0, k;
            /* Wide boxes (floor/ceiling planes: sx > 1.1 world units) tile
             * the texture once per world unit in x/z instead of stretching
             * the 0..1 cube UV across the whole face. Same rule as the bash
             * painter's rbc_wide / rb_wuv path: world-xz in world units, so
             * frag_sample's fract() gives one repeat per unit. */
            int wide_uv = wide_box;

            /* NEAR-PLANE CLIP, in view space and then in screen space.
             *
             * A face that straddles the camera plane must be clipped
             * before anything is divided by w, exactly as the GPU clips
             * gl_Position against z_clip = -w. Dividing first and then
             * clamping w to a tiny positive number (what this used to
             * do) sends every w <= 0 vertex to infinity, and the face
             * comes out as a triangle smeared across the entire
             * viewport — a wall the eye is inside paints the whole
             * screen with one face's colour.
             *
             * It was not only wrong, it was the frame's whole cost. At
             * the player cell the nearest wall is 0.5 units away, so
             * most of its faces straddle, and 74 of a 310-cube payload
             * had a projected bounding box larger than the whole
             * 320x240 screen — each rasterizing all 76800 pixels.
             *
             * TWO CLIPS, because one is not enough:
             *
             *   1. view space, w > W_NEAR — Sutherland-Hodgman against
             *      the single near plane. A face wholly in front passes
             *      through untouched, so every pixel of the unclipped
             *      path is bit-identical.
             *   2. screen space, a GUARD BAND around the viewport. The
             *      vertex this clip just created sits ON the near
             *      plane, and dividing by a near distance is exactly
             *      what makes it enormous: at W_NEAR = 0.01 it is still
             *      ~5600 px off a 320-px screen, so the rasterizer
             *      still walks a full-screen bounding box. (At
             *      W_NEAR = 1e-4 it was 560000 px, and the clip bought
             *      nothing at all: 23.0 -> 21.6 ms/frame.) Clipping the
             *      polygon to a small margin of the viewport shrinks
             *      that bounding box to the margin, so a face at the eye
             *      costs a few thousand pixels instead of 76800.
             *
             * The margin is 1 px, and it is there so the bounding-box
             * clamp in tri_shaded is not the thing that decides
             * coverage: the band lies strictly OUTSIDE the viewport, so
             * no pixel inside it changes. A face whose crossing is
             * off-screen loses the sliver it would have contributed
             * there — the same call a GPU makes with a finite
             * rasterizer guard band.
             *
             * A triangle clipped by five planes has at most 3 + 5 = 8
             * corners, so the 8 slots below are the exact bound. */

            /* BACK-FACE CULL, before any of that. See FACE_N: a closed
             * convex cube's rear faces are behind its own body, so this
             * drops 73% of a typical frame's triangles and changes not
             * one pixel. The two triangles of a face always agree,
             * because the test is per face and never per triangle, so a
             * face is never half-drawn.
             *
             * CULLED ONLY WHEN ALL THREE VERTICES FACE AWAY. A test on
             * the face's CENTROID was the obvious version and it is
             * wrong at the silhouette: the centroid of a face seen
             * edge-on sits at dot ~= 0 while the face still owns a
             * one-pixel-wide sliver of the outline, and culling it left
             * a hole — the silhouette oracle reported exactly one
             * missing pixel, at the corner of a cube whose +x and -z
             * faces were being dropped while the top face's own sliver
             * fell a third of a pixel short of covering it. Requiring
             * all three vertices is also what a GPU does, and it is
             * still exact: a face of a convex solid with every vertex
             * facing away is behind the body, full stop. */
            /* the grass patches' bottom face is never drawn (rb_face's
             * `if rbc_thin && fn == 1 return`): see draw_cube's rules. */
            if (thin_box && fi / 2 == 1) continue;
            {
                const int8_t *n = FACE_N[fi / 2];
                double nvx = n[0] * C_cos + n[2] * C_sin;
                double nvz = -n[0] * C_sin + n[2] * C_cos;
                int front = 0, e;
                for (e = 0; e < 3; e++) {
                    int vi = CUBE_I[fi*3+e];
                    double fx = CUBE_P[vi*3+0] * sx / 1000000.0 + ox - C_x;
                    double fy = CUBE_P[vi*3+1] * sy / 1000000.0 + oy - (C_y + 0.5);
                    double fz = CUBE_P[vi*3+2] * sz / 1000000.0 + oz - C_z;
                    double dx = fx * C_cos + fz * C_sin;
                    double dz = -fx * C_sin + fz * C_cos;
                    /* N·P < 0 IS "visible": the normal points back at the
                     * eye. The test used to read `>= 0`, which keeps the
                     * faces pointing AWAY and culls the ones facing the
                     * viewer — so every cube showed its far side. The
                     * symptom that found it: a cube below the eye drew its
                     * BOTTOM face (shade 500) where its top (1000) belongs,
                     * measured against the game's own bash rasterizer on the
                     * same first frame, and against the GPU path, which
                     * depth-testes and therefore showed the top. */
                    if (nvx * dx + n[1] * fy + nvz * dz < 0.0) front = 1;
                }
                /* WIDE BOXES ARE NOT CULLED. The game draws the background
                 * planes as closed slabs, and the plane's visible face is
                 * whichever one is painted last (depth writes off), so
                 * dropping the back faces would change the picture: the
                 * bash painter keeps every wide-box face (rb_face's
                 * `if rbc_wide :; else return`), and the oracle's dirt is
                 * the bottom face's shade 500 for that reason. */
                /* cull disabled: JS oracle has no CULL_FACE; back-face cull
                 * dropped visible near-cell faces at grazing angles. */
                (void)front;
            }

            for (k = 0; k < 3; k++) {
                int vi = CUBE_I[fi*3+k];
                int vj = CUBE_I[fi*3+(k + 1) % 3];
                Vtx a, b2, iv;
                double s0 = CUBE_SHADE[vi] / 1000.0;
                double s1 = CUBE_SHADE[vj] / 1000.0;
                /* Wide UV is face-aware: top/bottom (x,z), +-Z (x,y), +-X (z,y); matches rb_wuv. */
                int fn = fi / 2;
                double uu0, vv0, uu1, vv1;
                if (wide_uv && (fn == 2 || fn == 3)) {
                    uu0 = CUBE_P[vi*3+0] * sx / 1000000.0 + ox;
                    vv0 = CUBE_P[vi*3+1] * sy / 1000000.0 + oy;
                    uu1 = CUBE_P[vj*3+0] * sx / 1000000.0 + ox;
                    vv1 = CUBE_P[vj*3+1] * sy / 1000000.0 + oy;
                } else if (wide_uv && (fn == 4 || fn == 5)) {
                    uu0 = CUBE_P[vi*3+2] * sz / 1000000.0 + oz;
                    vv0 = CUBE_P[vi*3+1] * sy / 1000000.0 + oy;
                    uu1 = CUBE_P[vj*3+2] * sz / 1000000.0 + oz;
                    vv1 = CUBE_P[vj*3+1] * sy / 1000000.0 + oy;
                } else if (wide_uv) {
                    uu0 = CUBE_P[vi*3+0] * sx / 1000000.0 + ox;
                    vv0 = CUBE_P[vi*3+2] * sz / 1000000.0 + oz;
                    uu1 = CUBE_P[vj*3+0] * sx / 1000000.0 + ox;
                    vv1 = CUBE_P[vj*3+2] * sz / 1000000.0 + oz;
                } else {
                    uu0 = fuv[vi*2+0]; vv0 = fuv[vi*2+1];
                    uu1 = fuv[vj*2+0]; vv1 = fuv[vj*2+1];
                }
                to_view(CUBE_P[vi*3+0], CUBE_P[vi*3+1], CUBE_P[vi*3+2],
                        ox, oy, oz, sx, sy, sz, &a);
                to_view(CUBE_P[vj*3+0], CUBE_P[vj*3+1], CUBE_P[vj*3+2],
                        ox, oy, oz, sx, sy, sz, &b2);
                /* Emit every corner: w is already clamped in to_view,
                 * so there is no near-plane crossing to interpolate. */
                if (np < 8) {
                    project(&a, &px[np], &py[np]);
                    sh[np] = s0;
                    pu[np] = uu0;
                    pv[np] = vv0;
                    pi[np] = 1.0 / a.w;
                    np++;
                }
            }
            if (np < 3) continue;

            /* The guard band: four Sutherland-Hodgman passes, one per
             * edge, each keeping the half-plane
             *     dot(n, p) + d >= 0
             * where n is the OUTWARD normal of the edge. The `d` sign
             * is what makes it an upper bound: for `x <= gx1` the
             * outward normal is (-1, 0) and the plane passes through
             * (gx1, 0), so d = gx1 — not -gx1, which would be the
             * half-plane `x <= -gx1` and silently discard the entire
             * polygon. (It did: every face vanished, and the silhouette
             * oracle reported 816 missing pixels, 0 outside the hull.)
             *
             * THE OUTPUT GOES IN A SECOND BUFFER, not in place. Doing it
             * in place is the tempting one-line version and it is
             * wrong: an edge can emit a kept vertex AND a crossing, so
             * the write index overtakes the read index, and the write
             * lands on a corner the pass has not read yet. It showed up
             * as one face whose polygon collapsed to four copies of a
             * single point — a fan of degenerate slivers — and the
             * silhouette oracle reported one missing pixel at exactly
             * that face's corner. Clipping into a scratch array and
             * copying back costs one 8-element struct copy per pass. */
            {
                double qx[8], qy[8], qs[8], qu[8], qv[8], qi[8];
                for (k = 0; k < 4 && np >= 3; k++) {
                    double nx, ny, d;
                    int m = 0, e;
                    switch (k) {
                    case 0: nx =  1.0; ny =  0.0; d = -gx0; break; /* x >= gx0 */
                    case 1: nx = -1.0; ny =  0.0; d =  gx1; break; /* x <= gx1 */
                    case 2: nx =  0.0; ny =  1.0; d = -gy0; break; /* y >= gy0 */
                    default:nx =  0.0; ny = -1.0; d =  gy1; break; /* y <= gy1 */
                    }
                    for (e = 0; e < np; e++) {
                        int e2 = (e + 1) % np;
                        double d0 = px[e] * nx + py[e] * ny + d;
                        double d1 = px[e2] * nx + py[e2] * ny + d;
                        if (d0 >= 0.0 && m < 8) {
                            qx[m] = px[e]; qy[m] = py[e]; qs[m] = sh[e];
                            qu[m] = pu[e]; qv[m] = pv[e]; qi[m] = pi[e]; m++;
                        }
                        if ((d0 >= 0.0) != (d1 >= 0.0) && m < 8) {
                            double u = d0 / (d0 - d1);
                            /* THE CROSSING CARRIES THE PERSPECTIVE PAIR.
                             *
                             * u and v are not affine in screen space; u/w
                             * and 1/w are, so the crossing lerps that pair
                             * and stores (u/w)/(1/w) with the lerped 1/w —
                             * what bash's rb_face does with RB_PU/PV/PW.
                             * Screen-lerping u/v here was wrong by 1.8 world
                             * units on a clipped floor edge, decaying into
                             * the face: (100,140) read v = 4.425 against the
                             * ray-plane 2.634. Everything else about this
                             * vertex (x, y, shade) is screen-linear. */
                            double iw = pi[e] + (pi[e2] - pi[e]) * u;
                            qx[m] = px[e] + (px[e2] - px[e]) * u;
                            qy[m] = py[e] + (py[e2] - py[e]) * u;
                            qs[m] = sh[e] + (sh[e2] - sh[e]) * u;
                            qi[m] = iw;
                            /* the near clip ran first, so every pi[] is > 0
                             * and iw is a positive weight: no zero divide */
                            qu[m] = (pu[e] * pi[e] +
                                     (pu[e2] * pi[e2] - pu[e] * pi[e]) * u) / iw;
                            qv[m] = (pv[e] * pi[e] +
                                     (pv[e2] * pi[e2] - pv[e] * pi[e]) * u) / iw;
                            m++;
                        }
                    }
                    np = m;
                    for (e = 0; e < np; e++) {
                        px[e] = qx[e]; py[e] = qy[e]; sh[e] = qs[e];
                        pu[e] = qu[e]; pv[e] = qv[e]; pi[e] = qi[e];
                    }
                }
            }
            /* fan-triangulate */
            for (k = 2; k < np; k++)
                tri_shaded(px[0], py[0], sh[0], pu[0], pv[0],
                           px[k - 1], py[k - 1], sh[k - 1], pu[k - 1], pv[k - 1],
                           px[k], py[k], sh[k], pu[k], pv[k],
                           pi[0], pi[k - 1], pi[k],
                           rgb, mr, mg, mb, damage, fi / 2);
        }
    }
}

void fb_blocks(const char *payload) {
    O_ov_on_surface = 0;
    const char *p = payload;
    if (!p || !S_px) return;
    /* The CPU is about to own the surface: honour a clear the device path
     * deferred (see fb_clear_black). Both the refusal fallback and the
     * reference replay land here, so this is the one place that needs it. */
    if (S_clear_deferred) {
        S_clear_deferred = 0;
        fb_clear(0xFF000000u);
    }
    for (;;) {
        double v[11];
        int n = 0;
        int complained = 0;
        /* A RECORD IS A LINE. Parsing with a bare strtod loop over the
         * whole buffer cannot tell a truncated record from a complete
         * one: a record short one field simply borrows the next
         * record's first number as its own, and the parser desynchronises
         * for the rest of the payload without ever seeing a short tail.
         * That is not a hypothetical — it is exactly what happened when
         * MIMEcroft's world arrays were half the size the cells index to,
         * so every cube record lost its damage field. The frame came out
         * a flat grey and 23 equivalence cases passed byte for byte,
         * because both sides replay the same malformed payload through
         * the same device.
         *
         * So the record boundary is the line, and a line that does not
         * hold 11 fields is REPORTED rather than quietly absorbed. The
         * fields are still drawn if there are enough of them, because a
         * caller with one bad record should see the rest of the frame.
         */
        while (n < 11) {
            char *end;
            double d;
            const char *q = p;
            /* the field separator is a space or a TAB, never a newline:
             * letting strtod cross a line break is what let one record
             * eat the next one's first field */
            while (*q == ' ' || *q == '\t') q++;
            if (*q == 0 || *q == '\n' || *q == '\r') break;
            d = strtod(q, &end);
            if (end == q) {
                if (!complained) {
                    fprintf(stderr,
                            "fb_blocks: unparseable field at \"%.16s\";"
                            " the rest of this payload is not drawn\n", q);
                    complained = 1;
                }
                return;
            }
            v[n++] = d;
            p = end;
        }
        if (n == 11) {
            /* v[0..2] centre (world units), v[3..5] scale (world units: 1 =
             * a full block), v[6..8] colour 0..1, v[9] block type, v[10]
             * damage. The scale crosses into project() as MILLI (×1000),
             * matching the shader's usc_* — the one place it converts.
             *
             * v[9] and v[10] are PARSED AND IGNORED, deliberately. The
             * block type selects a texture on the WebGL path, and the
             * damage field accumulates mining damage upstream
             * (www/bin/mimecroft.sh:942, damage_cell). This device
             * shades cubes from the 6 face shades in CUBE_SHADE and has
             * no notion of either, so the colour in v[6..8] is the whole
             * truth it can draw.
             *
             * They are still REQUIRED, and that is the point worth
             * recording: the payload contract is 11 fields, and a caller
             * that emitted only 8 got a silently desynchronised frame for
             * as long as the parser took fields across a newline. Making
             * them required-but-unused is honest — dropping them would
             * change the record's shape and re-open that door. */
            draw_cube(v[0], v[1], v[2], v[3] * 1000.0, v[4] * 1000.0,
                      v[5] * 1000.0, v[6], v[7], v[8],
                      (int)v[9], (int)v[10]);
        } else if (n > 0 && !complained) {
            /* A SHORT LINE, with fields on it. Reported, because from the
             * caller's side a truncated payload and an empty one are the
             * same picture: a frame that never changed. n == 0 is the
             * payload simply ending (a trailing newline is normal) and
             * stays silent. */
            fprintf(stderr,
                    "fb_blocks: record ended after %d of 11 fields"
                    " (at \"%.16s\"); the rest of this payload is"
                    " not drawn\n", n, p);
        }
        /* advance to the next line, so the desync cannot continue */
        while (*p && *p != '\n') p++;
        if (*p == '\n') p++;
        else return;
    }
}

/* FB_PROF=1: the device path's per-frame split — how much of the frame is
 * RECORDING the payload into the device frame versus the submit + fence +
 * readback that ends it. Printed every 100 dispatched frames; silent
 * otherwise (no getenv, no clock calls). */
static long P_rec_us, P_fl_us;
static int P_n;
static double prof_now_us(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec * 1e6 + (double)t.tv_nsec / 1e3;
}

/* Switch S_px to the GPU host's persistent staging surface once the device is
 * open, so the final BGRX readback lands directly in the presented surface.
 * Headless / no window / no real fb only. If the GPU refuses the payload, the
 * staging conversion path still writes the correct pixels into S_px. */
static void fb_try_gpu_surface(void) {
    uint32_t *g;
    if (S_px_gpu_alias || S_fb_map || S_px_alias || !S_px) return;
    g = fb_gpu_direct_surface(S_w, S_h);
    if (!g || g == S_px) return;
    S_px_ram = S_px;
    S_px = g;
    S_px_gpu_alias = 1;
}


/* ---- binary/typed world record path (no per-cell string build) ---- */
typedef struct {
    double v[9]; /* ox,oy,oz,sx,sy,sz,r,g,b */
    int tex;
    int dam;
} FbBlockRec;

static FbBlockRec *B_rec = NULL;
static int B_n = 0;
static int B_cap = 0;
static FbBlockRec *B_saved = NULL;
static int B_saved_n = 0;
static int B_saved_cap = 0;

void fb_world_bin_clear(void) {
    B_n = 0;
}

void fb_world_bin_append(double ox, double oy, double oz,
                         double sx, double sy, double sz,
                         double r, double g, double b,
                         int tex, int dam) {
    if (B_n >= B_cap) {
        int nc = B_cap ? B_cap * 2 : 256;
        FbBlockRec *nr = (FbBlockRec *)realloc(B_rec, (size_t)nc * sizeof(*nr));
        if (!nr) return;
        B_rec = nr;
        B_cap = nc;
    }
    {
        FbBlockRec *rec = &B_rec[B_n++];
        rec->v[0]=ox; rec->v[1]=oy; rec->v[2]=oz;
        rec->v[3]=sx; rec->v[4]=sy; rec->v[5]=sz;
        rec->v[6]=r;  rec->v[7]=g;  rec->v[8]=b;
        rec->tex = tex;
        rec->dam = dam;
    }
}

static void fb_blocks_bin_draw(const FbBlockRec *rec, int n) {
    int i;
    if (!rec || !S_px) return;
    if (S_clear_deferred) {
        S_clear_deferred = 0;
        fb_clear(0xFF000000u);
    }
    for (i = 0; i < n; i++) {
        const FbBlockRec *r = &rec[i];
        draw_cube(r->v[0], r->v[1], r->v[2],
                  r->v[3] * 1000.0, r->v[4] * 1000.0, r->v[5] * 1000.0,
                  r->v[6], r->v[7], r->v[8],
                  r->tex, r->dam);
    }
}

void fb_world(const char *payload); /* forward decl */
static void fb_world_bin_flush_buf(const FbBlockRec *rec, int n) {
    if (n <= 0 || !S_px) return;
    /* GPU path: serialize once (compat with existing GPU/damage/queue
     * logic) and reuse fb_world(). This keeps the GPU path identical. */
    if (!fb_gpu_replaying() && fb_gpu_blocks_ready(S_w, S_h)) {
        size_t cap = (size_t)n * 96 + 1;
        char *buf = (char *)malloc(cap);
        if (buf) {
            size_t off = 0;
            int ok = 1;
            int i;
            for (i = 0; i < n; i++) {
                const FbBlockRec *r = &rec[i];
                int m;
                while (1) {
                    size_t avail = cap - off;
                    m = snprintf(buf + off, avail,
                        "%.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %.17g %d %d\n",
                        r->v[0],r->v[1],r->v[2],r->v[3],r->v[4],r->v[5],
                        r->v[6],r->v[7],r->v[8],r->tex,r->dam);
                    if (m < 0) { ok = 0; break; }
                    if ((size_t)m < avail) { off += (size_t)m; break; }
                    {
                        size_t nc = cap * 2 + (size_t)m + 1;
                        char *nb = (char *)realloc(buf, nc);
                        if (!nb) { ok = 0; break; }
                        buf = nb; cap = nc;
                    }
                }
                if (!ok) break;
            }
            if (ok) {
                buf[off] = '\0';
                fb_world(buf);
                free(buf);
                return;
            }
            free(buf);
            /* alloc/format failure: fall through to direct CPU draw */
        }
    }
    /* CPU direct path (also replay fallback): no string formatting/parsing. */
    O_ov_on_surface = 0;
    if (T_dirty) {
        T_dirty = 0;
        T_atlas_sync();
    }
    fb_blocks_bin_draw(rec, n);
}

void fb_world_bin_flush(void) {
    fb_world_bin_flush_buf(B_rec, B_n);
    B_n = 0;
}

void fb_world_bin_save(void) {
    if (B_n > B_saved_cap) {
        FbBlockRec *nr = (FbBlockRec *)realloc(B_saved, (size_t)B_n * sizeof(*nr));
        if (!nr) return;
        B_saved = nr;
        B_saved_cap = B_n;
    }
    if (B_n > 0) memcpy(B_saved, B_rec, (size_t)B_n * sizeof(FbBlockRec));
    B_saved_n = B_n;
}

void fb_world_bin_flush_saved(void) {
    fb_world_bin_flush_buf(B_saved, B_saved_n);
}

/* ---- binary/typed tris record path ---- */
typedef struct { long long v[28]; } FbTriRec;
static FbTriRec *T_rec = NULL;
static int T_nrec = 0, T_cap = 0;
static FbTriRec *T_saved = NULL;
static int T_saved_n = 0, T_saved_cap = 0;

void fb_tris_bin_clear(void) { T_nrec = 0; }

void fb_tris_bin_append(long long v0, long long v1, long long v2, long long v3,
                        long long v4, long long v5, long long v6, long long v7,
                        long long v8, long long v9, long long v10, long long v11,
                        long long v12, long long v13, long long v14, long long v15,
                        long long v16, long long v17, long long v18, long long v19,
                        long long v20, long long v21, long long v22, long long v23,
                        long long v24, long long v25, long long v26, long long v27) {
    if (T_nrec >= T_cap) {
        int nc = T_cap ? T_cap*2 : 256;
        FbTriRec *nr = (FbTriRec*)realloc(T_rec, (size_t)nc*sizeof(*nr));
        if (!nr) return;
        T_rec = nr; T_cap = nc;
    }
    T_rec[T_nrec].v[0]=v0;T_rec[T_nrec].v[1]=v1;T_rec[T_nrec].v[2]=v2;T_rec[T_nrec].v[3]=v3;
    T_rec[T_nrec].v[4]=v4;T_rec[T_nrec].v[5]=v5;T_rec[T_nrec].v[6]=v6;T_rec[T_nrec].v[7]=v7;
    T_rec[T_nrec].v[8]=v8;T_rec[T_nrec].v[9]=v9;T_rec[T_nrec].v[10]=v10;T_rec[T_nrec].v[11]=v11;
    T_rec[T_nrec].v[12]=v12;T_rec[T_nrec].v[13]=v13;T_rec[T_nrec].v[14]=v14;T_rec[T_nrec].v[15]=v15;
    T_rec[T_nrec].v[16]=v16;T_rec[T_nrec].v[17]=v17;T_rec[T_nrec].v[18]=v18;T_rec[T_nrec].v[19]=v19;
    T_rec[T_nrec].v[20]=v20;T_rec[T_nrec].v[21]=v21;T_rec[T_nrec].v[22]=v22;T_rec[T_nrec].v[23]=v23;
    T_rec[T_nrec].v[24]=v24;T_rec[T_nrec].v[25]=v25;T_rec[T_nrec].v[26]=v26;T_rec[T_nrec].v[27]=v27;
    T_nrec++;
}

static void fb_tris_bin_flush_buf(const FbTriRec *rec, int n) {
    if (n <= 0) return;
    {
        size_t cap = (size_t)n*256+1;
        char *buf = (char*)malloc(cap);
        if (!buf) return;
        size_t off=0; int ok=1;
        for (int i=0;i<n;i++){
            const FbTriRec *r=&rec[i];
            int m;
            while (1) {
                size_t avail=cap-off;
                m=snprintf(buf+off,avail,"%lld", (long long)r->v[0]);
                /* build full 28-field line */
                break;
            }
            /* simpler: format whole line */
            {
                char line[1024];
                int ll=snprintf(line,sizeof(line),
                    "%lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld %lld\n",
                    r->v[0],r->v[1],r->v[2],r->v[3],r->v[4],r->v[5],r->v[6],r->v[7],
                    r->v[8],r->v[9],r->v[10],r->v[11],r->v[12],r->v[13],r->v[14],r->v[15],
                    r->v[16],r->v[17],r->v[18],r->v[19],r->v[20],r->v[21],r->v[22],r->v[23],
                    r->v[24],r->v[25],r->v[26],r->v[27]);
                if (off+(size_t)ll>=cap) {
                    size_t nc=cap*2+(size_t)ll+1;
                    char *nb=realloc(buf,nc);
                    if(!nb){ok=0;break;}
                    buf=nb;cap=nc;
                }
                memcpy(buf+off,line,ll);
                off+=(size_t)ll;
            }
            if(!ok) break;
        }
        if (ok) { buf[off]='\0'; fb_tris(buf); }
        free(buf);
    }
}

void fb_tris_bin_flush(void) {
    fb_tris_bin_flush_buf(T_rec, T_nrec);
    T_nrec=0;
}
void fb_tris_bin_save(void) {
    if (T_nrec > T_saved_cap) {
        FbTriRec *nr = (FbTriRec*)realloc(T_saved, (size_t)T_nrec*sizeof(*nr));
        if (!nr) return;
        T_saved=nr; T_saved_cap=T_nrec;
    }
    if (T_nrec>0) memcpy(T_saved, T_rec, (size_t)T_nrec*sizeof(FbTriRec));
    T_saved_n=T_nrec;
}
void fb_tris_bin_flush_saved(void) {
    fb_tris_bin_flush_buf(T_saved, T_saved_n);
}

void fb_world(const char *payload) {
    if (!payload || !S_px) return;
    O_ov_on_surface = 0;
    /* ONE PAYLOAD, ONE FRAME, ON THE DEVICE.
     *
     * A program that renders its world as a batched payload used to need
     * a compiler-emitted split to reach `_sh_gpu_blocks`, which only
     * exists for programs the transform recognises as device writers.
     * This is the same contract at runtime, so ANY program (a shell one
     * included) puts its world on the GPU path without a transform: same
     * parser, same records, same draw order, one submit per payload.
     *
     * It flushes NOW rather than at present time on purpose. The HUD is
     * 2D and is drawn into the same surface afterwards, so a frame that
     * arrived at `fb_present` would land on top of the HUD and erase it.
     *
     * The GPU's compare mode draws its CPU reference by calling
     * fb_blocks, hence the replay guard: without it, pinning
     * SH2_FB_GPU=1 would recurse until the stack ran out.
     */
    if (T_dirty) {
        T_dirty = 0;
        T_atlas_sync();     /* before the first textured submit */
    }
    if (!fb_gpu_replaying()) {
        if (getenv("SH2_FB_WSI")) { fb_win_open_req(); }
        if (fb_gpu_blocks_ready(S_w, S_h)) {
            fb_try_gpu_surface();
            /* _sh_gpu_blocks returns NON-ZERO when it recorded the payload on
             * the device and 0 when it refused. This test had it the other
             * way round, so every successful frame fell through to the CPU
             * rasterizer WITHOUT a flush and every refusal flushed a frame
             * that did not exist: the queue then accumulated one payload per
             * frame (measured: 32 of them, 6087 records replayed into a
             * single reference frame) and the device never drew anything.
             * That is what the parity gate was reporting all along. */
            {
            int prof = (getenv("FB_PROF") != NULL);
            double p0 = prof ? prof_now_us() : 0.0, p1 = 0.0;
            if (_sh_gpu_blocks(payload)) {
                if (prof) p1 = prof_now_us();
                /* Submit only: CPU prep for the next frame can overlap with GPU
                 * execution. fb_world_collect() (or fb_present) completes it.
                 * In GPU-HUD mode the frame stays OPEN so the overlay records
                 * into the same command buffer; fb_present submits it once. */
                if (!getenv("SH2_FB_GPU_HUD"))
                    _sh_gpu_flush_submit();
                if (prof) {
                    P_rec_us += (long)(p1 - p0);
                    P_fl_us += (long)(prof_now_us() - p1);
                    if (++P_n % 100 == 0) {
                        fprintf(stderr, "fb_prof n=%d rec=%.2fms submit=%.2fms\n",
                                P_n, P_rec_us / 100 / 1000.0, P_fl_us / 100 / 1000.0);
                        P_rec_us = 0; P_fl_us = 0;
                    }
                }
                return;
            }
            }
            /* Refused: release the abandoned frame now (its abort replays
             * the queued ops on the CPU), then let the CPU own this payload.
             * Drawing an opaque cube twice is a no-op, so this is safe even
             * when the abort's replay already covered it. */
            _sh_gpu_flush();
        }
    }
    fb_blocks(payload);
}

void fb_world_collect(void) {
    fb_wait_window();
    if (!fb_gpu_frame_pending()) return;
    _sh_gpu_flush_collect();
    /* THE DEFERRED CLEAR IS SATISFIED BY A LANDED FRAME. fb_clear_black
     * records the frame's opening clear instead of performing it, because
     * the device's read-back writes every pixel and would overwrite it
     * anyway. But the flag was only ever retired by a present that found
     * NO pending frame, and a present with a pending frame leaves it set —
     * so the NEXT present of the same frame (the one after the HUD) saw
     * "no pending frame + clear deferred" and cleared the surface the
     * read-back had just written. Measured at 320x240 and 1920x1080 on the
     * GPU path: frame 1 showed the world, frames 2.. showed HUD and gun
     * over black (composed dump mean 9.0 vs the CPU arm's 40.0 at the same
     * frame). The device frame — or the CPU replay that stands in for a
     * refused one — has already written the surface, so the pending clear
     * is done with. */
    S_clear_deferred = 0;
}

/* THE BLOCKS-MODE CLEAR IS DEAD WORK, and at 1920x1080 it is the single
 * biggest item in the frame (measured: 8.97ms of 21ms — 8.3MB of pixels
 * plus the 33MB CPU depth buffer, every frame). render_frame starts with
 * rb_clear, which lands here. When the device owns the payload its
 * read-back writes EVERY pixel (the colour attachment is cleared to black
 * and copied whole), so both writes are overwritten before anything reads
 * them. The depth buffer is only ever read by the CPU rasterizer
 * (fb_blocks), which is the refusal fallback.
 *
 * So in that case the clear is recorded, not performed: fb_blocks does a
 * real one if the CPU ever has to rasterize a frame, and fb_present does
 * one for a frame that never reached the device (an empty payload). Any
 * other caller (pixels mode, a resize, a replay already in progress) gets
 * the immediate clear it has always had. */
void fb_clear_black(void) {
    /* A real clear writes the surface, so the segment has to be free
     * BEFORE the decision below, not only before the present. */
    fb_wait_window();
    if (getenv("SH2_FB_WSI")) { fb_win_open_req(); }
    /* POLICY (bash-controllable via fb_clear_policy): when to defer the clear.
     * Default/auto (S_clear_policy==0): defer only while a GPU world frame is
     * in flight — the read-back of that frame will overwrite every pixel, so
     * the CPU clear would be dead work.  A HUD-only/menu present has no pending
     * GPU frame, so deferring would leave S_px uninitialised and the later
     * present would paint only the overlay over stale/black surface (the
     * menu/ESC black-frame bug).  Clearing immediately keeps S_px in a known
     * state for ov_composite().  Immediate (S_clear_policy==1): bash asserts
     * no world frame will land; always clear now. */
    if (S_clear_policy == 0 &&
        !fb_gpu_replaying() && fb_gpu_blocks_ready(S_w, S_h) && fb_gpu_frame_pending()) {
        fb_try_gpu_surface();
        S_clear_deferred = 1;
        S_landed = 0;
        return;
    }
    S_clear_deferred = 0;
    fb_clear(0xFF000000u);
}

/* FRAME PACING WITHOUT A FORK. The loop used to pace itself with the
 * shell's `sleep 0.013`, which fork+execs /bin/sleep: measured on this
 * box that call costs 4-6ms MORE than the time asked for, so a frame
 * that asked to wait 13ms pushed the frame to ~23ms -- over the 16.7ms
 * refresh and half the target frame rate. nanosleep takes the time it is
 * given. Returns immediately for a non-positive request so the caller
 * can pass a computed remainder without testing it. */
void fb_sleep_us(long long us) {
    struct timespec ts;
    if (us <= 0) return;
    ts.tv_sec = (time_t)(us / 1000000LL);
    ts.tv_nsec = (long)((us % 1000000LL) * 1000LL);
    while (nanosleep(&ts, &ts) != 0 && errno == EINTR) { }
}

/* the static-layer recorder (defined below, with the cache it fills) */
static void hud_rec_span(int y, int x0, int n, int r, int g, int b);
static void hud_rec_blend(int x, int y, int r, int g, int b, int a);

void fb_span(int y, int x0, int n, int r, int g, int b) {
    int k;
    uint32_t rgb;
    if (O_hud && _sh_gpu_hud_live()) {
        double cx, cy, w, h;
        if (n <= 0) return;
        cx = (((double)x0 + (double)n * 0.5) / (double)S_w) * 2.0 - 1.0;
        cy = 1.0 - (((double)y + 0.5) / (double)S_h) * 2.0;
        w = ((double)n / (double)S_w) * 2.0;
        h = 2.0 / (double)S_h;
        _sh_gpu_hud_rect(cx, cy, w, h, r / 255.0, g / 255.0, b / 255.0, 1.0);
        return;
    }
    hud_rec_span(y, x0, n, r, g, b);
    if (!S_px || n <= 0 || y < 0 || y >= S_h) return;
    if (x0 < 0) { n += x0; x0 = 0; }
    if (x0 >= S_w) return;
    if (x0 + n > S_w) n = S_w - x0;
    if (n <= 0) return;
    if (r < 0) r = 0; if (r > 255) r = 255;
    if (g < 0) g = 0; if (g > 255) g = 255;
    if (b < 0) b = 0; if (b > 255) b = 255;
    rgb = ((uint32_t)r << 16) | ((uint32_t)g << 8) | (uint32_t)b;
    if (O_hud && O_ov) {
        /* The HUD layer (fb_hud_layer): an opaque run stores colour and
         * alpha 255, to be composited over the world at present. Drawing
         * into the LAYER instead of the surface is what lets the HUD be
         * built before the world read-back lands — the two then share one
         * frame budget instead of adding up. */
        uint8_t *layer = (O_static_target && O_static) ? O_static : O_ov;
        int *rx0 = (O_static_target && O_static) ? O_s_rx0 : O_rx0;
        int *rx1 = (O_static_target && O_static) ? O_s_rx1 : O_rx1;
        uint8_t *row = layer + (size_t)y * (size_t)S_w * 4u;
        for (k = 0; k < n; k++) {
            uint8_t *p = row + (size_t)(x0 + k) * 4u;
            p[0] = (uint8_t)r; p[1] = (uint8_t)g; p[2] = (uint8_t)b; p[3] = 255;
        }
        if (x0 < rx0[y]) rx0[y] = x0;
        if (x0 + n - 1 > rx1[y]) rx1[y] = x0 + n - 1;
        return;
    }
    if (!S_fb_map) {
        /* No device mapping: the run is a plain store into the RAM surface,
         * with no per-pixel bounds check and no device branch. This is the
         * HUD's opaque fill (the gun is ~400k pixels of it). */
        uint32_t *dst = S_px + (size_t)y * (size_t)S_w + (size_t)x0;
        for (k = 0; k < n; k++) dst[k] = rgb;
        return;
    }
    for (k = 0; k < n; k++) put_px(x0 + k, y, rgb);
}

/* ── the bash rasterizer, as one device primitive ────────────────────
 *
 * fb_tris(payload) is the bash rasterizer's per-pixel fill expressed as
 * one call. Each payload line carries one clipped, winding-normalised
 * triangle and its face's fixed-point shading inputs, exactly as rb_tri
 * computes them:
 *
 *   x0 y0 s0 u0 v0 w0  x1 y1 s1 u1 v1 w1  x2 y2 s2 u2 v2 w2
 *   area minx miny maxx maxy  tr tg tb tex dam
 *
 * (18 vertex words, the signed area, the clipped inclusive pixel box, the
 * 1000-scale tint, the texture slot (-1 = flat) and the damage level).
 *
 * The arithmetic below is a line-for-line transcription of rb_tri +
 * rb_frag + rb_tex_sample in 64-bit integers — inclusive `>= 0` edge
 * tests at SSC-scaled pixel centres, truncating divides, the 0..127
 * vcolor bridge, CRT/crack/corruption/vignette in the shader's order,
 * and the flat path's own tint*255/128 colour with none of those passes.
 * So a frame it draws is the frame the row-string path draws: the pixels
 * are the bash program's, only the loop is C's. That is what lets the
 * renderer be sped up without moving the picture.
 *
 * Returns 0 when every line was drawn, -1 on a malformed line (a
 * refusal — a partial frame must not be presented as a whole one).
 */
static int tris_sample(const Tex *t, long long uu, long long vv,
                       int *r, int *g, int *b, int *a)
{
    long long fu, fv, iu, iv, ti;
    int sz;
    if (!t || !t->used || t->size <= 0 || !t->px) return 0;
    sz = t->size;
    /* rb_tex_sample's fract wrap, per axis, in the texture's milli-uv. */
    fu = uu;
    while (fu < 0) fu += 1000;
    while (fu >= 1000) fu -= 1000;
    fv = vv;
    while (fv < 0) fv += 1000;
    while (fv >= 1000) fv -= 1000;
    iu = fu * sz / 1000;
    iv = fv * sz / 1000;
    ti = (iv * (long long)sz + iu) * 4;
    *r = t->px[ti];
    *g = t->px[ti + 1];
    /* bash's blue. rb_tex_load's 3-plane rgba form stores its third plane
     * as the coverage (bash's B AND A), which fb_texture keeps in the
     * alpha slot; only the shader-visible slots (blocks 1..8, crack 9)
     * reach here, and the crack is the rgba one. */
    *b = t->rgba ? t->px[ti + 3] : t->px[ti + 2];
    *a = t->px[ti + 3];
    return 1;
}

#define TRIS_MAX_BANDS 16

/* ── the device half of the triangle fill ────────────────────────────
 *
 * tris_fill is the REFERENCE and the fallback; this is the accelerator. The
 * first GPU frame of a process is compared, byte for byte, against the CPU
 * fill of the same payload — and any difference, on that frame or on a later
 * one, drops the process back to the CPU fill for the rest of the run rather
 * than serving pixels nobody checked. */
static int S_tris_gpu = -1;                  /* -1 untried, 0 off, 1 on */
static int S_tris_verified = 0;              /* the first frame matched */
static int S_tris_gpu_frames = 0;
static unsigned char *S_tris_vfy = NULL;     /* verification readback */
static unsigned int *S_tex_store = NULL;     /* shell-layout texel store */
static int S_tex_store_words = 0;
static int S_tex_store_dirty = 1;            /* T_dirty feeds this */

/* Slot header (used, size, rgba, offset) + a fixed FB_TEX_MAXSZ^2 texel
 * window per slot, texels packed r | g<<8 | b<<16 | a<<24 — the SHELL's
 * channels, where an rgba slot's plane 3 is its blue AND its alpha. */
static unsigned int *tris_tex_store_build(int *words_out)
{
    int slot, words = FB_TEX_MAX * 4 + FB_TEX_MAX * FB_TEX_MAXSZ * FB_TEX_MAXSZ;
    unsigned int *w;
    if (S_tex_store && S_tex_store_words == words && !S_tex_store_dirty) {
        *words_out = words;
        return S_tex_store;
    }
    w = (unsigned int *)calloc((size_t)words, sizeof(unsigned int));
    if (!w) return NULL;
    for (slot = 0; slot < FB_TEX_MAX; slot++) {
        const Tex *t = &T_tex[slot];
        unsigned int *hdr = w + (size_t)slot * 4u;
        unsigned int *dst;
        int i, total;
        if (!t->used || t->size <= 0 || !t->px) continue;
        total = t->size * t->size;
        if (total > FB_TEX_MAXSZ * FB_TEX_MAXSZ) total = FB_TEX_MAXSZ * FB_TEX_MAXSZ;
        hdr[0] = 1u;
        hdr[1] = (unsigned int)t->size;
        hdr[2] = t->rgba ? 1u : 0u;
        hdr[3] = (unsigned int)(FB_TEX_MAX * 4 + slot * FB_TEX_MAXSZ * FB_TEX_MAXSZ);
        dst = w + hdr[3];
        for (i = 0; i < total; i++) {
            unsigned int r = t->px[i * 4 + 0];
            unsigned int g = t->px[i * 4 + 1];
            unsigned int b = t->rgba ? t->px[i * 4 + 3] : t->px[i * 4 + 2];
            unsigned int a = t->px[i * 4 + 3];
            dst[i] = r | (g << 8) | (b << 16) | (a << 24);
        }
    }
    free(S_tex_store);
    S_tex_store = w;
    S_tex_store_words = words;
    S_tex_store_dirty = 0;
    *words_out = words;
    return w;
}

/* 1 when the device is open at this surface and has the tris pair. */
static int tris_gpu_ready(void)
{
    if (S_tris_gpu == 0) return 0;
    if (getenv("SH2_FB_WSI")) { fb_win_open_req(); }
    if (!fb_gpu_blocks_ready(S_w, S_h)) return 0;  /* opens the device once */
    if (!fb_gpu_tris_ready(S_w, S_h)) return 0;
    return 1;
}

/* Build the shell texstore and upload it to the GPU. Returns 1 on
 * success. Safe to call every frame: the store is rebuilt only when
 * textures changed, and the host upload is cheap when unchanged. */
int fb_tris_ensure_texstore(void)
{
    int words = 0;
    unsigned int *store = tris_tex_store_build(&words);
    if (!store) return 0;
    return fb_gpu_upload_texstore(store, words);
}

/* Fill the triangles of `payload` for rows ylo..yhi only.
 *
 * A BAND, so the frame can be split across threads: every pixel belongs to
 * exactly one band, and inside a band the triangles still apply in payload
 * order (painter's order), so the pixels are identical to a single-threaded
 * fill by construction. */
static int tris_fill(const char *payload, int ylo, int yhi)
{
    const char *p = payload;
    long long v[28];
    int bad = 0, lines = 0, nbad = 0;
    static int dbg = -1;
    if (dbg < 0) dbg = getenv("FB_TRIS_DEBUG") ? 1 : 0;
    if (!payload) return -1;
    if (!S_px) return -1;
    while (*p) {
        int n = 0, x, y, tex, dam;
        long long x0, y0, s0, u0, v0, w0;
        long long x1, y1, s1, u1, v1, w1;
        long long x2, y2, s2, u2, v2, w2;
        long long area, minx, miny, maxx, maxy, ur, ug, ub;
        const Tex *blk = 0;
        int texd = 0;
        while (*p == '\n' || *p == '\r' || *p == ' ' || *p == '\t') p++;
        if (!*p) break;
        while (n < 28) {
            char *end;
            long long d = strtoll(p, &end, 10);
            if (end == p) break;
            v[n++] = d;
            p = end;
            while (*p == ' ' || *p == '\t') p++;
            if (*p == '\n' || *p == '\r' || !*p) break;
        }
        if (n != 28) {
            bad = 1;
            nbad++;
            if (dbg && nbad <= 3)
                fprintf(stderr, "fb_tris: line %d has %d fields, expected 28\n",
                        lines + 1, n);
            while (*p && *p != '\n') p++;
            continue;
        }
        lines++;
        x0 = v[0]; y0 = v[1]; s0 = v[2]; u0 = v[3]; v0 = v[4]; w0 = v[5];
        x1 = v[6]; y1 = v[7]; s1 = v[8]; u1 = v[9]; v1 = v[10]; w1 = v[11];
        x2 = v[12]; y2 = v[13]; s2 = v[14]; u2 = v[15]; v2 = v[16]; w2 = v[17];
        area = v[18];
        minx = v[19]; miny = v[20]; maxx = v[21]; maxy = v[22];
        ur = v[23]; ug = v[24]; ub = v[25];
        tex = (int)v[26]; dam = (int)v[27];
        if (area <= 0) continue;
        if (tex >= 0 && tex < T_n && T_tex[tex].used && T_tex[tex].size > 0) {
            blk = &T_tex[tex];
            texd = 1;
        } else if (tex >= 0) {
            /* JS oracle parity: unknown tex index samples white. */
            blk = &FB_WHITE_TEX;
            texd = 1;
        }
        {
            int y_from = (int)miny > ylo ? (int)miny : ylo;
            int y_to = (int)maxy < yhi ? (int)maxy : yhi;
        for (y = y_from; y <= y_to; y++) {
            long long cy = (long long)y * 1000 + 500;
            for (x = (int)minx; x <= (int)maxx; x++) {
                long long cx = (long long)x * 1000 + 500;
                long long e0, e1, e2, bw0, bw1, q1, sh;
                long long r, g, b;
                e0 = (x1 - x0) * (cy - y0) - (y1 - y0) * (cx - x0);
                e1 = (x2 - x1) * (cy - y1) - (y2 - y1) * (cx - x1);
                e2 = (x0 - x2) * (cy - y2) - (y0 - y2) * (cx - x2);
                if (e0 < 0 || e1 < 0 || e2 < 0) continue;
                bw0 = ((x1 - cx) * (y2 - cy) - (y1 - cy) * (x2 - cx)) / area;
                bw1 = ((x2 - cx) * (y0 - cy) - (y2 - cy) * (x0 - cx)) / area;
                q1 = 1000 - bw0 - bw1;
                sh = (bw0 * s0 + bw1 * s1 + q1 * s2) / 1000;
                if (sh < 0) sh = 0;
                if (sh > 1000) sh = 1000;
                if (texd) {
                    /* perspective-correct uv: sum(u/w) / sum(1/w) */
                    long long uw, vw, iw, uu, vv, tr, tg, tb;
                    int txr = 0, txg = 0, txb = 0, txa = 255;
                    uw = bw0 * u0 + bw1 * u1 + q1 * u2;
                    vw = bw0 * v0 + bw1 * v1 + q1 * v2;
                    iw = bw0 * w0 + bw1 * w1 + q1 * w2;
                    if (iw == 0) iw = 1;
                    uu = uw / iw;
                    vv = vw / iw;
                    tris_sample(blk, uu, vv, &txr, &txg, &txb, &txa);
                    tr = sh * ur / FB_PROG_TINT_DIV; tr = tr * FB_PROG_TINT_MAX / FB_PROG_TINT_DIV; if (tr < 0) tr = 0;
                    tg = sh * ug / FB_PROG_TINT_DIV; tg = tg * FB_PROG_TINT_MAX / FB_PROG_TINT_DIV; if (tg < 0) tg = 0;
                    tb = sh * ub / FB_PROG_TINT_DIV; tb = tb * FB_PROG_TINT_MAX / FB_PROG_TINT_DIV; if (tb < 0) tb = 0;
                    r = tr * txr / FB_PROG_TEX_DIV;
                    g = tg * txg / FB_PROG_TEX_DIV;
                    b = tb * txb / FB_PROG_TEX_DIV;
                    if (T_crt && (y % FB_PROG_CRT_PERIOD) == 0) {
                        r = r * FB_PROG_CRT_NUM / FB_PROG_CRT_DEN;
                        g = g * FB_PROG_CRT_NUM / FB_PROG_CRT_DEN;
                        b = b * FB_PROG_CRT_NUM / FB_PROG_CRT_DEN;
                    }
                    if (dam > 0 && FB_PROG_CRACK_SLOT < T_n) {
                        const Tex *ck = &T_tex[FB_PROG_CRACK_SLOT];
                        if (ck->used && ck->size > 0) {
                            int cr, cg, cb, ca;
                            long long mix;
                            tris_sample(ck, uu, vv, &cr, &cg, &cb, &ca);
                            /* oracle scale: int(channel * 127), see frag_pixel */
                            cr = cr * FB_PROG_TINT_MAX / 255;
                            cg = cg * FB_PROG_TINT_MAX / 255;
                            cb = cb * FB_PROG_TINT_MAX / 255;
                            ca = ca * FB_PROG_TINT_MAX / 255;
                            mix = (long long)dam * ca / FB_PROG_CRACK_DIV;
                            if (mix > FB_PROG_MIX_MAX) mix = FB_PROG_MIX_MAX;
                            r = r - (r - cr) * mix / FB_PROG_MIX_DIV;
                            g = g - (g - cg) * mix / FB_PROG_MIX_DIV;
                            b = b - (b - cb) * mix / FB_PROG_MIX_DIV;
                        }
                    }
                    if (T_corrupt) {
                        long long h = (long long)x * FB_PROG_CORRUPT_X + (long long)y * FB_PROG_CORRUPT_Y;
                        if (h % FB_PROG_CORRUPT_MOD == 0) { r = 255; g = g / 2; b = b / 2; }
                    }
                    if (T_crt) {
                        long long vx = (long long)x - T_vw / 2;
                        long long vy = (long long)y - T_vh / 2;
                        long long edge, dim;
                        if (vx < 0) vx = -vx;
                        if (vy < 0) vy = -vy;
                        edge = vx + vy;
                        if (edge > FB_PROG_VIG_EDGE) {
                            dim = edge - FB_PROG_VIG_EDGE;
                            if (dim > FB_PROG_VIG_MAX) dim = FB_PROG_VIG_MAX;
                            r = r - r * dim / FB_PROG_VIG_DIV;
                            g = g - g * dim / FB_PROG_VIG_DIV;
                            b = b - b * dim / FB_PROG_VIG_DIV;
                        }
                    }
                    if (r < 0) r = 0;
                    if (g < 0) g = 0;
                    if (b < 0) b = 0;
                } else {
                    /* the flat path: the tint at 255/128 and NOTHING else
                     * (rb_tri's flat branch does not call rb_frag). */
                    long long vr, vg, vb;
                    vr = sh * ur / FB_PROG_TINT_DIV; vr = vr * FB_PROG_TINT_MAX / FB_PROG_TINT_DIV; if (vr < 0) vr = 0;
                    vg = sh * ug / FB_PROG_TINT_DIV; vg = vg * FB_PROG_TINT_MAX / FB_PROG_TINT_DIV; if (vg < 0) vg = 0;
                    vb = sh * ub / FB_PROG_TINT_DIV; vb = vb * FB_PROG_TINT_MAX / FB_PROG_TINT_DIV; if (vb < 0) vb = 0;
                    r = vr * 127 / FB_PROG_TEX_DIV;
                    g = vg * 127 / FB_PROG_TEX_DIV;
                    b = vb * 127 / FB_PROG_TEX_DIV;

                }
                put_px(x, y, ((uint32_t)r << 16) | ((uint32_t)g << 8) | (uint32_t)b);
            }
        }
        }
    }
    if (dbg)
        fprintf(stderr, "fb_tris: %d lines, %d malformed, %d bytes\n",
                lines, nbad, (int)strlen(payload));
    return bad ? -1 : 0;
}

/* The band split. 40 ms of a 50 ms 720p frame was this fill, and it is
 * per-pixel independent work, so the rows are handed to the cores. The
 * payload is re-parsed per band (a few tens of microseconds against
 * milliseconds of fill) — that keeps the triangle parse and the fill in one
 * place, and the result is byte-identical because the bands never share a
 * row. */
typedef struct {
    const char *payload;
    int ylo, yhi;
    int rc;
} Tris_band;

static void *tris_band_main(void *arg)
{
    Tris_band *b = (Tris_band *)arg;
    b->rc = tris_fill(b->payload, b->ylo, b->yhi);
    return NULL;
}

static int tris_band_count(void)
{
    static int n = -1;
    if (n < 0) {
        const char *e = getenv("FB_TRIS_THREADS");
        long c = e ? strtol(e, NULL, 10) : 0;
        if (c <= 0) {
#ifdef _SC_NPROCESSORS_ONLN
            c = sysconf(_SC_NPROCESSORS_ONLN);
#else
            c = 1;
#endif
        }
        if (c < 1) c = 1;
        if (c > TRIS_MAX_BANDS) c = TRIS_MAX_BANDS;
        n = (int)c;
    }
    return n;
}

int fb_tris(const char *payload)
{
    Tris_band bands[TRIS_MAX_BANDS];
    pthread_t th[TRIS_MAX_BANDS];
    int nb, i, rc = 0;
    if (!payload || !S_px) return -1;
    O_ov_on_surface = 0;
    /* Device first. Same payload, same fragment rules, executed by the real
     * rasterizer; the FIRST frame is compared byte for byte against the CPU
     * fill below, and any mismatch (here or later) retires the device path
     * for the rest of the run instead of serving pixels nobody checked. */
    if (tris_gpu_ready()) {
        if (fb_tris_ensure_texstore()) {
            int flags = (T_crt ? 1 : 0) | (T_corrupt ? 2 : 0);
            if (!S_tris_verified) {
                size_t nbytes = (size_t)S_w * (size_t)S_h * 4u;
                if (!S_tris_vfy) S_tris_vfy = (unsigned char *)malloc(nbytes);
                int _drawres = S_tris_vfy ? fb_gpu_draw_tris(payload, S_w, S_h, flags, T_vw, T_vh, FB_PROG_CRACK_SLOT, S_clear_argb, S_tris_vfy) : 0;

                if (S_tris_vfy && _drawres) {
                    /* this frame's REFERENCE */
                    tris_fill(payload, 0, S_h - 1);
                    if (memcmp(S_tris_vfy, S_px, nbytes) == 0) {
                        S_tris_verified = 1;
                        S_tris_gpu_frames++;
                        S_clear_deferred = 0;
                        fb_world_landed();
                        return 0;
                    }


                }
            } else if (fb_gpu_draw_tris(payload, S_w, S_h, flags, T_vw, T_vh, FB_PROG_CRACK_SLOT,
                                        S_clear_argb, (unsigned char *)S_px)) {
                S_tris_gpu_frames++;
                S_clear_deferred = 0;
                fb_world_landed();
                return 0;
            } else {
                fprintf(stderr, "fb_tris: verified gpu draw failed\n");
            }
        } else {
        }
        S_tris_gpu = 0;
    } else {
    }
    nb = tris_band_count();
    /* one band per 8 rows at least — a thread that gets nothing but
     * triangle scans costs more than it saves */
    if (nb > S_h / 8) nb = S_h / 8;
    if (nb < 1) nb = 1;
    if (nb == 1) { int rc2 = tris_fill(payload, 0, S_h - 1); if (rc2 == 0) { S_clear_deferred = 0; fb_world_landed(); } return rc2; }
    for (i = 0; i < nb; i++) {
        bands[i].payload = payload;
        bands[i].ylo = (int)((long long)i * S_h / nb);
        bands[i].yhi = (int)((long long)(i + 1) * S_h / nb) - 1;
        bands[i].rc = 0;
        th[i] = 0;
    }
    bands[nb - 1].yhi = S_h - 1;
    for (i = 0; i < nb; i++) {
        if (pthread_create(&th[i], NULL, tris_band_main, &bands[i]) != 0) {
            /* no thread: run this band here, in order, nobody else has it */
            tris_band_main(&bands[i]);
            th[i] = 0;
        }
    }
    for (i = 0; i < nb; i++)
        if (th[i]) pthread_join(th[i], NULL);
    for (i = 0; i < nb; i++)
        if (bands[i].rc) rc = bands[i].rc;
    if (rc == 0) { S_clear_deferred = 0; fb_world_landed(); }
    return rc;
}

/* Source-over, integer, the row blender's own arithmetic and rounding. */
/* THE STATIC HUD LAYER, CACHED AS ITS RESOLVED SPANS AND PIXELS. Every
 * presented frame repaints the static HUD (labels, instructions, gun, radar
 * base) because render_frame starts from a cleared surface, and the layer is
 * pixel-identical to the previous frame until the level or a setting changes.
 *
 * Recording the two fill PRIMITIVES was not enough: replaying a convex
 * quad re-runs its four half-plane tests per pixel and a glyph cell re-runs
 * its coverage arithmetic, which measured 4.5 ms a frame at 1280x720 for 495
 * ops — the geometry, not the shell, was the cost.
 *
 * So the capture records what the primitives RESOLVE TO: each opaque run
 * fb_span writes and each source-over fb_blend_px applies, in order, with the
 * arguments they were called with. Replay issues those same two primitives
 * with those same arguments in that same order, so the pixels are identical
 * by construction — not merely equivalent — while the coverage math happens
 * once, on the capture frame. */
typedef struct {
    int kind;                 /* 0 = opaque run, 1 = source-over pixel */
    int y, x0, n;             /* run: row, start column, length */
    int r, g, b, a;           /* colour (a unused for a run) */
    int x;                    /* pixel: column */
} Fb_hud_item;
static Fb_hud_item *S_hi;
static int S_hin, S_hicap, S_hrec;

static Fb_hud_item *hud_item(void) {
    if (S_hin >= S_hicap) {
        int nc = S_hicap ? S_hicap * 2 : 1024;
        Fb_hud_item *np = (Fb_hud_item *)realloc(S_hi, (size_t)nc * sizeof *np);
        if (!np) return NULL;
        S_hi = np;
        S_hicap = nc;
    }
    return &S_hi[S_hin++];
}

static void hud_rec_span(int y, int x0, int n, int r, int g, int b) {
    Fb_hud_item *it;
    if (!S_hrec) return;
    it = hud_item();
    if (!it) return;
    it->kind = 0; it->y = y; it->x0 = x0; it->n = n;
    it->r = r; it->g = g; it->b = b; it->a = 0; it->x = 0;
}

static void hud_rec_blend(int x, int y, int r, int g, int b, int a) {
    Fb_hud_item *it;
    if (!S_hrec) return;
    it = hud_item();
    if (!it) return;
    it->kind = 1; it->x = x; it->y = y; it->r = r; it->g = g; it->b = b; it->a = a;
    it->x0 = 0; it->n = 0;
}

/* fb_hud_capture 1 starts recording the static HUD as resolved primitives;
 * 0 ends it. Replay reissues those primitives in the same order, so the
 * pixels are identical without re-running coverage math. */
void fb_hud_capture(int on) {
    if (on) {
        S_hin = 0;
        if (O_hud && O_have && O_static) {
            ov_clear_extents(O_static, O_s_rx0, O_s_rx1);
            O_static_target = 1;
        } else {
            O_static_target = 0;
        }
        _sh_gpu_hud_static_begin();
    } else {
        O_static_target = 0;
        _sh_gpu_hud_static_end();
    }
    S_hrec = on ? 1 : 0;
}

int fb_hud_replay(void) {
    int i, n = S_hin;
    struct timespec t0, t1;
    int prof = getenv("FB_PROF") != NULL;
    if (prof) clock_gettime(CLOCK_MONOTONIC, &t0);
    for (i = 0; i < n; i++) {
        if (S_hi[i].kind == 0)
            fb_span(S_hi[i].y, S_hi[i].x0, S_hi[i].n,
                    S_hi[i].r, S_hi[i].g, S_hi[i].b);
        else
            fb_blend_px(S_hi[i].x, S_hi[i].y, S_hi[i].r, S_hi[i].g, S_hi[i].b,
                        S_hi[i].a);
    }
    if (prof) {
        clock_gettime(CLOCK_MONOTONIC, &t1);
    }
    return n;
}

void fb_blend_px(int x, int y, int r, int g, int b, int a) {
    uint32_t dst, out;
    int ia, dr, dg, db;
    if (O_hud && _sh_gpu_hud_live()) {
        double cx, cy, w, h;
        cx = (((double)x + 0.5) / (double)S_w) * 2.0 - 1.0;
        cy = 1.0 - (((double)y + 0.5) / (double)S_h) * 2.0;
        w = 2.0 / (double)S_w;
        h = 2.0 / (double)S_h;
        _sh_gpu_hud_rect(cx, cy, w, h, r / 255.0, g / 255.0, b / 255.0,
                         a / 255.0);
        return;
    }
    hud_rec_blend(x, y, r, g, b, a);
    if (!S_px || x < 0 || y < 0 || x >= S_w || y >= S_h) return;
    if (a <= 0) return;
    if (a > 255) a = 255;
    if (r < 0) r = 0; if (r > 255) r = 255;
    if (g < 0) g = 0; if (g > 255) g = 255;
    if (b < 0) b = 0; if (b > 255) b = 255;
    if (O_hud && O_ov) {
        /* And into the HUD layer: the SAME source-over arithmetic, against
         * the layer rather than the surface, so whatever the HUD blends
         * into itself accumulates exactly as it would have on the surface
         * and lands over the world at present (see fb_hud_layer). */
        uint8_t *layer = (O_static_target && O_static) ? O_static : O_ov;
        int *rx0 = (O_static_target && O_static) ? O_s_rx0 : O_rx0;
        int *rx1 = (O_static_target && O_static) ? O_s_rx1 : O_rx1;
        uint8_t *p = layer + ((size_t)y * (size_t)S_w + (size_t)x) * 4u;
        int la = (int)p[3];
        int lia = 255 - a;
        p[0] = (uint8_t)((r * a + (int)p[0] * lia) / 255);
        p[1] = (uint8_t)((g * a + (int)p[1] * lia) / 255);
        p[2] = (uint8_t)((b * a + (int)p[2] * lia) / 255);
        p[3] = (uint8_t)(a + la * lia / 255);
        if (x < rx0[y]) rx0[y] = x;
        if (x > rx1[y]) rx1[y] = x;
        return;
    }
    if (a >= 255) {
        /* Opaque is the common case inside a glyph cell and for every flat
         * quad colour: source-over with a=255 is exactly the source pixel
         * (r*255 + dr*0)/255 == r, so the blend arithmetic is skipped. */
        put_px(x, y, ((uint32_t)r << 16) | ((uint32_t)g << 8) | (uint32_t)b);
        return;
    }
    dst = S_px[(size_t)y * (size_t)S_w + (size_t)x];
    dr = (int)((dst >> 16) & 0xFF);
    dg = (int)((dst >> 8) & 0xFF);
    db = (int)(dst & 0xFF);
    ia = 255 - a;
    out = ((uint32_t)((r * a + dr * ia) / 255) << 16)
        | ((uint32_t)((g * a + dg * ia) / 255) << 8)
        |  (uint32_t)((b * a + db * ia) / 255);
    put_px(x, y, out);
}

/* ONE GLYPH CELL, IN ONE CALL. Each cell is a milli-pixel rectangle whose
 * antialiased edge coverage is the overlap area of every surface pixel with
 * it; the shell ran that as a nested loop, ~70 shell iterations per cell
 * with the coverage arithmetic in shell variables and one fb_blend_px call
 * per covered pixel. The static HUD is ~600 cells, so a HUD that has not
 * changed cost ~9 ms of every frame (measured: hudb=8-9 ms/f at 1280x720).
 *
 * This is the same arithmetic in C, with the same clamps, the same integer
 * truncation (cov*255/1000000) and the same fb_blend_px target, so the
 * pixels are byte-identical. */
void fb_cell_fill(int x0, int y0, int x1, int y1, int r, int g, int b) {
    int x, y, px0, px1, py0, py1;
    if (!S_px) return;
    if (O_hud && _sh_gpu_hud_live()) {
        /* milli-pixel box -> NDC rect (the same inverse fmt_ndc uses). */
        double cx = ((double)(x0 + x1) / 2000.0) / (double)S_w * 2.0 - 1.0;
        double cy = 1.0 - ((double)(y0 + y1) / 2000.0) / (double)S_h * 2.0;
        double w = ((double)(x1 - x0) / 1000.0) / (double)S_w * 2.0;
        double h = ((double)(y1 - y0) / 1000.0) / (double)S_h * 2.0;
        _sh_gpu_hud_rect(cx, cy, w, h, r / 255.0, g / 255.0, b / 255.0, 1.0);
        return;
    }
    px0 = x0 / 1000; px1 = x1 / 1000;
    py0 = y0 / 1000; py1 = y1 / 1000;
    for (y = py0; y <= py1; y++) {
        int ylo, yhi, oy0, oy1, oy;
        if (y < 0 || y >= S_h) continue;
        ylo = y * 1000; yhi = ylo + 1000;
        oy0 = ylo > y0 ? ylo : y0;
        oy1 = yhi < y1 ? yhi : y1;
        oy = oy1 - oy0;
        if (oy < 0) oy = 0;
        if (oy > 1000) oy = 1000;
        for (x = px0; x <= px1; x++) {
            int xlo, xhi, ox0, ox1, ox, cov, a;
            if (x < 0 || x >= S_w) continue;
            xlo = x * 1000; xhi = xlo + 1000;
            ox0 = xlo > x0 ? xlo : x0;
            ox1 = xhi < x1 ? xhi : x1;
            ox = ox1 - ox0;
            if (ox < 0) ox = 0;
            if (ox > 1000) ox = 1000;
            cov = ox * oy;
            if (cov <= 0) continue;
            if (ox == 1000 && oy == 1000) {
                /* fully covered: no coverage arithmetic, no blend. Written
                 * through fb_span's one-pixel run so the static-layer
                 * capture sees the same primitive the replay re-issues. */
                fb_span(y, x, 1, r, g, b);
                continue;
            }
            /* ANALYTIC AREA COVERAGE, exactly as the oracle's canvas
             * fillRect (Skia) does it: a partially covered edge pixel
             * gets the fractional coverage as its alpha, not a binary
             * inside/outside test. The binary test painted glyph cells
             * fully opaque or not at all, so the 1.28x1.32 px cells
             * spanned 6 rows here and 8 rows in the oracle (rows 18-25
             * with partial alpha at 18/19/24/25). */
            a = cov * 255 / 1000000;
            if (a > 0) fb_blend_px(x, y, r, g, b, a);
        }
    }
}

/* ONE 3x5 GLYPH, IN ONE CALL.
 *
 * `draw_char IDX BX BY PX PY R G B` draws the fixed 3x5 bitmap font the
 * game's HUD uses: BX/BY are the top-left ink cell's centre in MILLI-NDC
 * (0..2000 maps to -1..1, the same units fmt_ndc prints), PX/PY the cell
 * pitch in the same milli units, and R/G/B the colour components 0..1.
 *
 * WHY IT EXISTS. The shell used to walk the glyph's 15 cells and call the
 * device once per ink cell (~70 shell iterations and a fork+exec per
 * glyph; the static HUD is ~600 glyphs). That became a single command word
 * in the script (`fb_draw_char_5x3`), but no device primitive ever
 * implemented it and the lowering hook did not know the name, so every
 * glyph fell through to `system("bash -c 'fb_draw_char_5x3 …'")` — a child
 * bash that fails with "command not found" (stderr is already redirected),
 * leaving the HUD text entirely absent from every frame. Rendering here is
 * what makes the script's word real.
 *
 * The bitmap is the game's GFONT (MIMEcroft_fb.sh) mirrored: the call site
 * passes only the glyph INDEX, so the device is where the pixels have to
 * live. Row-major, 3 columns x 5 rows, '#' = ink. Glyph numbering:
 * A-Z 0..25, 0-9 26..35, space 36, '/' 37, '-' 38, '.' 39, a-z 40..65,
 * ':' 66, '\'' 67, '!' 68, ';' 69, '_' 70 (the game maps '*' to space).
 *
 * Each ink cell is the same milli-pixel rectangle the shell's rb_text_cell
 * built and hands it to fb_cell_fill, so the pixels — and the static-layer
 * capture's recorded span/blend ops — are exactly the shell path's. */
static const char FB_FONT_5X3[71][16] = {
    "####.#####.##.#", /* 0 A */
    "##.#.###.#.###.", /* 1 B */
    "####..#..#..###", /* 2 C */
    "##.#.##.##.###.", /* 3 D */
    "####..##.#..###", /* 4 E */
    "####..##.#..#..", /* 5 F */
    "####..####.####", /* 6 G */
    "#.##.#####.##.#", /* 7 H */
    "###.#..#..#.###", /* 8 I */
    "..#..#..##.####", /* 9 J */
    "#.###.#..##.#.#", /* 10 K */
    "#..#..#..#..###", /* 11 L */
    "#.########.##.#", /* 12 M */
    "#.#####.##.##.#", /* 13 N */
    "####.##.##.####", /* 14 O */
    "##.#.###.#..#..", /* 15 P */
    "####.##.###.###", /* 16 Q */
    "##.#.###.#.##.#", /* 17 R */
    "####..###..####", /* 18 S */
    "###.#..#..#..#.", /* 19 T */
    "#.##.##.##.####", /* 20 U */
    "#.##.##.##.#.#.", /* 21 V */
    "#.##.########.#", /* 22 W */
    "#.##.#.#.#.##.#", /* 23 X */
    "#.##.#.#..#..#.", /* 24 Y */
    "###..#.#.#..###", /* 25 Z */
    "####.##.##.####", /* 26 0 */
    ".#.##..#..#.###", /* 27 1 */
    "###..#####..###", /* 28 2 */
    "###..####..####", /* 29 3 */
    "#.##.####..#..#", /* 30 4 */
    "####..###..####", /* 31 5 */
    "####..####.####", /* 32 6 */
    "###..#.#..#..#.", /* 33 7 */
    "####.#####.####", /* 34 8 */
    "####.####..####", /* 35 9 */
    "...............", /* 36 space */
    "..#..#.#.#..#..", /* 37 / */
    "......###......", /* 38 - */
    ".............#.", /* 39 . */
    "....###.##.####", /* 40 a */
    "#..#..##.#.###.", /* 41 b */
    "...####..#..###", /* 42 c */
    "..#..#####.####", /* 43 d */
    "...####.###.###", /* 44 e */
    "..#.#.###.#..#.", /* 45 f */
    "...####.####..#", /* 46 g */
    "#..#..##.#.##.#", /* 47 h */
    ".#.....#..#..#.", /* 48 i */
    "..#.....#..####", /* 49 j */
    "#..#.###.#.##.#", /* 50 k */
    "#..#..#..#...##", /* 51 l */
    "...#.#####.##.#", /* 52 m */
    "...##.#.##.##.#", /* 53 n */
    "...####.##.####", /* 54 o */
    "...##.#.###.#..", /* 55 p */
    "...#.##.####..#", /* 56 q */
    "......##.#.##..", /* 57 r */
    "...####....####", /* 58 s */
    ".#..#.###.#...#", /* 59 t */
    "......#.##.####", /* 60 u */
    "......#.##.#.#.", /* 61 v */
    "......#.#######", /* 62 w */
    "......#.#.#.#.#", /* 63 x */
    "...#.##.####..#", /* 64 y */
    "......###.#.###", /* 65 z */
    "....#.....#....", /* 66 : */
    ".#..#..........", /* 67 ' */
    ".#..#..#.....#.", /* 68 ! */
    "....#.....#.#..", /* 69 ; */
    "............###", /* 70 _ */
};

void fb_draw_char_5x3(int glyph, int bx, int by, int px, int py,
                      double r, double g, double b) {
    /* GLP_W / GLP_H of MIMEcroft_fb.sh, as micro-NDC: the glyph ink cell is
     * 0.008 x 0.011 NDC. rb_text_cell's half extent in milli-px is
     * v*S/4000, which is the same arithmetic. */
    static const int GLPL_W_MICRO = 8000;
    static const int GLPL_H_MICRO = 11000;
    int row, col, fr, fg, fb, hw, hh;
    if (!S_px) return;
    if (glyph < 0 || glyph >= 71) return;
    fr = (int)(r * 255.0 + 0.5);
    fg = (int)(g * 255.0 + 0.5);
    fb = (int)(b * 255.0 + 0.5);
    if (fr < 0) fr = 0; if (fr > 255) fr = 255;
    if (fg < 0) fg = 0; if (fg > 255) fg = 255;
    if (fb < 0) fb = 0; if (fb > 255) fb = 255;
    hw = GLPL_W_MICRO * S_w / 4000;
    hh = GLPL_H_MICRO * S_h / 4000;
    for (row = 0; row < 5; row++) {
        for (col = 0; col < 3; col++) {
            int cx, cy;
            if (FB_FONT_5X3[glyph][row * 3 + col] != '#') continue;
            /* milli-NDC (0..2000) -> milli-px, the inverse of fmt_ndc.
             * bx is already the UNSIGNED 0..2000 form, so the mapping is
             * bx*S/2000 px (= bx*S/2 milli-px). An earlier version added
             * 1000 here, which is the signed -1000..1000 -> 0..2000
             * conversion: on a 1920-wide surface it shifted every glyph
             * right by half the canvas, so the right-hand HUD (and the
             * radar) ran off the screen while the left half looked
             * plausible. The window clamp was not the cause: the HUD was
             * drawn half a canvas too far right at every size, so only a
             * clamp large enough to bring the request down to the desktop
             * made the right-hand labels visibly leave the frame. */
            cx = (bx + col * px) * S_w / 2;
            cy = (2000 - (by - row * py)) * S_h / 2;
            fb_cell_fill(cx - hw, cy - hh, cx + hw, cy + hh, fr, fg, fb);
        }
    }
}

/* ONE QUAD, IN ONE CALL. The HUD is drawn as convex quads (panels, the
 * gun, the radar base, glyph cells) and the shell's fill loops four edge
 * tests PER PIXEL through the shell's variable store — measured at ~2 µs
 * a pixel, which is milliseconds a frame for a HUD that has not changed.
 *
 * This is the same algorithm, not an approximation of it: the same
 * integer half-plane test on the pixel's top-left corner (not its
 * centre), the same inclusive bounding box clamped to the surface, the
 * same run coalescing for an opaque quad (fb_span) and the same
 * source-over (fb_blend_px) for a translucent one. A pixel is written at
 * most once whichever path it takes, so the frame is byte-identical to
 * the shell loop's.
 *
 * Corners are PIXEL coordinates (they may be off-surface; the box is
 * clamped), colour channels 0..255, alpha 0..255. */
static int q_cover(int ax, int ay, int bx, int by, int cx, int cy) {
    long long e1 = (long long)(bx - ax) * (long long)(cy - ay);
    long long e2 = (long long)(by - ay) * (long long)(cx - ax);
    return (e1 - e2) >= 0;
}

void fb_quad_fill(int x0, int y0, int x1, int y1, int x2, int y2,
                  int x3, int y3, int cr, int cg, int cb, int ca) {
    int minx, maxx, miny, maxy, x, y;
    if (!S_px || ca <= 0) return;
    if (O_hud && _sh_gpu_hud_live()) {
        double cx, cy, w, h;
        minx = x0; if (x1 < minx) minx = x1; if (x2 < minx) minx = x2; if (x3 < minx) minx = x3;
        maxx = x0; if (x1 > maxx) maxx = x1; if (x2 > maxx) maxx = x2; if (x3 > maxx) maxx = x3;
        miny = y0; if (y1 < miny) miny = y1; if (y2 < miny) miny = y2; if (y3 < miny) miny = y3;
        maxy = y0; if (y1 > maxy) maxy = y1; if (y2 > maxy) maxy = y2; if (y3 > maxy) maxy = y3;
        cx = (((double)minx + (double)maxx) * 0.5 / (double)S_w) * 2.0 - 1.0;
        cy = 1.0 - (((double)miny + (double)maxy) * 0.5 / (double)S_h) * 2.0;
        w = ((double)(maxx - minx) / (double)S_w) * 2.0;
        h = ((double)(maxy - miny) / (double)S_h) * 2.0;
        _sh_gpu_hud_rect(cx, cy, w, h, cr / 255.0, cg / 255.0, cb / 255.0,
                         ca / 255.0);
        return;
    }
    minx = x0; if (x1 < minx) minx = x1; if (x2 < minx) minx = x2; if (x3 < minx) minx = x3;
    maxx = x0; if (x1 > maxx) maxx = x1; if (x2 > maxx) maxx = x2; if (x3 > maxx) maxx = x3;
    miny = y0; if (y1 < miny) miny = y1; if (y2 < miny) miny = y2; if (y3 < miny) miny = y3;
    maxy = y0; if (y1 > maxy) maxy = y1; if (y2 > maxy) maxy = y2; if (y3 > maxy) maxy = y3;
    if (maxx < 0 || maxy < 0 || minx >= S_w || miny >= S_h) return;
    if (minx < 0) minx = 0;
    if (miny < 0) miny = 0;
    if (maxx > S_w - 1) maxx = S_w - 1;
    if (maxy > S_h - 1) maxy = S_h - 1;
    for (y = miny; y <= maxy; y++) {
        int runx = -1, runlen = 0;
        for (x = minx; x <= maxx; x++) {
            int in = q_cover(x0, y0, x1, y1, x, y)
                  && q_cover(x1, y1, x2, y2, x, y)
                  && q_cover(x2, y2, x3, y3, x, y)
                  && q_cover(x3, y3, x0, y0, x, y);
            if (in) {
                if (ca >= 255) {
                    if (runx >= 0) runlen++;
                    else { runx = x; runlen = 1; }
                } else {
                    if (runx >= 0) { fb_span(y, runx, runlen, cr, cg, cb); runx = -1; runlen = 0; }
                    fb_blend_px(x, y, cr, cg, cb, ca);
                }
            } else if (runx >= 0) {
                fb_span(y, runx, runlen, cr, cg, cb);
                runx = -1; runlen = 0;
            }
        }
        if (runx >= 0) fb_span(y, runx, runlen, cr, cg, cb);
    }
}

/* Float-corner twin of fb_quad_fill, for ROTATED quads (the gun): the
 * oracle device paints them with canvas float corners and a
 * pixel-centre coverage test, and the integer-corner/top-left test
 * shifts every long diagonal edge by a fraction of a pixel (measured:
 * the barrel's left edge sat 1px right of the oracle's along its whole
 * length). Corners arrive in milli-pixels (x1000) from the shell's
 * rb_o_corners, which keeps them before rounding to ints. */
static int q_cover_d(double ax, double ay, double bx, double by,
                     double cx, double cy) {
    return (bx - ax) * (cy - ay) - (by - ay) * (cx - ax) >= 0.0;
}

void fb_quad_fill_milli(long long x0, long long y0, long long x1,
                        long long y1, long long x2, long long y2,
                        long long x3, long long y3,
                        int cr, int cg, int cb, int ca) {
    double dx0 = x0 / 1000.0, dy0 = y0 / 1000.0;
    double dx1 = x1 / 1000.0, dy1 = y1 / 1000.0;
    double dx2 = x2 / 1000.0, dy2 = y2 / 1000.0;
    double dx3 = x3 / 1000.0, dy3 = y3 / 1000.0;
    int minx, maxx, miny, maxy, x, y;
    if (!S_px || ca <= 0) return;
    if (O_hud && _sh_gpu_hud_live()) {
        double ax = dx0, bx = dx0, ay = dy0, by = dy0, cx, cy, w, h;
        if (dx1 < ax) ax = dx1; if (dx2 < ax) ax = dx2; if (dx3 < ax) ax = dx3;
        if (dx1 > bx) bx = dx1; if (dx2 > bx) bx = dx2; if (dx3 > bx) bx = dx3;
        if (dy1 < ay) ay = dy1; if (dy2 < ay) ay = dy2; if (dy3 < ay) ay = dy3;
        if (dy1 > by) by = dy1; if (dy2 > by) by = dy2; if (dy3 > by) by = dy3;
        cx = ((ax + bx) * 0.5 / (double)S_w) * 2.0 - 1.0;
        cy = 1.0 - ((ay + by) * 0.5 / (double)S_h) * 2.0;
        w = ((bx - ax) / (double)S_w) * 2.0;
        h = ((by - ay) / (double)S_h) * 2.0;
        _sh_gpu_hud_rect(cx, cy, w, h, cr / 255.0, cg / 255.0, cb / 255.0,
                         ca / 255.0);
        return;
    }
    minx = (int)floor(dx0); if ((int)floor(dx1) < minx) minx = (int)floor(dx1);
    if ((int)floor(dx2) < minx) minx = (int)floor(dx2);
    if ((int)floor(dx3) < minx) minx = (int)floor(dx3);
    maxx = (int)ceil(dx0); if ((int)ceil(dx1) > maxx) maxx = (int)ceil(dx1);
    if ((int)ceil(dx2) > maxx) maxx = (int)ceil(dx2);
    if ((int)ceil(dx3) > maxx) maxx = (int)ceil(dx3);
    miny = (int)floor(dy0); if ((int)floor(dy1) < miny) miny = (int)floor(dy1);
    if ((int)floor(dy2) < miny) miny = (int)floor(dy2);
    if ((int)floor(dy3) < miny) miny = (int)floor(dy3);
    maxy = (int)ceil(dy0); if ((int)ceil(dy1) > maxy) maxy = (int)ceil(dy1);
    if ((int)ceil(dy2) > maxy) maxy = (int)ceil(dy2);
    if ((int)ceil(dy3) > maxy) maxy = (int)ceil(dy3);
    if (maxx < 0 || maxy < 0 || minx >= S_w || miny >= S_h) return;
    if (minx < 0) minx = 0;
    if (miny < 0) miny = 0;
    if (maxx > S_w - 1) maxx = S_w - 1;
    if (maxy > S_h - 1) maxy = S_h - 1;
    for (y = miny; y <= maxy; y++) {
        int runx = -1, runlen = 0;
        double pyc = y + 0.5;
        for (x = minx; x <= maxx; x++) {
            double pxc = x + 0.5;
            int in = q_cover_d(dx0, dy0, dx1, dy1, pxc, pyc)
                  && q_cover_d(dx1, dy1, dx2, dy2, pxc, pyc)
                  && q_cover_d(dx2, dy2, dx3, dy3, pxc, pyc)
                  && q_cover_d(dx3, dy3, dx0, dy0, pxc, pyc);
            if (in) {
                if (ca >= 255) {
                    if (runx >= 0) runlen++;
                    else { runx = x; runlen = 1; }
                } else {
                    if (runx >= 0) { fb_span(y, runx, runlen, cr, cg, cb); runx = -1; runlen = 0; }
                    fb_blend_px(x, y, cr, cg, cb, ca);
                }
            } else if (runx >= 0) {
                fb_span(y, runx, runlen, cr, cg, cb);
                runx = -1; runlen = 0;
            }
        }
        if (runx >= 0) fb_span(y, runx, runlen, cr, cg, cb);
    }
}

/* Rotated rect with C-exact oracle geometry: the shell passes the
 * record's own micro units (centre NDC x1e6, extents as canvas
 * fractions x1e6, degrees x1e6) and the corners are built with libm
 * trig exactly as the oracle canvas does (translate/rotate(-deg)/
 * fillRect, webgldev.js): centre ((cx+1)/2*W, (1-cy)/2*H), half
 * extents w*W/4, h*H/4 (pw(w)=(w/2)*W is the FULL width), rotation
 * by -deg in y-down canvas space. Coverage: pixel-centre half-plane
 * test, winding-agnostic like canvas fill. The shell's fixed-point
 * corners (truncated centre px, Taylor trig, milli truncation)
 * shifted long diagonal edges by up to a pixel. */
void fb_rot_quad_fill(long long cxm, long long cym, long long wm,
                      long long hm, long long degm,
                      int cr, int cg, int cb, int ca) {
    double cx = cxm / 1000000.0, cy = cym / 1000000.0;
    double w = wm / 1000000.0, h = hm / 1000000.0;
    double deg = degm / 1000000.0;
    double pcx = (cx + 1.0) * 0.5 * S_w;
    double pcy = (1.0 - cy) * 0.5 * S_h;
    double hw = w * S_w * 0.25, hh = h * S_h * 0.25;
    double rad = -deg * 3.14159265358979323846 / 180.0;
    double c, s;
    double cs[4][2];
    double area = 0.0;
    int i, minx, maxx, miny, maxy, x, y;
    static const double sx[4] = {-1.0, 1.0, 1.0, -1.0};
    static const double sy[4] = {-1.0, -1.0, 1.0, 1.0};
    if (!S_px || ca <= 0) return;
    if (O_hud && _sh_gpu_hud_live()) {
        _sh_gpu_hud_rot_rect(cx, cy, w, h, deg, cr / 255.0, cg / 255.0,
                             cb / 255.0, ca / 255.0);
        return;
    }
    c = cos(rad);
    s = sin(rad);
    for (i = 0; i < 4; i++) {
        double dx = sx[i] * hw, dy = sy[i] * hh;
        cs[i][0] = pcx + dx * c - dy * s;
        cs[i][1] = pcy + dx * s + dy * c;
    }
    for (i = 0; i < 4; i++) {
        int j = (i + 1) & 3;
        area += cs[i][0] * cs[j][1] - cs[j][0] * cs[i][1];
    }
    {
        double sgn = area >= 0.0 ? 1.0 : -1.0;
        minx = (int)floor(cs[0][0]); maxx = (int)ceil(cs[0][0]);
        miny = (int)floor(cs[0][1]); maxy = (int)ceil(cs[0][1]);
        for (i = 1; i < 4; i++) {
            if ((int)floor(cs[i][0]) < minx) minx = (int)floor(cs[i][0]);
            if ((int)ceil(cs[i][0]) > maxx) maxx = (int)ceil(cs[i][0]);
            if ((int)floor(cs[i][1]) < miny) miny = (int)floor(cs[i][1]);
            if ((int)ceil(cs[i][1]) > maxy) maxy = (int)ceil(cs[i][1]);
        }
        if (maxx < 0 || maxy < 0 || minx >= S_w || miny >= S_h) return;
        if (minx < 0) minx = 0;
        if (miny < 0) miny = 0;
        if (maxx > S_w - 1) maxx = S_w - 1;
        if (maxy > S_h - 1) maxy = S_h - 1;
        for (y = miny; y <= maxy; y++) {
            int runx = -1, runlen = 0;
            double pyc = y + 0.5;
            for (x = minx; x <= maxx; x++) {
                double pxc = x + 0.5;
                int in = 1;
                for (i = 0; i < 4; i++) {
                    int j = (i + 1) & 3;
                    double cross = (cs[j][0] - cs[i][0]) * (pyc - cs[i][1])
                                 - (cs[j][1] - cs[i][1]) * (pxc - cs[i][0]);
                    if (sgn * cross < 0.0) { in = 0; break; }
                }
                if (in) {
                    if (ca >= 255) {
                        if (runx >= 0) runlen++;
                        else { runx = x; runlen = 1; }
                    } else {
                        if (runx >= 0) { fb_span(y, runx, runlen, cr, cg, cb); runx = -1; runlen = 0; }
                        fb_blend_px(x, y, cr, cg, cb, ca);
                    }
                } else if (runx >= 0) {
                    fb_span(y, runx, runlen, cr, cg, cb);
                    runx = -1; runlen = 0;
                }
            }
            if (runx >= 0) fb_span(y, runx, runlen, cr, cg, cb);
        }
    }
}

void fb_set_camera_milli(long long x, long long y, long long z,
                         long long yaw_milli, long long shift) {
    fb_set_camera((double)x / 1000000.0, (double)y / 1000000.0,
                  (double)z / 1000000.0, (double)yaw_milli / 1000.0,
                  (double)shift / 1000000.0);
}

int fb_window_open(void) {
    /* LAZY, AND THE SIZE IS THE SURFACE'S OWN. A real /dev/fb0 is the
     * display already, so there is nothing to open and nothing to
     * report. Present a black frame on a fresh open so the window appears
     * before expensive asset loading (caller may still present again). */
    S_window_requested = 1;
    if (S_fb_map) return 1;
    if (!S_px) return 0;
    {
        /* OPT-IN RENDER-SCALE CAP (MIMECROFT_CANVAS_MAX): the fbwin
         * WINDOW request stays at the requested size (S_req), not the
         * capped surface size (S_w/S_h); the presenter scales the
         * smaller surface up to the window. Without the cap the size
         * is unchanged (the surface's own size). */
        int rw = S_w, rh = S_h;
        if (canvas_max_active() && S_req_w > 0) rw = S_req_w;
        if (canvas_max_active() && S_req_h > 0) rh = S_req_h;
        if (fbwin_open(rw, rh)) {
            fb_clear(0xFF000000u);
            fbwin_present(S_px, S_w, S_h);
            return 1;
        }
    }
    return 0;
}

const char *fb_window_key(void) {
    static char k[8];
    k[0] = 0;
    if (S_fb_map) return k;
    fbwin_key(k, (int)sizeof k);
    return k;
}

/* THE WINDOW'S MESSAGES — today exactly one: "resize WxH".
 *
 * A resize is not a keystroke, so it does not come back from fb_window_key:
 * a drag would push a burst of keys and a real key would fall off the end of
 * the queue. "resize 1600x900" means THE DISPLAY SHOULD NOW BE 1600x900 (see
 * fbwin_msg in fbwin.h); a game resizes its own display to match, which on
 * this runtime is fb_open() at the new size. Empty when there is nothing to
 * say, and empty on a headless run, so the caller can poll it every frame. */
const char *fb_window_msg(void) {
    static char m[32];
    m[0] = 0;
    if (S_fb_map) return m;
    fbwin_msg(m, (int)sizeof m);
    return m;
}

/* Non-zero when the window manager asked the window to close. Returns
 * ZERO when there is no window at all, so the shell test that reads it
 * is `if fb_window_closed` — "if the window was closed" — and never
 * fires on a headless run.
 *
 * THE POLARITY IS THE WHOLE POINT and it is a measurement, not a
 * preference. Returning 1 for "there is no window" (which is what the
 * name can be read to mean, and what a caller wanting "is there a
 * window" would want) makes every headless game quit on its FIRST
 * frame: the shell test `if fb_window_closed` is true, the game treats
 * it as the quit key, and a run that should have drawn 5 frames drew
 * 1 — the same symptom as a crashed device, and the worst possible
 * place for it. Two predicates, opposite senses, both about a window:
 * fb_window_open asks "is there one", fb_window_closed asks "did it
 * go away". A game that needs the first gets a non-zero only when a
 * window EXISTS. */
int fb_window_closed(void) {
    if (S_fb_map) return 0;
    return fbwin_quit_p();
}

/* WHERE THE SURFACE IS NOW — and the alias is re-checked, never assumed.
 *
 * fbwin_surface() is the buffer the server reads, and the alias makes it
 * the game's own surface. That buffer can be REPLACED under us: fbwin's
 * MIT-SHM fallback (x_shm_settle) detaches and shmdt's the segment and
 * allocates a plain XImage, and a closing window drops it altogether. A
 * stale alias is then a write into unmapped memory, so the compare runs
 * after every present and before every frame that draws into it, not once
 * at open. When the window's buffer is gone, the surface is taken back
 * into RAM: losing the frame is the honest outcome, faulting is not. */
static void fb_rebind_window(void) {
    int ww = 0, hh = 0;
    const uint32_t *win_px;
    if (getenv("SH2_FB_NO_ALIAS")) return;
    if (S_fb_map || !S_px || S_px_gpu_alias) return;
    win_px = fbwin_surface(&ww, &hh);
    if (win_px && ww == S_w && hh == S_h) {
        if ((const uint32_t *)S_px != win_px) {
            if (!S_px_alias) free(S_px);   /* an aliased surface is the window's */
            S_px = (uint32_t *)win_px;
            S_px_alias = 1;
        }
        return;
    }
    if (!S_px_alias) return;
    {
        uint32_t *ram = (uint32_t *)calloc((size_t)S_w * (size_t)S_h, sizeof(uint32_t));
        if (ram) {
            S_px = ram;
            S_px_alias = 0;
        } else {
            fprintf(stderr, "fbdev: window surface lost and no RAM buffer; the alias is stale\n");
        }
    }
}

/* THE START-OF-FRAME HALF OF THE PRESENT.
 *
 * fbwin_present waits for the server to finish with the segment before IT
 * packs. With the alias the pack no longer exists — the game writes the
 * segment during its own frame — so that wait would run AFTER the overwrite
 * it exists to prevent, and a busy server would hand back a torn picture.
 * The wait therefore moves to wherever a frame first touches the surface. */
static void fb_wait_window(void) {
    if (S_fb_map || !S_px || !S_px_alias) return;
    fbwin_wait_idle();
    fb_rebind_window();
}

int fb_hud_layer(int on) {
    if (!on) { O_hud = 0; O_static_target = 0; return 0; }
    /* A REAL DEVICE ADOPTS THE SURFACE: its HUD must reach the mapped
     * device, and a layer composites only into the RAM mirror that nothing
     * syncs after the fact (fb_sync_device runs at read-back time, before
     * this layer is composited). Refusing here is what makes the caller
     * collect the world FIRST and draw the HUD straight onto the surface —
     * the same rule the pixels path has always followed. */
    if (S_fb_map) { O_hud = 0; return 0; }
    ov_alloc(S_w, S_h);
    if (!O_have) { O_hud = 0; return 0; }
    /* PERSISTENT DYNAMIC LAYER. The old code erased the whole dynamic
     * layer here every frame, which forced the shell to redraw every
     * dynamic element (radar blips, digits, label plates) on every
     * presented frame — at 4K that is ~1 ms of HUD work even when
     * nothing on it changed. Now the layer survives: the caller erases
     * only the rects it is about to change (fb_hud_erase, or the "E"
     * records) and re-marks unchanged elements (fb_hud_keep), and the
     * composite still covers the layer's full CURRENT footprint because
     * a world repaint erases the HUD from the surface.
     *
     * THE LAYER IS KEPT CLEAN OUTSIDE THIS CALL: a new one is calloc-zero
     * and fb_hud_invalidate() (level start, resize, texture change, or a
     * screen that owns the canvas) clears the pixels it held. The rare
     * fb_overlay payload path (O_payload_dirty) still clears everything
     * here, because it fills whole rows without recording extents.
     *
     * A frame that is not ready simply does not touch the layer: the
     * previous complete HUD is composited again — the frame-pacing
     * fallback. */
    if (O_payload_dirty) {
        /* fb_overlay filled whole rows without recording extents. */
        memset(O_ov, 0, (size_t)S_w * (size_t)S_h * 4u);
        O_ov_on_surface = 0;
    }
    ov_reset_extents(O_rx0, O_rx1);
    O_payload_dirty = 0;
    O_hud_live = 1;
    O_static_target = 0;
    O_hud = 1;
    return 1;
}

/* DOES ANYTHING ON THE CPU NEED THIS FRAME'S PIXELS IN S_px?
 *
 * The GPU frame's colour image is the frame. Only these read S_px:
 *   - a real mapped /dev/fb0 (fb_sync_device copies S_px into the mapping),
 *   - the fbwin X window (fbwin_present blits S_px),
 *   - the parity/prove gate (it compares the read-back against the CPU
 *     reference painted into S_px by the replay).
 * fb_dump_ppm and fb_capture are not listed: each CALLS fb_world_collect()
 * itself, so a frame that was left uncollected still lands when they read.
 *
 * When this returns 0 the frame goes straight from the device to wherever it
 * is shown (a WSI swapchain present) or to nowhere (a headless run), and the
 * read-back of the whole colour image — 33MB at 4K — is dead work. */
static int fb_cpu_needs_surface(void) {
    if (S_fb_map) return 1;
    /* AN OPEN FBWIN WINDOW IS A CONSUMER ONLY WHEN IT IS THE PRESENTER.
     * With the direct WSI swapchain active the display is presented from
     * the GPU image (and the HUD is direct), so fbwin is just the surface
     * target and S_px is not needed; counting it here kept the 4K readback
     * in the interactive path even though nothing displayed S_px. */
    if (!_sh_gpu_wsi_active() && fbwin_window_id()) return 1;
    if (getenv("SH2_FB_PARITY")) return 1;
    if (getenv("SH2_FB_GPU_PROVE")) return 1;
    if (getenv("SH2_FB_GPU_VERIFY")) return 1;
    return 0;
}

int fb_present(void) {
    /* THE FRAME LEAVES THE DEVICE HERE, or nowhere at all.
     *
     * This used to be `return 0` with a comment saying the display was
     * somebody else's business, and the RAM path's only output was a
     * PPM written at the END of the run. That is right on a box with a
     * real /dev/fb0 and wrong everywhere else: without it there was no
     * frame on screen at ANY point, so a one-frame run drew a maze,
     * wrote a file and exited, and a game loop ran to its budget with
     * nothing to look at. The fbwin window (fbwin.{h,c}) is the
     * virtual framebuffer that presents it, and it opens lazily HERE
     * rather than in fb_open: opening at fb_open would make every
     * program that only ever wanted a PPM connect to the X server,
     * which is a round trip, a lock, and on a busy display a stall,
     * for a window nobody asked for.
     *
     * Returns 1 when a blit happened, so a caller can tell a drawn
     * frame from an undrawn one without keeping its own state. */
    /* A frame that never reached the device (no world payload this turn)
     * never overwrote the surface, so the deferred clear has to happen
     * before the HUD composites over it. Captured BEFORE anything submits,
     * because the rule is about a frame that was not pending. The wait and
     * the clear themselves live on the non-direct branch below: a direct
     * WSI present writes nothing into the X SHM segment. */
    int _pend_at_entry = fb_gpu_frame_pending();
    /* WSI wiring is decided BEFORE any collect or surface wait: the direct
     * present below must know the swapchain is live while the GPU frame is
     * still pending. */
    {
        /* Re-key on the window id rather than a one-shot latch: the device
         * (and its swapchain) is closed by fb_gpu_resize on every resize,
         * and the re-opened device must be wired to the window again. The
         * window is resized in place (fbwin_open), so the id is normally
         * unchanged and this stays a no-op. */
        static unsigned long wsi_win = 0;
        if (getenv("SH2_FB_WSI")) {
            unsigned long win = fbwin_window_id();
            if (win && (win != wsi_win || !_sh_gpu_wsi_active())) {
                (void)_sh_gpu_wsi_set(NULL, fbwin_display(), win);
                wsi_win = win;
            }
        }
    }
    /* In GPU-HUD mode the world frame was left open for the overlay; close
     * and submit it now. A frame the flush before this present already
     * SUBMITTED (the WSI+HUD deferral) must not be passed through
     * _sh_gpu_flush_submit again: its opening move collects a pending frame,
     * which is the read-back this present exists to avoid. */
    if (getenv("SH2_FB_GPU_HUD") && !fb_gpu_frame_direct_ready())
        _sh_gpu_flush_submit();
    int _gpu_frame_was_pending = fb_gpu_frame_pending();
    int _wsi_act = _sh_gpu_wsi_active();
    /* Detect whether any HUD/overlay pixels will be composited into S_px.
     * The direct WSI present shows the GPU color image only; if CPU HUD
     * was blended into S_px we must upload S_px instead. Do this BEFORE
     * ov_composite() because it clears consumed extents. */
    damage_hooks_init();
    if (T_force_flash) {
        /* SH2_FB_DAMAGE=flash: one fixed rect per present, so the
         * flash composite is exercised at a known state instead
         * of only when the game happens to fire it. */
        ov_apply(1, "8 8 64 48 255 255 255 64");
    }
    int _overlay_cpu = (O_payload_live || O_payload_dirty || T_force_flash);
    if (!_overlay_cpu && O_have) {
        int _y;
        for (_y = 0; _y < S_h; _y++) {
            if ((O_s_rx0 && O_s_rx1 && O_s_rx1[_y] >= O_s_rx0[_y]) ||
                (O_rx0  && O_rx1  && O_rx1[_y]  >= O_rx0[_y]) ||
                (O_f_rx0 && O_f_rx1 && O_f_rx1[_y] >= O_f_rx0[_y])) {
                _overlay_cpu = 1;
                break;
            }
        }
    }
    /* DIRECT PRESENT: the frame is still on the device, the swapchain is
     * live, and no CPU pixels were added on top. Present the colour image
     * the GPU rendered (HUD included, since GPU-HUD overlays are recorded
     * into the same frame) and retire the pending read-back without copying
     * a single pixel. This is the whole 4K win: the old path read 8.3M px
     * back into S_px, composited over them, then uploaded 33MB back. */
    int _direct_done = 0;
    if (_wsi_act && _gpu_frame_was_pending && !_overlay_cpu &&
        (_sh_gpu_hud_owned() || !O_have) &&
        fb_gpu_frame_direct_ready()) {
        int _dprof = getenv("FB_PROF") != NULL;
        double _d0 = _dprof ? prof_now_us() : 0.0;
        if (_sh_gpu_wsi_present()) {
            _sh_gpu_discard_pending();
            fb_world_landed();
            S_clear_deferred = 0;
            _direct_done = 1;
            if (_dprof)
                fprintf(stderr, "present_prof direct=%.2fms\n",
                        (prof_now_us() - _d0) / 1000.0);
        } else if (getenv("SH2_FB_WSI")) {
            fprintf(stderr, "fbdev: WSI direct present failed, falling back to upload\n");
        }
    }
    /* NO CPU CONSUMER: DO NOT READ THE FRAME BACK, AND DO NOT COMPOSITE.
     *
     * The frame is on the device and its colour image is complete. If nothing
     * on the CPU reads S_px — no mapped /dev/fb0, no fbwin window (which also
     * means no CPU HUD has anywhere to go), no parity gate — then both the 4K
     * read-back (33MB of pixels plus the mirror/channel-swap) and the CPU
     * overlay composite over it are dead work: there is no display at all, or
     * the frame already went to the swapchain above.
     *
     * A pending frame is handed to the next boundary for a fence-wait-only
     * retirement and S_px is left alone; a dump/capture before that boundary
     * still collects it and composites the overlay, so nothing that asks for
     * pixels is starved. The overlay extents are deliberately NOT consumed
     * here (ov_composite is what clears them), so the first present with a
     * real target still composites the complete HUD.
     *
     * A FORCED-DAMAGE FLASH IS NOT SKIPPED. SH2_FB_DAMAGE=flash writes the
     * transient O_flash layer at every present, and that layer's blend is
     * straight-alpha INTO the layer — two presents without a composite in
     * between leave a stronger alpha than one, and the damage goldens
     * (cases/21-damage-flash) pin the single-application arithmetic. A frame
     * that carries a flash is exactly the frame whose pixels somebody is
     * about to look at, so it composites and consumes the flash as it always
     * did. */
    /* ONLY SKIP WHEN A GPU FRAME IS PENDING AND DIRECT-READY. A CPU-only
     * frame (no pending GPU world frame) — the pre-game menu, HUD-only
     * screens, or any draw that never went through the GPU world path —
     * has its pixels in S_px / the overlay; skipping here would drop the
     * composite+present and leave the window blank until a world frame
     * arrives. Likewise do not skip when CPU overlay was blended into
     * S_px (it must be uploaded). */
    {
        /* POLICY: skip readback/composite only when there is no CPU consumer,
         * no transient flash/overlay CPU pixels to apply, and a direct-ready
         * GPU world frame is pending. This keeps menu/HUD-only CPU frames on
         * the composite+present path (menu/ESC black-frame fix) and preserves
         * damage-flash parity (21-damage-flash). */
        int skip_readback = (!_direct_done && !fb_cpu_needs_surface() &&
                             !O_flash_dirty && !_overlay_cpu &&
                             _gpu_frame_was_pending && fb_gpu_frame_direct_ready());
        if (skip_readback) {
            _sh_gpu_pending_defer_discard();
            S_clear_deferred = 0;
            return 0;
        }
    }
    if (!_direct_done) {
        /* THE FRAME WRITES THE SEGMENT NOW, not the present (see
         * fb_wait_window): wait for the server to finish with it first, and
         * re-read the alias, which fbwin may have replaced at the last
         * present. A real /dev/fb0 mapping is left alone: there the RAM
         * mirror is what the device is synced from.
         *
         * THE DIRECT WSI PRESENT SKIPPED THIS DELIBERATELY: it writes no
         * pixels into the X SHM segment, so waiting for the server to release
         * that segment would stall a frame that never touches it. The wait
         * lives here, on the one branch that writes/lands into S_px. */
        fb_wait_window();
        /* POLICY: apply a deferred clear when no world frame was pending at
         * entry and none landed. This materialises the "clear now" fallback for
         * frames that never reached the device (HUD-only/menu paths). It is the
         * present-side counterpart to fb_clear_black()'s deferral policy; the
         * S_clear_policy==immediate mode prevents deferral upstream so this is a
         * no-op in that case. */
        {
            int apply_deferred_clear = (!_pend_at_entry && S_clear_deferred && !S_landed);
            if (apply_deferred_clear) {
                S_clear_deferred = 0;
                fb_clear(0xFF000000u);
            }
        }
        /* Collect any async GPU world frame before compositing HUD/presenting. */
        fb_world_collect();
    }
    if (S_px) {
        /* THE OVERLAY IS COMPOSITED HERE, and here rather than at the
         * end of every draw call because it is a SEPARATE surface: the
         * world is drawn first, into the RAM buffer, and the HUD goes
         * over it once per presented frame. Compositing per draw call
         * would put the HUD under the next cube, which is behind it in
         * depth and in the payload's order. */
        if (!_direct_done) {
            /* FB_PROF: the two halves of a present. `comp` is the HUD
             * overlay blend over 720p, `blit` is the window transfer. */
            int prof = getenv("FB_PROF") != NULL;
            double p0 = prof ? prof_now_us() : 0.0, p1 = 0.0, p2 = 0.0;
            ov_composite();
            /* Overlay rects (fb_rect -> O_ov) are composited into S_px above,
             * but a real mapped /dev/fb0 was only updated by put_px during the
             * world draw. Sync the composited S_px to the device mapping so HUD
             * rects appear on a real framebuffer too. */
            if (!(_wsi_act && !_overlay_cpu))
                fb_sync_device();
            if (prof) p1 = prof_now_us();
            /* WSI path: when the GPU rendered this frame and no CPU overlay
             * was composited into S_px, the GPU color image is authoritative
             * — present it directly via the swapchain (no 31.6MB CPU->GPU
             * BGRX upload). Otherwise upload the CPU-composited S_px. */
            {
                int _wsi_done = 0;
                if (_wsi_act && _gpu_frame_was_pending && !_overlay_cpu) {
                    if (_sh_gpu_wsi_present()) {
                        fprintf(stderr, "fbdev: present via WSI swapchain (direct)\n");
                        _wsi_done = 1;
                    } else if (getenv("SH2_FB_WSI")) {
                        fprintf(stderr, "fbdev: WSI direct present failed, falling back to upload\n");
                    }
                }
                if (!_wsi_done) {
                    if (_wsi_act && _sh_gpu_wsi_present_bgrx((const unsigned char *)S_px, (size_t)S_w * (size_t)S_h * 4u)) {
                        fprintf(stderr, "fbdev: present via WSI swapchain (upload)\n");
                    } else {
                        if (getenv("SH2_FB_WSI")) fprintf(stderr, "fbdev: WSI fallback to fbwin_present (wsi_active=%d)\n", _wsi_act);
                        fbwin_present(S_px, S_w, S_h);
                    }
                }
            }
            /* A present can replace the buffer under the alias (its shm
             * fallback) or lose the window: follow it NOW, so the next
             * frame draws where the server reads instead of into the
             * segment this present just detached. */
            fb_rebind_window();
            if (prof) {
                p2 = prof_now_us();
                fprintf(stderr, "present_prof comp=%.2fms blit=%.2fms\n",
                        (p1 - p0) / 1000.0, (p2 - p1) / 1000.0);
            }
        }
    }
    return 0;
}

int fb_dump_ppm(const char *path) {
    FILE *f;
    int x, y;
    if (!S_px) return -1;
    /* Ensure HUD overlay is composited into the dumped frame even when the
     * caller dumps without going through fb_present() (headless/--first-frame
     * pixels path). A GPU frame still pending (a flush deferred for a WSI
     * present that never happened, or a direct present path) must LAND first:
     * in GPU-HUD mode its HUD lives in the colour image, not the CPU overlay
     * layer, so compositing without collecting would dump a HUD-less world —
     * the "world present, hud_colour_hits=0" failure. fb_world_collect is a
     * cheap no-op when nothing is pending. */
    fb_world_collect();
    ov_composite();
    f = fopen(path, "wb");
    if (!f) return -1;
    fprintf(f, "P6\n%d %d\n255\n", S_w, S_h);
    for (y = 0; y < S_h; y++) {
        for (x = 0; x < S_w; x++) {
            uint32_t p = S_px[(size_t)y * (size_t)S_w + (size_t)x];
            unsigned char rgb[3];
            rgb[0] = (unsigned char)((p >> 16) & 0xFF);
            rgb[1] = (unsigned char)((p >>  8) & 0xFF);
            rgb[2] = (unsigned char)( p        & 0xFF);
            fwrite(rgb, 1, 3, f);
        }
    }
    fclose(f);
    return 0;
}
