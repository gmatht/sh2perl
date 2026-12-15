/* fbdev.c — the fb0 framebuffer device for bash-O4 renders.
 *
 * Rasterizes MIMEcroft's batched cube payload with the game's OWN
 * projection (transcribed from www/examples/mimecroft-vertex.sh, the
 * bash-authored vertex shader):
 *
 *   p    = aPosition * uScale + uObjPos          (object -> world)
 *   d    = p - (uCamPos + (0, 0.5, 0))           (eye at the cell centre)
 *   rel  = (d.x·cos + d.z·sin, d.y, -d.x·sin + d.z·cos)
 *   w    = -rel.z
 *   clip = (rel.x·0.7 + shift·w, rel.y·0.45, w²/64, w)
 *   ndc  = clip.xy / clip.w
 *
 * 36 vertices (6 faces x 2 tris) with MIMEcroft's own aPosition corner
 * table and its per-face aShade. NO depth buffer: render_frame already
 * emits far-to-near, so payload order is draw order.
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
/* A device frame that has LANDED on the surface this frame wrote every pixel,
 * so the frame's opening clear is redundant: the read-back IS the frame. See
 * fb_present. Reset when the clear is recorded (the frame's start). */
static int S_landed = 0;
void fb_world_landed(void) { S_landed = 1; }
/* set when S_px IS the window's own image (fbwin_surface): it is not
 * malloc'd, so it must never be free()d */
static int S_px_alias = 0;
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
 *     r = r·90/100              CRT scanline  (fy % 6 == 0)   ← BEFORE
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
    /* A LAYER WITH NO TEXTURE IS NEUTRAL 128, NOT BLACK. On this side a
     * face whose slot has no texture is drawn flat (`if (blk)` below: the
     * tint, no texel), and the stage reaches the same pixel through
     * `tint * texel / 128` — so 128 is the texel that cancels, exactly as
     * the host's own default atlas does. Leaving these layers zeroed
     * turned every untextured block black on the GPU (slot 0 is the
     * commonest one in the payload) while the CPU drew it in its tint. */
    for (i = 0; i < L; i++) {
        unsigned char *d = atlas + (size_t)i * layer_bytes;
        size_t k;
        for (k = 0; k < (size_t)S * (size_t)S; k++) {
            d[k * 4u] = 128; d[k * 4u + 1u] = 128; d[k * 4u + 2u] = 128; d[k * 4u + 3u] = 255;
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
    fb_gpu_stage_atlas(atlas, L, S);
    free(atlas);
}

void fb_frag_flags(int crt_on, int corrupt_on) {
    damage_hooks_init();
    T_crt = (crt_on || T_force_crt) ? 1 : 0;
    T_corrupt = (corrupt_on || T_force_corrupt) ? 1 : 0;
}

void fb_frag_view(int w, int h) { T_vw = w; T_vh = h; }

/* THE CUBE'S PER-VERTEX TEXTURE COORDINATES, transcribed from the
 * game's own /dev/webgl/buffer/aUv write (www/bin/mimecroft.sh, line
 * 1444):
 *
 *   f32 0 0 1 0 1 1 0 1  0 0 1 0 1 1 0 1  0 0 1 0 1 1 0 1
 *       1 1 1 0 1 0  0 1 0 0 1 0 0 1 0  1 1 1 1 1 0 0 0 0 1
 *
 * 24 vertices x (u,v), row-major — 48 doubles, indexed as fuv[vi*2+k]
 * so it lines up with CUBE_P and CUBE_SHADE, which use the same vertex
 * numbering. This is the varying the fragment shader samples with, and
 * it is why the faces do NOT all span the same rectangle: the last two
 * vertices are (0,0) and (0,1), which is the floor/ceiling quad's own
 * orientation. Writing "every face is 0..1" instead — the obvious
 * guess, and what a first pass at this did — puts the same texture on
 * every face at the same scale, which looks plausible and is not what
 * the game draws.
 *
 * TRANSCRIBED, like CUBE_P and CUBE_SHADE, and for the same reason: a
 * hand-built version of a 48-number geometry table is a second source
 * of truth about the same cube, and this file already has one
 * transcription bug on record (see CUBE_P). */
static const double CUBE_UV[48] = {
  0, 0,  1, 0,  1, 1,  0, 1,   0, 0,  1, 0,  1, 1,  0, 1,
  0, 0,  1, 0,  1, 1,  0, 1,   0, 0,  1, 0,  1, 1,  0, 1,
  1, 1,  1, 0,  1, 0,  0, 1,   0, 1,  0, 0,  1, 0,  0, 1,
};

/* THE CRACK TEXTURE IS SLOT 9, not slot 0. The game binds it
 * explicitly: `echo "9" > /dev/webgl/uniform/1i/uCrack`
 * (www/bin/mimecroft.sh, setup_webgl), and slot 0 is the FIRST BLOCK
 * texture, so a device that assumed "the crack is texture 0" would
 * overlay the stone texture on itself: every damaged block would get
 * a faint copy of its own face pattern mixed in, which is invisible in
 * a still frame and obvious in a swing. The number is a binding, not
 * an index into a list this device owns. */
#define CRACK_TEX 9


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
 * (the original's own numbers: 450 against 1920x1080's 1500 corner).
 *
 * Reading S_w here instead would have made the check for the vignette
 * impossible to write: every 320x240 case is below the threshold, so a
 * device with the wrong threshold and one with the right threshold
 * answer identically on every pixel. */
static void frag_vignette(int px, int py, int vw, int vh,
                          int *r, int *g, int *b) {
    int hw = vw / 2, hh = vh / 2;
    int vx = px - hw, vy = py - hh;
    int edge, dim;
    if (vx < 0) vx = -vx;
    if (vy < 0) vy = -vy;
    edge = vx + vy;
    if (edge > 450) {
        dim = edge - 450;
        if (dim > 30) dim = 30;
        /* multiplicative, so dark pixels never hard-clip to black */
        *r -= *r * dim / 256;
        *g -= *g * dim / 256;
        *b -= *b * dim / 256;
    }
}

/* ONE PIXEL of the block's fragment program.
 *
 * `sh` is the face's shade (the aShade barycentric value, x1000) and
 * `tr/tg/tb` the record's r/g/b x255; the VERTEX stage's vcolor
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
    int r, g, b;
    frag_sample(blk, u, v, &tex_r, &tex_g, &tex_b, &tex_a);
    /* THE WHOLE OF vCOLOR, in one integer expression.
     *
     * The original's VERTEX shader multiplies aShade into vcolor before
     * the fragment runs (0..1), and the fragment bridge opens with
     * `int(vColor.rgb * 127.0)` — 0..127, NOT 0..255 (sh2glsl:
     * glsl_backend.rs; the bash painter's `*127/1000` is the same
     * scale). So the float `tint/255 * shade/1000 * 127`, truncated
     * once, is `tr*shade*127/255000` here. The 255 is only the DEVICE'S
     * tint quantization (draw_cube's `(int)(r*255+.5)`), not a second
     * 255-scale in the chain: keep the shader's 127 and the textured
     * pixels agree; drop it and every textured surface is 2.008x too
     * bright (measured against the bash painter, 2026-12-03). */
    tr = tr * shade * 127 / 255000;
    tg = tg * shade * 127 / 255000;
    tb = tb * shade * 127 / 255000;
    if (tr < 0) tr = 0;
    if (tr > 127) tr = 127;
    if (tg < 0) tg = 0;
    if (tg > 127) tg = 127;
    if (tb < 0) tb = 0;
    if (tb > 127) tb = 127;
    r = tr * tex_r / 128;
    g = tg * tex_g / 128;
    b = tb * tex_b / 128;
    if (T_crt) {
        if (py % 6 == 0) {
            r = r * 90 / 100;
            g = g * 90 / 100;
            b = b * 90 / 100;
        }
    }
    if (damage > 0 && crk && crk->used) {
        int cr, cg2, cb, ca, mix;
        frag_sample(crk, u, v, &cr, &cg2, &cb, &ca);
        mix = damage * ca / 4;
        if (mix > 127) mix = 127;
        r = r - (r - cr) * mix / 128;
        g = g - (g - cg2) * mix / 128;
        b = b - (b - cb) * mix / 128;
    }
    if (T_corrupt) {
        int hash = px * 7 + py * 13;
        if (hash % 97 == 0) {
            r = 255;
            g = g / 2;
            b = b / 2;
        }
    }
    if (T_crt) frag_vignette(px, py, vw, vh, &r, &g, &b);
    if (r < 0) r = 0;
    if (g < 0) g = 0;
    if (b < 0) b = 0;
    *outr = r; *outg = g; *outb = b;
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
    if (CRACK_TEX < T_n && T_tex[CRACK_TEX].used) crk = &T_tex[CRACK_TEX];
    /* The vignette centre is the CANVAS the caller is asking about, and
     * a caller that wants a different one (the settings menu's DISPLAY
     * row) says so with fb_frag_view. It defaults to the surface. */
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

static void ov_alloc(int w, int h) {
    size_t n;
    int y;
    if (O_have && O_w == w && O_h == h) return;
    free(O_ov);
    free(O_flash);
    free(O_rx0);
    free(O_rx1);
    n = (size_t)w * (size_t)h;
    O_ov    = (uint8_t *)calloc(n, 4);
    O_flash = (uint8_t *)calloc(n, 4);
    O_rx0   = (int *)malloc((size_t)h * sizeof *O_rx0);
    O_rx1   = (int *)malloc((size_t)h * sizeof *O_rx1);
    O_w = w;
    O_h = h;
    O_have = (O_ov && O_flash && O_rx0 && O_rx1);
    O_flash_dirty = 0;
    O_payload_dirty = 0;
    O_payload_live = 0;
    if (O_have) {
        for (y = 0; y < h; y++) { O_rx0[y] = w; O_rx1[y] = -1; }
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
    rad = deg * 3.14159265358979323846 / 180.0;
    ca = cos(rad);
    sa = sin(rad);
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
    for (y = miny; y <= maxy; y++) {
        for (x = minx; x <= maxx; x++) {
            double pxd = x + 0.5, pyd = y + 0.5;
            size_t o;
            if (!ov_covers(corners[0], corners[1], corners[2], corners[3], (int)pxd, (int)pyd)) continue;
            if (!ov_covers(corners[2], corners[3], corners[4], corners[5], (int)pxd, (int)pyd)) continue;
            if (!ov_covers(corners[4], corners[5], corners[6], corners[7], (int)pxd, (int)pyd)) continue;
            if (!ov_covers(corners[6], corners[7], corners[0], corners[1], (int)pxd, (int)pyd)) continue;
            o = ((size_t)y * S_w + x) * 4;
            if (a == 255) {
                layer[o] = (uint8_t)r; layer[o+1] = (uint8_t)g;
                layer[o+2] = (uint8_t)b; layer[o+3] = 255;
            } else {
                /* source-over, in integer, with the divide the compositing
                 * actually needs: out = src*a + dst*(255-a) over 255. */
                int ia = 255 - a;
                layer[o]   = (uint8_t)((r * a + layer[o]   * ia) / 255);
                layer[o+1] = (uint8_t)((g * a + layer[o+1] * ia) / 255);
                layer[o+2] = (uint8_t)((b * a + layer[o+2] * ia) / 255);
                layer[o+3] = (uint8_t)(a + layer[o+3] * ia / 255);
            }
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
    const Tex *t;
    int corners[8], x, y, minx, maxx, miny, maxy, i;
    if (texidx < 0 || texidx >= T_n || !T_tex[texidx].used) return;
    t = &T_tex[texidx];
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
    for (y = miny; y <= maxy; y++) {
        for (x = minx; x <= maxx; x++) {
            double pxd = x + 0.5, pyd = y + 0.5;
            size_t o;
            int tu, tv;
            if (!ov_covers(corners[0], corners[1], corners[2], corners[3], (int)pxd, (int)pyd)) continue;
            if (!ov_covers(corners[2], corners[3], corners[4], corners[5], (int)pxd, (int)pyd)) continue;
            if (!ov_covers(corners[4], corners[5], corners[6], corners[7], (int)pxd, (int)pyd)) continue;
            if (!ov_covers(corners[6], corners[7], corners[0], corners[1], (int)pxd, (int)pyd)) continue;
            tu = (x - corners[0]) * t->size / (corners[2] - corners[0] ? corners[2] - corners[0] : 1);
            tv = (y - corners[1]) * t->size / (corners[3] - corners[1] ? corners[3] - corners[1] : 1);
            if (tu < 0) tu = 0;
            if (tv < 0) tv = 0;
            if (tu >= t->size) tu = t->size - 1;
            if (tv >= t->size) tv = t->size - 1;
            o = ((size_t)y * S_w + x) * 4;
            {
                size_t to = ((size_t)tv * t->size + tu) * 4;
                int a = t->px[to+3];
                if (a == 0) continue;          /* transparent texel: draw nothing */
                if (a == 255) {
                    layer[o] = t->px[to]; layer[o+1] = t->px[to+1];
                    layer[o+2] = t->px[to+2]; layer[o+3] = 255;
                } else {
                    int ia = 255 - a;
                    layer[o]   = (uint8_t)((t->px[to]   * a + layer[o]   * ia) / 255);
                    layer[o+1] = (uint8_t)((t->px[to+1] * a + layer[o+1] * ia) / 255);
                    layer[o+2] = (uint8_t)((t->px[to+2] * a + layer[o+2] * ia) / 255);
                    layer[o+3] = (uint8_t)(a + layer[o+3] * ia / 255);
                }
            }
        }
    }
}

/* the window alias's lifetime (defined beside fb_hud_layer, used by the
 * clear/collect paths above it): wait for the server, then re-read the
 * buffer, because a present can replace it */
static void fb_rebind_window(void);
static void fb_wait_window(void);

static void ov_composite(void) {
    size_t i, n;
    int x, y;
    if (!O_have) return;
    n = (size_t)S_w * (size_t)S_h;
    /* Per-row dirty extents (see O_rx0): a row nobody wrote is skipped
     * entirely, so the composite costs the HUD's own pixels rather than
     * the surface. The payload API (fb_overlay) does not track extents,
     * so once it has been used the whole layer is scanned instead —
     * correctness first, and nothing in this game takes that path. */
    /* A persistent payload does not track extents (fb_overlay writes
     * whole rows), so once it has been used the whole layer is scanned
     * every present — correctness before the HUD's dirty-row saving. */
    {
    int full = O_payload_dirty || O_payload_live;
    for (y = 0; y < S_h; y++) {
        int xlo = full ? 0 : O_rx0[y];
        int xhi = full ? S_w - 1 : O_rx1[y];
        size_t row = (size_t)y * (size_t)S_w;
        for (x = xlo; x <= xhi; x++) {
            int a;
            i = row + (size_t)x;
            a = O_ov[i*4+3];
            if (a == 0) continue;
            if (a == 255) {
                S_px[i] = 0xFF000000u | ((uint32_t)O_ov[i*4] << 16)
                       | ((uint32_t)O_ov[i*4+1] << 8) | (uint32_t)O_ov[i*4+2];
            } else {
                uint32_t d = S_px[i] & 0x00FFFFFFu;
                int ia = 255 - a;
                int r = (O_ov[i*4]   * a + (int)((d >> 16) & 0xFF) * ia) / 255;
                int g = (O_ov[i*4+1] * a + (int)((d >>  8) & 0xFF) * ia) / 255;
                int b = (O_ov[i*4+2] * a + (int)( d        & 0xFF) * ia) / 255;
                S_px[i] = 0xFF000000u | ((uint32_t)r << 16) | ((uint32_t)g << 8) | (uint32_t)b;
            }
            /* CONSUME THE PIXEL: the next frame draws a fresh HUD, so the
             * layer must be empty afterwards. fb_hud_layer(1) clears the
             * EXTENTS of any leftover pixels, but the extents were already
             * reset here — leaving every old glyph pixel in O_ov, under
             * the next frame's digits (accumulated ghost digits). Zero the
             * pixel now so the layer is clean for the next frame. */
            O_ov[i*4] = 0; O_ov[i*4+1] = 0; O_ov[i*4+2] = 0; O_ov[i*4+3] = 0;
        }
        O_rx0[y] = S_w;
        O_rx1[y] = -1;
    }
    }
    O_payload_dirty = 0;
    /* the flash layer goes over the persistent one and is GONE after
     * this: the game writes it only while the muzzle is lit and simply
     * stops, so a stale flash would hang on a static scene. */
    if (!O_flash_dirty) return;
    for (i = 0; i < n; i++) {
        int a = O_flash[i*4+3];
        if (a == 0) continue;
        if (a == 255) {
            S_px[i] = 0xFF000000u | ((uint32_t)O_flash[i*4] << 16)
                   | ((uint32_t)O_flash[i*4+1] << 8) | (uint32_t)O_flash[i*4+2];
        } else {
            uint32_t d = S_px[i] & 0x00FFFFFFu;
            int ia = 255 - a;
            int r = (O_flash[i*4]   * a + (int)((d >> 16) & 0xFF) * ia) / 255;
            int g = (O_flash[i*4+1] * a + (int)((d >>  8) & 0xFF) * ia) / 255;
            int b = (O_flash[i*4+2] * a + (int)( d        & 0xFF) * ia) / 255;
            S_px[i] = 0xFF000000u | ((uint32_t)r << 16) | ((uint32_t)g << 8) | (uint32_t)b;
        }
        O_flash[i*4+3] = 0;
    }
    O_flash_dirty = 0;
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
                int corners[8];
                int a = (n >= 8) ? (int)(v[7] * 255.0 + 0.5) : 255;
                int r = (int)(v[4] * 255.0 + 0.5);
                int g = (int)(v[5] * 255.0 + 0.5);
                int b = (int)(v[6] * 255.0 + 0.5);
                ov_corners(v[0], v[1], v[2], v[3], 0.0, corners);
                ov_fill(layer, corners, r, g, b, a);
            }
        } else {
            fprintf(stderr, "fb_overlay: unknown record type '%c'"
                            " (expected a bare quad, R, E, I or T); skipped\n",
                    kind);
        }
        if (kind == 'R' && n >= 8) {
            int corners[8];
            int a = (n >= 9) ? (int)(v[8] * 255.0 + 0.5) : 255;
            int r = (int)(v[5] * 255.0 + 0.5);
            int g = (int)(v[6] * 255.0 + 0.5);
            int b = (int)(v[7] * 255.0 + 0.5);
            ov_corners(v[0], v[1], v[2], v[3], v[4], corners);
            ov_fill(layer, corners, r, g, b, a);
        } else if (kind == 'E' && n >= 4) {
            ov_erase_rect(layer, v[0], v[1], v[2], v[3]);
        } else if (kind == 'I' && n >= 5) {
            ov_image(layer, v[0], v[1], v[2], v[3], (int)v[4]);
        } else if (kind == 'T' && n >= 9) {
            /* a rotated, tinted, alpha'd TEXTURE: the radar's player
             * triangle, which the game draws from a glyph texture at
             * the player's own heading */
            int corners[8];
            int a = (int)(v[8] * 255.0 + 0.5);
            const Tex *t;
            int texidx = -1, i, minx, maxx, miny, maxy, x, y;
            for (i = 0; i < T_n; i++)
                if (T_tex[i].used) { texidx = i; break; }
            if (texidx < 0) goto next;
            t = &T_tex[texidx];
            ov_corners(v[0], v[1], v[2], v[2] * (double)S_h / (double)(S_w ? S_w : 1),
                       v[7], corners);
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
            for (y = miny; y <= maxy; y++) {
                for (x = minx; x <= maxx; x++) {
                    double pxd = x + 0.5, pyd = y + 0.5;
                    size_t o, to;
                    int tu, tv, ia, tr, tg, tb;
                    if (!ov_covers(corners[0], corners[1], corners[2], corners[3], (int)pxd, (int)pyd)) continue;
                    if (!ov_covers(corners[2], corners[3], corners[4], corners[5], (int)pxd, (int)pyd)) continue;
                    if (!ov_covers(corners[4], corners[5], corners[6], corners[7], (int)pxd, (int)pyd)) continue;
                    if (!ov_covers(corners[6], corners[7], corners[0], corners[1], (int)pxd, (int)pyd)) continue;
                    tu = (x - corners[0]) * t->size / (corners[2] - corners[0] ? corners[2] - corners[0] : 1);
                    tv = (y - corners[1]) * t->size / (corners[3] - corners[1] ? corners[3] - corners[1] : 1);
                    if (tu < 0) tu = 0;
                    if (tv < 0) tv = 0;
                    if (tu >= t->size) tu = t->size - 1;
                    if (tv >= t->size) tv = t->size - 1;
                    o = ((size_t)y * S_w + x) * 4;
                    to = ((size_t)tv * t->size + tu) * 4;
                    tr = t->px[to]   * (int)v[3] / 255;
                    tg = t->px[to+1] * (int)v[4] / 255;
                    tb = t->px[to+2] * (int)v[5] / 255;
                    ia = 255 - a;
                    layer[o]   = (uint8_t)((tr * a + layer[o]   * ia) / 255);
                    layer[o+1] = (uint8_t)((tg * a + layer[o+1] * ia) / 255);
                    layer[o+2] = (uint8_t)((tb * a + layer[o+2] * ia) / 255);
                    layer[o+3] = (uint8_t)(a + layer[o+3] * ia / 255);
                }
            }
        }
next:
        /* to the next LINE, so one bad record cannot desynchronise the
         * rest of a HUD frame into nonsense */
        while (*p && *p != '\n') p++;
        if (*p == '\n') p++;
        else return;
    }
}

void fb_overlay(const char *payload) { ov_apply(0, payload); }
void fb_overlay_flash(const char *payload) { ov_apply(1, payload); }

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

/* ── MIMEcroft's cube geometry ──────────────────────────────────────
 * Generated VERBATIM from MIMEcroft.sh's own buffer writes:
 *   /dev/webgl/buffer/aPosition  24 verts x (x,y,z), x1000
 *   /dev/webgl/buffer/aShade     24 verts x (r,g,b), x1000 (grey)
 *   /dev/webgl/buffer/cube       36 uint16 indices = 12 triangles
 * Transcribing these by hand is how the first version came out with 12
 * vertices and 12 triangles drawing an open wedge instead of a cube.
 *
 * SIGNED, and int16 not char: aPosition is +/-500, and a signed char
 * wraps +500 to -12, so every vertex lands on garbage. The C backend's
 * emit path uses %hhu for uint8_t — a coordinate must never travel in a
 * narrow type.
 *
 * aShade is 0..1000, NOT 0..1. Clamping a 0..1 range flattens every
 * face to solid white; the real span here is 500..1000 (the 0.5
 * bottom, 0.6/0.8 sides, 1.0 top). */
static const int16_t CUBE_P[72] = {
  -500, 500, 500, 500, 500, 500, 500, 500, -500,
  -500, 500, -500, -500, -500, 500, 500, -500, 500,
  500, -500, -500, -500, -500, -500, -500, 500, 500,
  500, 500, 500, 500, -500, 500, -500, -500, 500,
  -500, -500, -500, 500, -500, -500, 500, 500, -500,
  -500, 500, -500, 500, -500, 500, 500, 500, 500,
  500, 500, -500, 500, -500, -500, -500, -500, 500,
  -500, 500, 500, -500, 500, -500, -500, -500, -500,
};

static const int16_t CUBE_SHADE[24] = {
  1000, 1000, 1000, 1000, 500, 500, 500, 500, 600,
  600, 600, 600, 800, 800, 800, 800, 800, 800,
  800, 800, 600, 600, 600, 600,
};

static const uint8_t CUBE_I[36] = {
  0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7,
  8, 9, 10, 8, 10, 11, 12, 13, 14, 12, 14, 15,
  16, 17, 18, 16, 18, 19, 20, 21, 22, 20, 22, 23,
};

/* THE SIX FACE OUTWARD NORMALS, indexed by face number (face f is
 * CUBE_I[6f .. 6f+5], the two triangles of one face).
 *
 * Needed for back-face culling. A cube is CONVEX and CLOSED, so a face
 * whose outward normal points away from the eye is behind the cube's
 * own body and cannot be seen from anywhere outside it. Culling those
 * is exact, not an approximation, and it is the single largest cost
 * saving in the frame: 73% of a 252-cube payload (2221 of 3024
 * triangles) is back-facing at the player's cell, and each was being
 * rasterized over its full projected area only to be painted over.
 *
 * THE ORDER IS TOP, BOTTOM, +z, -z, +x, -x — the cube table's own, not
 * the +x/-x/+y/-y/+z/-z that reads more naturally, and the first table
 * written here WAS that guess. It cost 118 lit pixels across the
 * silhouette oracle's 112 cases, because a face culled as "facing away"
 * was in fact a visible one. A hand-written table of face properties is
 * a second transcription of the same geometry, and this file already
 * has one transcription bug on record (see CUBE_P).
 *
 * So this one is generated: the derivation is the three lines below,
 * and tools/fbdev-faces.py re-derives it from CUBE_P/CUBE_I and diffs
 * the result against this array. Regenerate rather than edit. */
static const int8_t FACE_N[6][3] = {
    { 0,  1,  0},   /* top    */
    { 0, -1,  0},   /* bottom */
    { 0,  0,  1},   /* +z     */
    { 0,  0, -1},   /* -z     */
    { 1,  0,  0},   /* +x     */
    {-1,  0,  0},   /* -x     */
};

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

int fb_open(int w, int h) {
    const char *dev = getenv("FB0_DEV");
    if (w <= 0) w = 320;
    if (h <= 0) h = 240;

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
        for (i = 0; i < n; i++) S_zb[i] = 0.0f;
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
static void tri_shaded(double x0, double y0, double s0, double u0, double v0,
                       double x1, double y1, double s1, double u1, double v1,
                       double x2, double y2, double s2, double u2, double v2,
                       double i0, double i1, double i2,
                       uint32_t rgb, int damage, int face) {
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
    const Tex *blk = 0, *crk = 0;
    if (FB_TEX_ACTIVE) {
        int t = FB_TEX_IDX;
        if (t >= 0 && t < T_n && T_tex[t].used) blk = &T_tex[t];
        if (CRACK_TEX < T_n && T_tex[CRACK_TEX].used) crk = &T_tex[CRACK_TEX];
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
            if (!tri_covers(x0, y0, x1, y1, px, py)) continue;
            if (!tri_covers(x1, y1, x2, y2, px, py)) continue;
            if (!tri_covers(x2, y2, x0, y0, px, py)) continue;
            w0 = ((x1 - px) * (y2 - py) - (y1 - py) * (x2 - px)) / area;
            w1 = ((x2 - px) * (y0 - py) - (y2 - py) * (x0 - px)) / area;
            w2 = 1.0 - w0 - w1;
            /* DEPTH, the device's rule. 1/w is the one attribute that is
             * LINEAR in screen space over a planar triangle, so mixing it
             * with the same barycentrics the shade uses gives the depth of
             * the surface under this pixel. Larger 1/w is nearer; STRICT,
             * so a fragment at exactly the stored depth loses and the one
             * drawn first survives — VK_COMPARE_OP_LESS's tie-break. */
            if (S_zb) {
                size_t zi = (size_t)y * (size_t)S_w + (size_t)x;
                float iw = (float)(w0 * i0 + w1 * i1 + w2 * i2);
                if (iw <= S_zb[zi]) continue;
                /* depthMask 0 for the background planes — see FB_ZWRITE.
                 * The fragment still TESTS (so a bg plane drawn after a
                 * cube loses), it just leaves the buffer alone, which is
                 * what lets the bottom face paint over the top. */
                if (FB_ZWRITE) S_zb[zi] = iw;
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
                           (int)cr, (int)cg, (int)cb,
                           (int)(sh * 1000.0 + 0.5),
                           damage, x, y, iu, iv,
                           S_w, S_h,
                           &fr, &fg, &fb);
                if (fr > 255) fr = 255;
                if (fg > 255) fg = 255;
                if (fb > 255) fb = 255;
                put_px(x, y, ((uint32_t)fr << 16) | ((uint32_t)fg << 8) | (uint32_t)fb);
                continue;
            }
            r = (int)(cr * sh + 0.5); if (r > 255) r = 255;
            g = (int)(cg * sh + 0.5); if (g > 255) g = 255;
            b = (int)(cb * sh + 0.5); if (b > 255) b = 255;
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
#define W_NEAR 0.01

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
    ndcx = v->x * 0.7 + C_shift * w;
    ndcy = v->y * 0.45;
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

/* Draw one cube record: centre (ox,oy,oz), scale ×1000, colour 0..1. */
static void draw_cube(double ox, double oy, double oz,
                      double sx, double sy, double sz,
                      double r, double g, double b,
                      int texidx, int damage) {
    int i;
    int wide_box, thin_box;
    uint32_t rgb;
    damage = fb_effective_damage(damage);   /* SH2_FB_DAMAGE=crack=N */
    int cr = (int)(r * 255.0 + 0.5);
    int cg = (int)(g * 255.0 + 0.5);
    int cb = (int)(b * 255.0 + 0.5);
    if (cr < 0) cr = 0;
    if (cr > 255) cr = 255;
    if (cg < 0) cg = 0;
    if (cg > 255) cg = 255;
    if (cb < 0) cb = 0;
    if (cb > 255) cb = 255;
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
    thin_box = (!wide_box && sy < 100.0);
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
        for (i = 1; i < 12; i++) {              /* descending depth */
            int t = order[i];
            double td = depth[t];
            for (a = i - 1; a >= 0 && depth[order[a]] < td; a--)
                order[a + 1] = order[a];
            order[a + 1] = t;
        }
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
                if (!front && !wide_box) continue;
            }

            for (k = 0; k < 3; k++) {
                int vi = CUBE_I[fi*3+k];
                int vj = CUBE_I[fi*3+(k + 1) % 3];
                Vtx a, b2, iv;
                double s0 = CUBE_SHADE[vi] / 1000.0;
                double s1 = CUBE_SHADE[vj] / 1000.0;
                /* the face's two uv corners: world xz for a wide box,
                 * the cube's own 0..1 uv otherwise */
                double uu0 = wide_uv ? CUBE_P[vi*3+0] * sx / 1000000.0 + ox
                                     : fuv[vi*2+0];
                double vv0 = wide_uv ? CUBE_P[vi*3+2] * sz / 1000000.0 + oz
                                     : fuv[vi*2+1];
                double uu1 = wide_uv ? CUBE_P[vj*3+0] * sx / 1000000.0 + ox
                                     : fuv[vj*2+0];
                double vv1 = wide_uv ? CUBE_P[vj*3+2] * sz / 1000000.0 + oz
                                     : fuv[vj*2+1];
                to_view(CUBE_P[vi*3+0], CUBE_P[vi*3+1], CUBE_P[vi*3+2],
                        ox, oy, oz, sx, sy, sz, &a);
                to_view(CUBE_P[vj*3+0], CUBE_P[vj*3+1], CUBE_P[vj*3+2],
                        ox, oy, oz, sx, sy, sz, &b2);
                if (a.w > W_NEAR && np < 8) {
                    project(&a, &px[np], &py[np]);
                    sh[np] = s0;
                    pu[np] = uu0;
                    pv[np] = vv0;
                    pi[np] = 1.0 / a.w;
                    np++;
                }
                if ((a.w > W_NEAR) != (b2.w > W_NEAR) && np < 8) {
                    double u = (W_NEAR - a.w) / (b2.w - a.w);
                    lerp_v(&a, &b2, u, &iv);
                    project(&iv, &px[np], &py[np]);
                    sh[np] = s0 + (s1 - s0) * u;
                    pu[np] = uu0 + (uu1 - uu0) * u;
                    pv[np] = vv0 + (vv1 - vv0) * u;
                    /* the crossing point is on the face, so its depth is
                     * 1/(the lerped w), not the lerp of the 1/w's */
                    pi[np] = 1.0 / iv.w;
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
                           rgb, damage, fi / 2);
        }
    }
}

void fb_blocks(const char *payload) {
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

void fb_world(const char *payload) {
    if (!payload || !S_px) return;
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
        if (fb_gpu_blocks_ready(S_w, S_h)) {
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
                 * execution. fb_world_collect() (or fb_present) completes it. */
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
    if (!fb_gpu_replaying() && fb_gpu_blocks_ready(S_w, S_h)) {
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
        uint8_t *row = O_ov + (size_t)y * (size_t)S_w * 4u;
        for (k = 0; k < n; k++) {
            uint8_t *p = row + (size_t)(x0 + k) * 4u;
            p[0] = (uint8_t)r; p[1] = (uint8_t)g; p[2] = (uint8_t)b; p[3] = 255;
        }
        if (x0 < O_rx0[y]) O_rx0[y] = x0;
        if (x0 + n - 1 > O_rx1[y]) O_rx1[y] = x0 + n - 1;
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
    if (!fb_gpu_blocks_ready(S_w, S_h)) return 0;  /* opens the device once */
    if (!fb_gpu_tris_ready(S_w, S_h)) return 0;
    return 1;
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
                    tr = sh * ur / 1000; tr = tr * 127 / 1000; if (tr < 0) tr = 0;
                    tg = sh * ug / 1000; tg = tg * 127 / 1000; if (tg < 0) tg = 0;
                    tb = sh * ub / 1000; tb = tb * 127 / 1000; if (tb < 0) tb = 0;
                    r = tr * txr / 128;
                    g = tg * txg / 128;
                    b = tb * txb / 128;
                    if (T_crt && (y % 6) == 0) {
                        r = r * 90 / 100; g = g * 90 / 100; b = b * 90 / 100;
                    }
                    if (dam > 0 && CRACK_TEX < T_n) {
                        const Tex *ck = &T_tex[CRACK_TEX];
                        if (ck->used && ck->size > 0) {
                            int cr, cg, cb, ca;
                            long long mix;
                            tris_sample(ck, uu, vv, &cr, &cg, &cb, &ca);
                            mix = (long long)dam * ca / 4;
                            if (mix > 127) mix = 127;
                            r = r - (r - cr) * mix / 128;
                            g = g - (g - cg) * mix / 128;
                            b = b - (b - cb) * mix / 128;
                        }
                    }
                    if (T_corrupt) {
                        long long h = (long long)x * 7 + (long long)y * 13;
                        if (h % 97 == 0) { r = 255; g = g / 2; b = b / 2; }
                    }
                    if (T_crt) {
                        long long vx = (long long)x - T_vw / 2;
                        long long vy = (long long)y - T_vh / 2;
                        long long edge, dim;
                        if (vx < 0) vx = -vx;
                        if (vy < 0) vy = -vy;
                        edge = vx + vy;
                        if (edge > 450) {
                            dim = edge - 450;
                            if (dim > 30) dim = 30;
                            r = r - r * dim / 256;
                            g = g - g * dim / 256;
                            b = b - b * dim / 256;
                        }
                    }
                    if (r < 0) r = 0;
                    if (g < 0) g = 0;
                    if (b < 0) b = 0;
                } else {
                    /* the flat path: the tint at 255/128 and NOTHING else
                     * (rb_tri's flat branch does not call rb_frag). */
                    long long vr, vg, vb;
                    vr = sh * ur / 1000; vr = vr * 127 / 1000; if (vr < 0) vr = 0;
                    vg = sh * ug / 1000; vg = vg * 127 / 1000; if (vg < 0) vg = 0;
                    vb = sh * ub / 1000; vb = vb * 127 / 1000; if (vb < 0) vb = 0;
                    r = vr * 255 / 128;
                    g = vg * 255 / 128;
                    b = vb * 255 / 128;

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
    /* Device first. Same payload, same fragment rules, executed by the real
     * rasterizer; the FIRST frame is compared byte for byte against the CPU
     * fill below, and any mismatch (here or later) retires the device path
     * for the rest of the run instead of serving pixels nobody checked. */
    if (tris_gpu_ready()) {
        int words = 0;
        unsigned int *store = tris_tex_store_build(&words);
        if (store && fb_gpu_upload_texstore(store, words)) {
            int dbg = getenv("SH2_FB_GPU_LOG") != NULL || getenv("FB_TRIS_DEBUG") != NULL;
            int flags = (T_crt ? 1 : 0) | (T_corrupt ? 2 : 0);
            if (!S_tris_verified) {
                size_t nbytes = (size_t)S_w * (size_t)S_h * 4u;
                if (!S_tris_vfy) S_tris_vfy = (unsigned char *)malloc(nbytes);
                if (S_tris_vfy &&
                    fb_gpu_draw_tris(payload, S_w, S_h, flags, T_vw, T_vh, CRACK_TEX,
                                     S_clear_argb, S_tris_vfy)) {
                    /* this frame's REFERENCE */
                    tris_fill(payload, 0, S_h - 1);
                    if (memcmp(S_tris_vfy, S_px, nbytes) == 0) {
                        S_tris_verified = 1;
                        S_tris_gpu_frames++;
                        if (dbg)
                            fprintf(stderr, "fb_tris: GPU frame verified against the CPU fill "
                                            "(%dx%d, %lu bytes identical)\n",
                                    S_w, S_h, (unsigned long)nbytes);
                        return 0;
                    }
                    if (dbg) {
                        size_t k, diff = 0;
                        for (k = 0; k < nbytes; k++)
                            if (S_tris_vfy[k] != ((unsigned char *)S_px)[k]) diff++;
                        fprintf(stderr, "fb_tris: GPU frame differs from the CPU fill "
                                        "(%lu of %lu bytes) -> CPU fill kept, device path off\n",
                                (unsigned long)diff, (unsigned long)nbytes);
                    }
                }
            } else if (fb_gpu_draw_tris(payload, S_w, S_h, flags, T_vw, T_vh, CRACK_TEX,
                                        S_clear_argb, (unsigned char *)S_px)) {
                S_tris_gpu_frames++;
                return 0;
            }
        }
        S_tris_gpu = 0;
        if (getenv("SH2_FB_GPU_LOG") || getenv("FB_TRIS_DEBUG")) {
            fprintf(stderr, "fb_tris: device path OFF -> CPU fill (%s)\n",
                    fb_gpu_reason()[0] ? fb_gpu_reason() : "no tris device path");
        }
    }
    nb = tris_band_count();
    /* one band per 8 rows at least — a thread that gets nothing but
     * triangle scans costs more than it saves */
    if (nb > S_h / 8) nb = S_h / 8;
    if (nb < 1) nb = 1;
    if (nb == 1) return tris_fill(payload, 0, S_h - 1);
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
    if (on) S_hin = 0;
    S_hrec = on ? 1 : 0;
    if (!on && getenv("FB_PROF"))
        fprintf(stderr, "hud_cache items=%d\n", S_hin);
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
        fprintf(stderr, "hud_replay n=%d t=%.2fms\n", n,
                (t1.tv_sec - t0.tv_sec) * 1e3 + (t1.tv_nsec - t0.tv_nsec) / 1e6);
    }
    return n;
}

void fb_blend_px(int x, int y, int r, int g, int b, int a) {
    uint32_t dst, out;
    int ia, dr, dg, db;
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
        uint8_t *p = O_ov + ((size_t)y * (size_t)S_w + (size_t)x) * 4u;
        int la = (int)p[3];
        int lia = 255 - a;
        p[0] = (uint8_t)((r * a + (int)p[0] * lia) / 255);
        p[1] = (uint8_t)((g * a + (int)p[1] * lia) / 255);
        p[2] = (uint8_t)((b * a + (int)p[2] * lia) / 255);
        p[3] = (uint8_t)(a + la * lia / 255);
        if (x < O_rx0[y]) O_rx0[y] = x;
        if (x > O_rx1[y]) O_rx1[y] = x;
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
            a = cov * 255 / 1000000;
            if (a > 0) fb_blend_px(x, y, r, g, b, a);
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

void fb_set_camera_milli(long long x, long long y, long long z,
                         long long yaw_milli, long long shift) {
    fb_set_camera((double)x / 1000000.0, (double)y / 1000000.0,
                  (double)z / 1000000.0, (double)yaw_milli / 1000.0,
                  (double)shift / 1000000.0);
}

int fb_window_open(void) {
    /* LAZY, AND THE SIZE IS THE SURFACE'S OWN. A real /dev/fb0 is the
     * display already, so there is nothing to open and nothing to
     * report. */
    if (S_fb_map) return 1;
    if (!S_px) return 0;
    return fbwin_open(S_w, S_h);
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
    if (S_fb_map || !S_px) return;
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
    int y;
    if (!on) { O_hud = 0; return 0; }
    /* A REAL DEVICE ADOPTS THE SURFACE: its HUD must reach the mapped
     * device, and a layer composites only into the RAM mirror that nothing
     * syncs after the fact (fb_sync_device runs at read-back time, before
     * this layer is composited). Refusing here is what makes the caller
     * collect the world FIRST and draw the HUD straight onto the surface —
     * the same rule the pixels path has always followed. */
    if (S_fb_map) { O_hud = 0; return 0; }
    ov_alloc(S_w, S_h);
    if (!O_have) { O_hud = 0; return 0; }
    /* A CLEAN LAYER EVERY FRAME, deliberately: the HUD is drawn in full
     * each presented frame anyway, so erasing the previous one is the only
     * way a moving label or a shrinking bar cannot leave its old pixels
     * behind. It is also the flag's whole purpose — the draw lands here
     * BEFORE the world read-back (which is where the frame time is spent
     * waiting), so the HUD costs the frame's slack rather than its
     * critical path, and fb_present composes the two. */
    /* ...but only the pixels the previous frame actually wrote. A full
     * 8.3MB memset at 1920x1080 measured 3ms/frame (hudb) and most of it
     * erased bytes that were already zero: the extent list IS the set of
     * dirty pixels, so clearing those spans is the same layer for a
     * fraction of the traffic. A row nobody drew on has O_rx1 < O_rx0 and
     * is skipped. O_payload_dirty means fb_overlay filled whole rows
     * without recording extents, and only that rare path still clears the
     * whole layer. */
    {
        static int span_clear = -1;
        if (span_clear < 0) {
            const char *e = getenv("SH2_FB_HUD_FULLCLEAR");
            span_clear = (e && *e && *e != '0') ? 0 : 1;
        }
        if (!span_clear) O_payload_dirty = 1;
    }
    if (O_payload_dirty) {
        memset(O_ov, 0, (size_t)S_w * (size_t)S_h * 4u);
        for (y = 0; y < S_h; y++) { O_rx0[y] = S_w; O_rx1[y] = -1; }
    } else {
        for (y = 0; y < S_h; y++) {
            int x0 = O_rx0[y], x1 = O_rx1[y];
            if (x1 >= x0)
                memset(O_ov + ((size_t)y * (size_t)S_w + (size_t)x0) * 4u, 0,
                       (size_t)(x1 - x0 + 1) * 4u);
            O_rx0[y] = S_w;
            O_rx1[y] = -1;
        }
    }
    O_payload_dirty = 0;
    O_hud = 1;
    return 1;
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
     * here — before the HUD composites over it. */
    /* THE FRAME WRITES THE SEGMENT NOW, not the present (see
     * fb_wait_window): wait for the server to finish with it first, and
     * re-read the alias, which fbwin may have replaced at the last
     * present. A real /dev/fb0 mapping is left alone: there the RAM
     * mirror is what the device is synced from. */
    fb_wait_window();
    if (!fb_gpu_frame_pending() && S_clear_deferred && !S_landed) {
        S_clear_deferred = 0;
        fb_clear(0xFF000000u);
    }
    /* Collect any async GPU world frame before compositing HUD/presenting. */
    fb_world_collect();
    if (S_px) {
        /* THE OVERLAY IS COMPOSITED HERE, and here rather than at the
         * end of every draw call because it is a SEPARATE surface: the
         * world is drawn first, into the RAM buffer, and the HUD goes
         * over it once per presented frame. Compositing per draw call
         * would put the HUD under the next cube, which is behind it in
         * depth and in the payload's order. */
        {
            /* FB_PROF: the two halves of a present. `comp` is the HUD
             * overlay blend over 720p, `blit` is the window transfer. */
            int prof = getenv("FB_PROF") != NULL;
            double p0 = prof ? prof_now_us() : 0.0, p1 = 0.0, p2 = 0.0;
            damage_hooks_init();
            if (T_force_flash) {
                /* SH2_FB_DAMAGE=flash: one fixed rect per present, so the
                 * flash composite is exercised at a known state instead
                 * of only when the game happens to fire it. */
                ov_apply(1, "8 8 64 48 255 255 255 64");
            }
            ov_composite();
            if (prof) p1 = prof_now_us();
            fbwin_present(S_px, S_w, S_h);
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
