/* fbdev.h — the fb0 framebuffer device for bash-O4 renders.
 *
 * A native (no WebGL) sink for a shell script's draw calls. The render
 * path in MIMEcroft.sh builds a batched "x y z sx sy sz r g b tx dam"
 * payload per frame and hands it to the device; here that payload is
 * rasterized with MIMEcroft's own projection into a linear pixel buffer
 * that is either mmap'd from a real /dev/fb0 or kept in RAM and shown
 * in an X11 window (fbwin.h) — and, headless, dumped as a PPM.
 *
 * THREE SURFACES, IN ORDER OF PREFERENCE, and the order is the point:
 *   1. a real /dev/fb0, mmapped. Every draw lands on the display.
 *   2. an X11 window (fbwin.{h,c}) — the VIRTUAL FRAMEBUFFER, and what
 *      a box with a display and no framebuffer gets. fb_present blits
 *      to it every frame, so a game loop is a game loop on screen.
 *   3. RAM only, for a box with neither. fb_dump_ppm is the last
 *      resort, and it is per frame by default in MIMEcroft_fb.sh
 *      because a file nobody opens is not a picture.
 *
 * libX11 is dlopen'd, not linked, so a program that names an fb_*
 * primitive builds on a box with no X11 headers at all — which is
 * every framebuffer box, every container and every CI runner. The
 * window costs one dlopen probe when there is no display and nothing
 * at all on a box that never gets as far as asking.
 *
 * Painter's algorithm, no depth buffer: the caller emits far-to-near,
 * so payload order IS draw order (this is what render_frame already
 * does — see www/bin/MIMEcroft.sh's cell walk).
 */
#ifndef FBDEV_H
#define FBDEV_H

#include <stdint.h>
#include <stddef.h>

/* THE WORLD-XZ TILING RULE — this line is its ONLY definition.
 *
 * A box is WIDE iff its x extent in MILLI world units is STRICTLY greater
 * than FB_WIDE_X (at the threshold it is narrow). A wide box (a floor or
 * ceiling plane) tiles its texture once per WORLD unit in x/z instead of
 * stretching the 0..1 cube UV across the whole face; `frag_sample`'s fract()
 * then gives one repeat per unit. A narrow block keeps the cube UV.
 *
 * The two other consumers DERIVE from this file; neither carries the number:
 *   - the blocks VERTEX stage: bash-o4/src/fb_frag.rs parses `FB_WIDE_X` out
 *     of this header (it is embedded at compile time) and emits the GLSL
 *     constant from it — no numeric constant in Rust;
 *   - the bash painter (src/sh/rb-raster.sh, and the copy inlined into
 *     MIMEcroft_fb.sh): tools/gen_cube_tables.py generates `FB_WIDE_SX` and
 *     the `rbc_is_wide` predicate from this header into
 *     src/sh/cube_tables.sh, which the painter sources.
 * The predicate used by draw_cube is fb_wide_box() below.
 * Changing the rule = editing this line; tools/fb_wide_pin.sh fails the
 * build if any consumer disagrees with it over a size matrix that brackets
 * the boundary. */
#define FB_WIDE_X 1100.0

/* `sx` (milli world units) is a wide box — the predicate draw_cube uses, so
 * the boundary can be asserted (tools/fbdev-test.c) instead of only being
 * implied by which texels a texture happens to show. */
int fb_wide_box(double sx_milli);

/* Surface lifecycle. fb_open picks the backend:
 *   FB_BACKEND_AUTO (0) -> /dev/fb0 if present and mmap-able, else RAM
 *   FB_BACKEND_FB0  (1) -> /dev/fb0, fail loudly if absent
 *   FB_BACKEND_RAM  (2) -> RAM + PPM dump
 * An explicit $FB0_DEV overrides the device path. */
int  fb_open(int w, int h);
int  fb_w(void);
int  fb_h(void);
void fb_clear(uint32_t argb);

/* Camera uniforms: fb_set_camera x y z yaw shift.
 * x/y/z and yaw are world units; the device converts yaw to the
 * cos/sin pair internally. shift is the right-shift already in world
 * units (MIMEcroft's cam_shift, normally 0). */
void fb_set_camera(double x, double y, double z, double yaw, double shift);

/* The camera as the DEVICE currently has it (the cos/sin pair, not the
 * yaw it was given). The GPU host takes the same uniforms the CPU
 * rasterizer uses, so the two paths project identically — reading them
 * back is what keeps a second transcription of `yaw*pi/180` out of the
 * GPU path. */
void fb_camera(double *x, double *y, double *z,
               double *cos_yaw, double *sin_yaw, double *shift);

/* The fragment program's switches and canvas, as set by fb_frag_flags /
 * fb_frag_view. `0` for w/h means "the surface", which is what the CPU
 * stage uses when nobody has resized. */
void fb_frag_state(int *crt_on, int *corrupt_on, int *view_w, int *view_h);

/* DETERMINISTIC DAMAGE HOOKS — `SH2_FB_DAMAGE=crt,corrupt,crack=N,flash`
 * pins the damage inputs that otherwise come from the program's own state
 * (the game raises a block's crack level as it mines, fires the flash when
 * it swings), so a GPU frame can be compared against a CPU frame at the
 * SAME damage state instead of only at the base scene. `fb_damage_state`
 * reports what was forced (a pointer may be NULL) and returns nonzero when
 * any hook is active; the words are described where they are parsed, at
 * `damage_hooks_init` in fbdev.c. */
int fb_damage_state(int *crt_on, int *corrupt_on, int *crack_level, int *flash_on);

/* The level a record must be DRAWN at after those hooks: the forced crack
 * level when one is set, else the record's own. Every renderer of the same
 * payload asks here — the painter per record (draw_cube) and the device by
 * rewriting its copy of the payload (fb_gpu.c) — so the hook cannot reach
 * one of them and miss the other. */
int fb_effective_damage(int record_damage);

/* The live surface, for a GPU readback's comparison against the frame
 * the CPU would have produced. Read-only; `w`/`h` may be NULL. */
const uint32_t *fb_surface(int *w, int *h);
/* the same surface, writable: the GPU readback lands in it directly */
uint32_t *fb_surface_rw(int *w, int *h);
/* push the surface to an open device mapping in one pass; 1 = pushed */
int fb_sync_device(void);
/* one antialiased glyph cell (milli-pixel rect), blended in one call */
void fb_cell_fill(int x0, int y0, int x1, int y1, int r, int g, int b);
/* the static HUD layer as a recorded op list: capture once, replay a frame */
void fb_hud_capture(int on);
int fb_hud_replay(void);

/* Store one 0xAARRGGBB pixel into the surface AND (when a device is
 * open) the real fb mapping — the same store the CPU rasterizer makes.
 * Used by the GPU path to land a read-back frame; the alpha is forced
 * opaque exactly as `put_px` does, so a GPU frame and a CPU frame are
 * comparable byte for byte. */
void fb_store_px(int x, int y, uint32_t argb);

/* A whole frame WRITTEN TO THE DEVICE NODE: `printf ... > /dev/fb0`.
 * The payload's bytes are the frame — row-major, four per pixel in the
 * node's little-endian 0xAARRGGBB layout (B, G, R, X on the wire) —
 * because that is what a linear framebuffer IS: a pixel array, not a
 * directory of verbs. A short payload paints the top-left rows and
 * leaves the rest of the surface untouched; a long one is truncated.
 * The frame is presented here (a real fb0 scans out continuously; this
 * device only blits on present).
 *
 * `fb_frame_b` is the same write after the `printf '%b'` the shell
 * would have performed: backslash escapes (\0NNN, \xHH, \n, …, \c)
 * are decoded first, which is the only way a bash string can carry the
 * bytes of a frame. `fb_frame_decode` is that grammar on its own (no
 * surface, no present), so the decoder can be diffed against real bash
 * without asserting anything about pixels.
 *
 * THE READ SIDE of the same node, and the two shapes a redirection has:
 *   cat /dev/fb0 > F      → fb_capture(F): raw pixels, the write layout
 *   geom=$(cat /dev/fb0)  → fb_geom(): "W H BPP" (a variable cannot hold
 *                           the bytes, so a capture asks what the node IS)
 * fb_capture is the exact inverse of fb_frame, so a capture written back
 * reproduces the frame. */
void fb_frame(const char *bytes);
void fb_frame_b(const char *escaped);
size_t fb_frame_decode(const char *escaped, unsigned char *out, size_t cap);
int fb_capture(const char *path);
const char *fb_geom(void);

/* Batched cubes: one "x y z sx sy sz r g b tx dam" record per line of
 * `payload`. Records are drawn in order (painter's algorithm).
 * r/g/b are 0..1; tx is the block-type (texture slot) and dam the
 * damage (the block shader's crack mix). */
void fb_blocks(const char *payload);

/* ── the 2D HUD without row strings ──────────────────────────────────
 *
 * A program that draws its world as one `fb_blocks` payload still has a
 * HUD, and a HUD is 2D: fills, quads, glyph cells. The pixel-string
 * renderer builds those by splicing hex runs into full-width row strings
 * — 7.4 MB of text per 1280x720 frame, which is most of a frame's cost
 * and has nothing to do with the picture. These two calls are the same
 * operation without the text: one clipped run, and one source-over
 * pixel with the SAME integer formula the row blender used
 * ((src*a + dst*(255-a))/255), so the composite is unchanged.
 *
 * They draw into the surface `fb_blocks` draws into, which is what makes
 * the order "world payload first, HUD spans after" correct.
 */
void fb_span(int y, int x0, int n, int r, int g, int b);

/* fb_tris: the bash rasterizer as ONE device primitive. Each payload line
 * is a clipped, winding-normalised triangle plus its face's fixed-point
 * inputs (x y s u v w x3, signed area, clipped inclusive pixel box, tint,
 * texture slot, damage) — rb_tri's and rb_frag's own arithmetic, in 64-bit
 * integers over the device surface. Returns 0 when every line drew, -1 on
 * a malformed line. The per-pixel rules are the bash program's; only the
 * loop moved (see the transcription note in fbdev.c). */
int  fb_tris(const char *payload);
/* Build and upload the shell texstore for the GPU tris shader.
 * Called by fb_tris and by the split _sh_gpu_tris path so binding 2
 * always points at the current texture data before sampling. */
int  fb_tris_ensure_texstore(void);

/* Draw one frame's world payload and flush it NOW: the GPU path when
 * SH2_FB_GPU=1 and the host is usable, the CPU rasterizer otherwise.
 * Distinct from `fb_blocks` (always CPU) because a caller that draws its
 * HUD after the world needs the world landed before those 2D spans, and
 * because the compiler's own draw-site split defers to present time. */
void fb_world(const char *payload);
/* Collect a world frame submitted by fb_world when async GPU overlap is
 * active. No-op when no frame is pending. Call before HUD draws/present. */
void fb_world_collect(void);

/* Binary/typed block record path (hot-path world build without per-cell
 * string formatting/concatenation). Fixed-width record fields:
 * ox,oy,oz,sx,sy,sz,r,g,b,tex,dam (same 11-field shape as fb_blocks text).
 * The string fb_world()/fb_blocks() path remains supported (compat). */
void fb_world_bin_clear(void);
void fb_world_bin_append(double ox, double oy, double oz,
                         double sx, double sy, double sz,
                         double r, double g, double b,
                         int tex, int dam);
/* Submit accumulated binary records as the world frame and clear buffer.
 * Equivalent to fb_world(<text of same records>) but the caller appends
 * typed records instead of building a string. */
void fb_world_bin_flush(void);
/* Snapshot/restore for the "reuse unchanged world" optimization. */
void fb_world_bin_save(void);
void fb_world_bin_flush_saved(void);
/* Binary/typed tris record path (hot path). 28 int64 fields per record,
 * matching fb_tris() payload lines. */
void fb_tris_bin_clear(void);
void fb_tris_bin_append(long long v0, long long v1, long long v2, long long v3,
                        long long v4, long long v5, long long v6, long long v7,
                        long long v8, long long v9, long long v10, long long v11,
                        long long v12, long long v13, long long v14, long long v15,
                        long long v16, long long v17, long long v18, long long v19,
                        long long v20, long long v21, long long v22, long long v23,
                        long long v24, long long v25, long long v26, long long v27);
void fb_tris_bin_flush(void);
void fb_tris_bin_save(void);
void fb_tris_bin_flush_saved(void);
/* THE PRECEDENCE BOUNDARY, as one named step: whoever wrote last owns the
 * surface. A written frame (fb_frame/fb_frame_b, including a lifted
 * `printf '%b' > /dev/fb0`) is the newest statement about the surface, so
 * any outstanding world work must land BEFORE its bytes are painted:
 * `_sh_gpu_flush()` closes draws RECORDED into the open frame, then
 * `fb_world_collect()` lands a frame that was already SUBMITTED. Doing it
 * the other way round lets the read-back write every pixel last and erase
 * the written frame (the bug this step exists to prevent).
 *
 * Returns 1 when it resolved outstanding world work, 0 when the surface was
 * already clean. When it resolves, it REPORTS on stderr:
 *
 *   fb_precedence: resolved outstanding world work before the written frame
 *                  (recorded=<0|1> submitted=<0|1> readback=<0|1>)
 *
 * `readback=1` means the GPU really landed the frame; 0 means a CPU replay
 * stood in (refusal/parity mismatch), which is still resolved - the world
 * is on the surface, just not by the device. fb_frame calls this;
 * fb_surface_claim_resolved()/fb_surface_claim_readback() report the most
 * recent call's outcome for tests that cannot read stderr. */
int fb_surface_claim(void);
int fb_surface_claim_resolved(void);
int fb_surface_claim_readback(void);
/* Wipe the frame to opaque black. The same call as fb_clear(0xFF000000),
 * named so a fixed-point renderer never has to pass a 32-bit literal
 * through a shell integer. */
void fb_clear_black(void);
/* Clear policy (bash-controllable presentation policy). 0 = auto (default):
 * fb_clear_black defers only while a GPU world frame is pending, which is the
 * safe default for both world frames and HUD-only/menu frames. 1 = immediate:
 * never defer, always clear S_px now (explicit bash policy for paths that
 * know no world frame will land). Default preserves existing behaviour. */
void fb_clear_policy(int mode);
/* Sleep `us` microseconds with nanosleep (no fork, no overshoot). */
void fb_sleep_us(long long us);
void fb_blend_px(int x, int y, int r, int g, int b, int a);
/* Fill one convex quad (four pixel-space corners, colour 0..255, alpha
 * 0..255) with the SAME integer coverage and blend the 2D HUD's
 * per-pixel shell loop uses — one call instead of four shell calls per
 * pixel. Opaque quads coalesce to fb_span runs. */
void fb_quad_fill(int x0, int y0, int x1, int y1, int x2, int y2,
                  int x3, int y3, int cr, int cg, int cb, int ca);
/* Float-corner (milli-pixel) twin of fb_quad_fill for rotated quads:
 * oracle canvas coverage is float corners + pixel-centre test. */
void fb_quad_fill_milli(long long x0, long long y0, long long x1,
                        long long y1, long long x2, long long y2,
                        long long x3, long long y3,
                        int cr, int cg, int cb, int ca);
/* Rotated rect, oracle-exact float geometry from the record's micro
 * units (centre/extents/degrees x1e6). */
void fb_rot_quad_fill(long long cxm, long long cym, long long wm,
                      long long hm, long long degm,
                      int cr, int cg, int cb, int ca);

/* The camera in the units a fixed-point shell renderer already has:
 * x/y/z and shift in MICRO world units, yaw in MILLI-degrees. Same
 * fields and same conversion as fb_set_camera, without the program
 * having to format decimals it never needs. */
void fb_set_camera_milli(long long x, long long y, long long z,
                         long long yaw_milli, long long shift);

/* ── the block textures, and the per-pixel fragment stage ────────────
 *
 * On the WebGL path a block is NOT a flat colour: the fragment shader
 * (www/bin/mimecroft.sh, emit_fragment_shader) samples a block
 * texture with fract(vUv), multiplies the per-face tint by it, mixes a
 * crack texture in by the damage level, and optionally applies CRT
 * scanlines, corruption streaks and a vignette. That is what makes the
 * blocks look like stone rather than like painted boxes, and it is the
 * largest fidelity gap a flat-shaded port has.
 *
 * So the device keeps the textures and runs the same integer
 * arithmetic per covered pixel, in the same ORDER. The order is
 * load-bearing and is not a cosmetic detail: the original dims for the
 * CRT scanline BEFORE the crack blend, so the crack is not dimmed with
 * the texture, and a port that reorders the two is a different game.
 *
 * The arithmetic is transcribed, not reimplemented. Every divide is the
 * original's integer divide (the shader generator's `/` on a mediump
 * int is an integer divide), so a /128 or /256 is a shift or a
 * truncating divide and NOT a float. A float reimplementation is
 * smooth and wrong, and wrong by one unit on a lot of pixels — which
 * is exactly the class of difference a byte-exact comparison against
 * real bash is there to catch. */

/* One texture: `size` × `size` RGB triples, row-major, plus the alpha
 * the crack texture carries (cr_a). Stored as four bytes per texel so
 * the fragment stage reads one row of an RGBA image rather than three
 * interleaved planes. */
int  fb_texture(int idx, const char *r, const char *g, const char *b,
                int n, int size, int rgba);

/* A four-plane texture: R, G, B and A each read from their own stream,
 * so the blue survives AND the alpha is per-texel. fb_texture's rgba
 * form cannot do both (its plane 3 is the alpha and it zeroes B); the
 * label textures need both, so they upload through here. */
int  fb_texture_rgba4(int idx, const char *r, const char *g, const char *b,
                      const char *a, int n, int size);

/* Non-zero once fb_texture has been called at all, so a caller can
 * tell "no textures loaded" from "textures loaded, all zero". */
int  fb_tex_count(void);

/* The fragment program: which optional stages are compiled in, and the
 * canvas size the vignette centres on. Set once per frame from the
 * settings (CRT_ON / CORRUPT_ON) and the surface size; the C path has
 * no shader to recompile, so this is just state. */
void fb_frag_flags(int crt_on, int corrupt_on);

/* The canvas the fragment program's vignette is centred on. The
 * original bakes disp_w/disp_h into the GENERATED program, so it is
 * fixed until the program is re-emitted; 0 (the default) means "the
 * surface", which is correct for a game that never resizes. A caller
 * that changes the DISPLAY row re-emits the shader, and so sets this. */
void fb_frag_view(int w, int h);

/* The colour of ONE point of a block face, through the whole fragment
 * program. `u`/`v` are 0..1 across the face, `shade` is the face's
 * aShade ×1000 (500..1000), and tint is the record's r/g/b ×255.
 *
 * This is not a test-only hook. The settings menu draws a THUMBNAIL of
 * each block texture (draw_settings_menu's sm_tex_thumb_line), and a
 * thumbnail is the fragment program sampled at a handful of points —
 * asking the device for the colour is the only way to get one that
 * matches what the world will actually look like, cracks and all. It is
 * also how the fragment arithmetic is checked against an independent
 * oracle (tools/fbdev-frag.py): a test that has to model the whole
 * rasterizer to ask "what colour is this pixel" is testing the wrong
 * thing, and would agree with a broken device by sharing its bug. */
void fb_frag_color(int texidx, int shade, int tr, int tg, int tb,
                   int damage, double u, double v, int px, int py,
                   int *outr, int *outg, int *outb);

/* Present the frame: copy RAM -> /dev/fb0 when a real device is open
 * (fb_flush does it lazily on close for the RAM path, so this is the
 * explicit "frame done" call). Returns 0 on success. */
/* ── the 2D overlay: the HUD layer, which is NOT the 3D scene ────────
 *
 * The game's HUD is a SEPARATE surface composited over the world at
 * every swap, and it is a persistent one: the radar base, the viewmodel
 * gun and the instruction text are drawn ONCE into it, and a per-frame
 * record only updates what changed. That is why the original carries
 * rm[] arrays of the last drawn cell per radar square and erases only
 * the squares that moved — erasing the whole layer every frame would be
 * a full re-upload, and the game's own comments say so.
 *
 * So the layer is an RGBA buffer with a real ALPHA channel, and the
 * erase record is not a background colour: it sets alpha 0, which is
 * what lets the world show through. An overlay with no alpha is a
 * rectangle of paint, and every partial redraw in the game would have
 * to be redone in full.
 *
 * THE PAYLOAD IS THE GAME'S OWN MINI-LANGUAGE, unchanged. It is four
 * record types on separate lines, transcribed from the game's writes to
 * /dev/webgl/hud:
 *
 *   R cx cy w h deg r g b [a]   a rotated quad, optionally alpha'd
 *   E cx cy w h                 erase: alpha 0, the world shows through
 *   I cx cy w h texidx          a label texture, unrotated
 *   T cx cy w r g b deg a       a texture, rotated, tinted, alpha'd
 *
 * cx/cy are in NDC (-1..1, +y up) and w/h are in MILLI on the LONG
 * axis, which is why the game runs the first three through fmt_ndc and
 * the fourth through fmt_pos. w is a FRACTION, not a width in pixels:
 * 0.042 is the radar's triangle, and 1.0 is the full width of the
 * canvas. Getting that wrong makes every HUD element the size of the
 * screen, which is a spectacular failure rather than a subtle one. */
void fb_overlay(const char *payload);
void fb_rect(double cx, double cy, double w, double h,
             double r, double g, double b, double a);
void fb_text_cell_milli(int cx_milli, int cy_milli,
                        int w_ndc_micro, int h_ndc_micro,
                        double r, double g, double b);
/* A whole 3x5 glyph in one call: glyph INDEX, the top-left ink cell's
 * centre in MILLI-NDC (0..2000 = -1..1, fmt_ndc's own units), the cell
 * pitch in the same units, and the colour. The bitmap is the device's
 * mirror of the game's GFONT; see fbdev.c for why the index is enough. */
void fb_draw_char_5x3(int glyph, int bx, int by, int px, int py,
                      double r, double g, double b);

/* The alpha of one PERSISTENT layer pixel, right now. See fbdev.c: the
 * flash layer is cleared as it composites, so its state cannot be read
 * back from a presented frame — a frame is black whether the layer
 * survived or not, and a check that reads the frame passes against a
 * device that kept it. */
int  fb_overlay_alpha(int x, int y);

/* The same for the FLASH layer (which = 1). A flash that outlives a
 * re-open hangs the new level's first frame on the old level's muzzle
 * flash, and it is invisible in a presented frame because the flash is
 * cleared as it composites — so the check has to read the layer. */
int  fb_overlay_layer_alpha(int which, int x, int y);

/* The transient muzzle flash: drawn OVER the persistent layer and
 * cleared at every swap, so the game writes it only while it is alive
 * and simply stops writing it when it expires. Same record types. */
void fb_overlay_flash(const char *payload);

/* Present the frame. Copies RAM -> the fbwin window when one is open
 * (that is the display for a box with no /dev/fb0); a no-op on a real
 * framebuffer, where the draws already landed in the mapping. Returns
 * 1 when a blit actually happened, 0 otherwise, so a caller can tell a
 * drawn frame from an undrawn one. */
int  fb_present(void);

/* ── the window, as a game sees it ─────────────────────────────────
 *
 * Three primitives, and each one exists because the alternative was a
 * fact the game had to know about the platform: whether there is a
 * window, what key was pressed IN it, and whether it was closed. A
 * game that has to ask "is there a display?" in shell is a game that
 * cannot be written once for both a framebuffer and a desktop. */

int  fb_window_open(void);
const char *fb_window_key(void);
int  fb_window_closed(void);

/* One message FROM the window to the game, or "" when there is none.
 *
 * Today there is one kind: "resize WxH" — the user (or the window manager)
 * changed the window's client area, and the DISPLAY should now be W x H.
 * The window leads and the display follows, so a game re-opens its surface
 * at the new size; a display size the GAME picks resizes the window instead,
 * and the two therefore always converge on one size. A drag is coalesced to
 * the size the hand stopped on, and the message is delivered once. Empty on
 * a headless run, so a game may poll it every frame at no cost. */
const char *fb_window_msg(void);

/* THE HUD LAYER, DRAWN WITHOUT WAITING FOR THE WORLD.
 *
 * fb_hud_layer(1) switches fb_span/fb_blend_px (and therefore every quad,
 * glyph cell and label, which all funnel through them) into a clean overlay
 * layer instead of the surface; fb_hud_layer(0) switches back. fb_present
 * composites the layer over the world, so the game can draw its HUD while
 * the GPU is still rendering the world it will sit on — the read-back that
 * costs the frame is waited on AFTER the HUD is ready, not before.
 *
 * The layer is erased on activation, so a caller draws the WHOLE HUD each
 * presented frame; there is no persistence to reason about and nothing to
 * erase by hand. Skipping any element leaves a hole, which is the one
 * failure mode worth stating: a partial HUD is never a partial layer.
 *
 * THE RETURN VALUE IS THE CONTRACT, because a refusal is silent otherwise.
 * 1 means the layer is ACTIVE and the caller may draw its HUD before the
 * world lands; 0 means it is NOT (no overlay memory, or a real /dev/fb0
 * whose device mapping this layer never reaches) and the caller must
 * collect the world FIRST and draw the HUD onto the surface instead. A
 * caller that assumed activation would paint the HUD into a layer nothing
 * composites, or paint it under the read-back — a missing HUD with no
 * error anywhere. fb_hud_layer(0) always returns 0. */
int  fb_hud_layer(int on);

/* THE PERSISTENT HUD LAYER'S DAMAGE PRIMITIVES.
 *
 * fb_hud_layer leaves the dynamic layer's pixels in place between
 * presents, so a caller edits it instead of repainting it:
 *
 *   fb_hud_erase(cx, cy, w, h)  clear that rect back to transparent (the
 *                               static layer shows through again) — erase
 *                               an element's old position before moving it
 *   fb_hud_keep(cx, cy, w, h)   mark the rect as part of this frame's
 *                               composite footprint, for an element that
 *                               did not change and was not redrawn
 *   fb_hud_invalidate()         discard the whole dynamic layer on the next
 *                               activation (level start, resize, texture or
 *                               settings change, first frame)
 *
 * Coordinates are MILLI-NDC (0..2000 across the canvas, +y up — the units
 * fmt_ndc produces) and w/h are full extents in those units. Both are
 * no-ops until fb_hud_layer(1) has activated a layer. A frame that is not
 * ready simply skips them: fb_present composites the last complete HUD,
 * which is the frame-pacing fallback. */
int  fb_hud_erase(int cx, int cy, int w, int h);
int  fb_hud_keep(int cx, int cy, int w, int h);
int  fb_hud_invalidate(void);

/* ── double-buffered HUD overlay RECORD production ───────────────────
 *
 * The GPU HUD overlay path turns the shell's overlay payloads into OvRecs
 * and rasterizes them into the offscreen HUD layer. The game emits the HUD
 * in many payloads per frame; recording each one as its own host pass is
 * most of the HUD cost. These three calls add a double buffer between HUD
 * record PRODUCTION and the present-time CONSUMPTION:
 *
 *   fb_hud_back()     start a fresh back set (erase/clear touches ONLY back)
 *   fb_hud_commit()   publish the back set as the newest COMPLETE set
 *   fb_hud_acquire()  select the front: newest complete, else the last one
 *
 * The front is what present composites. A frame whose new set has not been
 * committed yet is therefore presented with the OLD HUD — one frame of HUD
 * lag instead of a missing or half-drawn one. All three are no-ops unless
 * `SH2_FB_HUD_THREAD` is set (to a value other than "0"), so the default
 * path is unchanged. Implementation: the record-set section at the top of
 * runtime/fb_gpu.c (selftest under FB_HUD_REC_SELFTEST). */
int  fb_hud_back(void);
int  fb_hud_commit(void);
int  fb_hud_acquire(void);

/* Dump the RAM surface as a binary P6 PPM (no-op when a real /dev/fb0
 * is open — that surface is the display, not a file). */
int  fb_dump_ppm(const char *path);

#endif /* FBDEV_H */
