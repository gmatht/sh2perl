/* fb_gpu.h — the GPU draw path, and the emitted `_sh_gpu_*` split.
 *
 * What this is now: the generated C calls `_sh_gpu_blocks` at an accepted
 * draw site and `_sh_gpu_flush` before anything observes a frame. The
 * payload is drawn offscreen by the Rust host (`bash-o4/src/fb_gpu_ffi.rs`,
 * reached by dlopen — the generated program is a separate executable) and
 * read back; no swapchain/WSI is required, so headless is the normal case.
 *
 * - Refuse > guess: host/symbol/device/open/draw/readback failure => a
 *   stable reason string, a `refused:` log line and a printed
 *   `fb_gpu: REFUSED: <reason>`, and the CPU frame. Never claim success.
 * - Dispatch is OPT-IN: SH2_FB_GPU=1. Unset and =0 are distinct refusals.
 * - The parity gate (default) compares the read-back frame with the CPU
 *   frame for the same payloads and keeps the CPU frame on a mismatch;
 *   SH2_FB_GPU_PROVE=raw opts into the GPU-authoritative frame.
 * - WHO OWNS THE SURFACE: A WRITTEN FRAME WINS. A frame written to /dev/fb0
 *   (fb_frame / fb_frame_b, including a lifted `printf '%b' > /dev/fb0`)
 *   while world draws are recorded in the open frame, or while a submitted
 *   world frame is still pending, makes the device FLUSH AND COLLECT that
 *   world first, then paint the written bytes, then present. The write is the
 *   newest statement about the surface, so it is the one shown, and the
 *   collected draws land underneath it instead of over it. The alternative
 *   (let the present-time read-back land the world) erased the written frame
 *   silently, or replayed the world over it after the parity gate rejected
 *   the contaminated reference; both left the world owning a surface the
 *   program had just overwritten. Implementation: fbdev.c `frame_bytes`
 *   calls the named step `fb_surface_claim`, which owns both shapes of
 *   outstanding world work, REPORTS on stderr when it resolved one
 *   (`fb_precedence: resolved outstanding world work ...`), and exposes
 *   `fb_surface_claim_resolved()`/`fb_surface_claim_readback()` so a test
 *   can tell a GPU read-back landing from a CPU replay standing in
 *   (`fb_gpu_landed_frames()` is the delta it reads). Pinned by the
 *   fb0 corpus cases 11-frame-beats-world (submitted world) and
 *   12-frame-beats-recorded (recorded, not yet submitted), both under
 *   SH2_FB_GPU=1.
 * - Honors VK_ICD_FILENAMES/VK_DRIVER_FILES; lavapipe correctness-only.
 */
#ifndef FB_GPU_H
#define FB_GPU_H

#include <stdint.h>
#include <stddef.h>

/* Probe/init the GPU path for an offscreen surface of w*h. Returns 1 when the
 * host is open and its offscreen render is ready, 0 on refusal/unavailable
 * (reason set). Never guesses: any uncertainty => 0. Safe to call when no
 * display/Vulkan exists. THERE IS NO SWAPCHAIN: the host renders offscreen and
 * the frame is read back, so headless is the normal case. */
int fb_gpu_try_init(int w, int h);

/* 1 once the host is open and drawing offscreen frames for this process. */
int fb_gpu_active(void);

/* WSI wiring (opt-in, SH2_FB_WSI=1): hand the X11 display/window to the
 * host so it can create a swapchain present surface. The host may not
 * implement it (old libbash_o4.so) - returns 0 and _sh_gpu_wsi_active()
 * stays 0, so the CPU present path is kept. */
int _sh_gpu_wsi_set(void *h, void *disp, unsigned long win);
/* 1 once the host has a WSI swapchain present surface active. */
int _sh_gpu_wsi_active(void);
/* Present via WSI swapchain when active. Returns 1 on success. */
int _sh_gpu_wsi_present(void);
/* Upload CPU-composited BGRX and present via WSI. Returns 1 on success. */
int _sh_gpu_wsi_present_bgrx(const unsigned char *src, unsigned long len);

/* 1 once the host is open for a payload handed over through fb_blocks. This
 * is the runtime-side equivalent of the compiler's device-site split: a
 * program that renders its world as an `fb_blocks` payload reaches the GPU
 * without a transform. Initialises on first use; a refusal stays a refusal. */
int fb_gpu_blocks_ready(int w, int h);

/* Persistent host-visible staging surface (BGRX, final fb0 orientation) for a
 * zero-copy landing, or NULL when the open host cannot provide one. */
uint32_t *fb_gpu_direct_surface(int w, int h);

/* 1 while fb_gpu is building its CPU reference frame by calling fb_blocks,
 * so fb_blocks' own GPU routing does not recurse. */
int fb_gpu_replaying(void);

/* Human-readable refusal/fallback reason (stable string), or "" if none. */
const char *fb_gpu_reason(void);

/* Self-test for the damage-field rewrite in the GPU render path: a line with
 * tabs, a short record, or trailing spaces must come through byte-identical
 * apart from the damage field. Returns 0 when every case holds. */
int fb_gpu_damage_payload_selftest(void);

/* THE ATLAS THE BLOCKS STAGE SAMPLES. The GPU's fragment stage reads a
 * sampler2DArray whose LAYER is the cube record's texture slot, and that
 * image is written only by the host's upload_atlas — never by a draw.
 * `rgba` is nlayers*size*size*4 RGBA8 bytes, layer == slot, one size for
 * all layers. Returns 1 when the host took it; 0 means the GPU keeps its
 * default atlas, which is a 4x4 grey stub (so the GPU path must then be
 * left off: it would draw flat against a textured CPU frame). */
int fb_gpu_upload_atlas(const void *rgba, int nlayers, int size);
/* The `tris` stage pair (the clipped-triangle fill). Optional: without the
 * host symbols, or on a device without shaderInt64, every call refuses and
 * fb_tris keeps its CPU fill. */
int fb_gpu_tris_ready(int w, int h);
int fb_gpu_upload_texstore(const unsigned int *data, int words);
int fb_gpu_draw_tris(const char *payload, int w, int h, int flags, int vw,
                     int vh, int crack, unsigned int clear, unsigned char *out);

/* The transpiler's GPU/CPU split for fb_tris emits _sh_gpu_tris(payload)
 * at the accepted draw site — same contract as _sh_gpu_blocks: returns 1
 * when the GPU path accepted the draw, 0 when it declined (so the CPU
 * fallthrough runs). The runtime's fbdev.c fb_tris owns the dispatch.
 * The C backend knows the shape of fb_tris (one string arg) and the runtime
 * knows the shape of fb_gpu_draw_tris; the split is generated by the
 * transpiler from the call site, not hardcoded.
 */
int _sh_gpu_tris(const char *payload);

/* Hand the packed atlas over BEFORE the device exists. The texture table is
 * filled at load time, while the host only opens on the first blocks draw,
 * so an upload at pack time would land on G_active == 0 and be lost (it was:
 * the stage then drew its 4x4 grey default and the gate refused the frame).
 * Staging keeps the copy; the first submit after host_open uploads it. */
void fb_gpu_stage_atlas(const void *rgba, int nlayers, int size);
/* The same, plus WHICH SLOTS ARE TEXTURED (one byte per game slot,
 * FB_TEX_MAX long; 1 = textured, 0 = flat). The CPU draws an untextured
 * slot flat (tint*shade, 0..255 scale); the GPU stage needs tx=-1 for
 * those records to take the same branch. NULL mask = "all textured"
 * (the pre-mask behaviour, kept for callers that stage without a table). */
void fb_gpu_stage_atlas_ex(const void *rgba, int nlayers, int size,
                           const unsigned char *used_mask, int mask_len);
int fb_gpu_set_uniforms(int crt_on, int corrupt_on, int view_w, int view_h);

/* Log readback/fallback counters to SH2_FB_GPU_LOG (file). */
void fb_gpu_log_counters(void);

/* Shutdown/release GPU resources (idempotent). */
void fb_gpu_shutdown(void);

/* The SURFACE is being re-opened at w x h (fb_open with a new size). A host
 * runner is its frame size — its colour image and its read-back buffer are
 * fixed at open, and every readback checks the size — so a different size
 * closes the device here and the next payload opens one at the new size.
 * A no-op when nothing is initialised or the size is unchanged. Called by
 * fb_open, so a display resize (the window drag, or the game's own DISPLAY
 * row) cannot leave the device drawing the previous size into the new
 * surface. */
void fb_gpu_resize(int w, int h);

/* ── P3/P4: the emitted host split ───────────────────────────────────
 *
 * The C backend wraps an ACCEPTED draw site as
 *
 *     if (!_sh_gpu_blocks(payload)) { fb_blocks(payload); }
 *
 * so the CPU draw is ALWAYS emitted and runs exactly when the GPU path
 * declines the site. `_sh_gpu_flush()` is emitted before fb_present /
 * fb_dump_ppm: it reads the GPU frame back and reconciles it with the
 * device surface, and on any failure replays the queued payloads
 * through `fb_blocks` so the frame still exists.
 *
 * Both return 1 only when the GPU really did the work. 0 means "the
 * CPU owns this", never a silent success — a dispatch that did not
 * happen is never counted as one.
 *
 * ── ONE SUBMIT PER FRAME (the batch) ───────────────────────────────
 *
 * The emitted sites are per draw, but the RUNTIME batches them. The
 * first accepted site in a frame opens it (`bash_o4_fb_gpu_begin_frame`,
 * resolved by dlsym with the other host symbols); every later site — a
 * `blocks` draw or a generated stage pair — RECORDS into that frame's
 * one command buffer, and `_sh_gpu_flush` closes it with exactly one
 * submit, one fence wait and one readback
 * (`bash_o4_fb_gpu_end_frame_bgrx`), whatever the number of passes
 * inside. Before this, each pass submitted and waited on its own fence
 * and the readback submitted a transient buffer too: three round trips
 * for a two-pass frame.
 *
 * Degrading never changes pixels. A host library without the batch
 * symbols (all four are required together) takes the per-draw path, and
 * a frame that cannot be recorded at all is abandoned whole: nothing is
 * submitted and the queued payloads are replayed through `fb_blocks`,
 * so the CPU frame is the frame. `SH2_FB_GPU_PROFILE=1` logs the counts
 * per frame — `profile: frame-batch ops=N submits=1 readbacks=1` on the
 * batched path, `ops=N submits=N+1` on the per-draw one — which is what
 * makes the claim above measurable instead of asserted.
 */
int _sh_gpu_blocks(const char *payload);
int _sh_gpu_flush(void);
/* Split flush: submit the GPU frame, do CPU prep, then collect. collect is
 * a no-op when no frame is pending. This is the overlap point. */
int _sh_gpu_flush_submit(void);
int _sh_gpu_flush_collect(void);
int fb_gpu_frame_pending(void);
/* 1 when a pending frame was submitted to the device and its colour image
 * can be presented directly by the WSI swapchain (no CPU read-back). */
int fb_gpu_frame_direct_ready(void);
/* Retire a pending frame the WSI swapchain has already presented. */
void _sh_gpu_discard_pending(void);
/* Present dropped the frame without needing its pixels in S_px: retire the
 * still-pending frame at the next frame boundary with a fence wait and no
 * read-back. A capture/dump before that boundary still collects it. */
void _sh_gpu_pending_defer_discard(void);
int fb_gpu_async_tris_pending(void);
/* The CPU firewall for the HUD overlay primitives. The emitter renders
 *   ((_sh_gpu_overlay(payload)) ? (void)0 : (void)(fb_overlay(payload)))
 *   ((_sh_gpu_overlay_flash(payload)) ? (void)0 : (void)(fb_overlay_flash(payload)))
 * so the CPU overlay ALWAYS runs exactly when the GPU path declines the
 * site. With SH2_FB_GPU_HUD the payload is parsed into the frame's GPU HUD
 * record set (one host overlay pass at close); otherwise it declines and the
 * CPU layer wins.
 *
 * _sh_gpu_overlay_flash differs in ONE way, because the transient flash has
 * no second chance: it normalizes the game's leading field-count token
 * (`8 cx cy w h deg r g b a` -> `R …`, which fbdev.c's parser cannot read;
 * see fb_gpu.c) and, when the GPU record path is not live, draws the flash
 * on the CPU layer ITSELF and returns 1. The emitted split therefore never
 * replays the raw text, and the flash is either a GPU transient (submitted
 * last, on top, cleared once per frame) or the CPU flash layer — never
 * missing. */
int _sh_gpu_overlay(const char *payload);
int _sh_gpu_overlay_flash(const char *payload);

/* Immediate HUD primitives as GPU records (SH2_FB_GPU_HUD + an open GPU
 * frame). fbdev.c routes fb_rect / fb_cell_fill / fb_span / fb_blend_px /
 * fb_quad_fill / fb_rot_quad_fill / fb_hud_erase here instead of writing the
 * CPU overlay layer, so fb_present sees no CPU overlay and can present the
 * GPU colour image directly. All are no-ops returning 0 when the record path
 * is not live. */
int  _sh_gpu_hud_live(void);
/* 1 when this frame's HUD was submitted as GPU records (so the colour image
 * already carries the composited HUD and fb_present may present it directly). */
int  _sh_gpu_hud_owned(void);
void _sh_gpu_hud_rect(double cx, double cy, double w, double h,
                      double r, double g, double b, double a);
void _sh_gpu_hud_rot_rect(double cx, double cy, double w, double h, double deg,
                          double r, double g, double b, double a);
int  _sh_gpu_hud_erase(double cx, double cy, double w, double h);
int  _sh_gpu_hud_overlay(const char *payload, int flash);
void _sh_gpu_hud_static_begin(void);
void _sh_gpu_hud_static_end(void);
void _sh_gpu_hud_invalidate(void);
/* Frames the device has LANDED (read-back pixels presented), cumulative.
 * One more after a collect means the GPU really resolved that frame; an
 * unchanged count means the CPU frame was kept (refusal or parity
 * mismatch). fbdev.c `fb_surface_claim` uses the delta. */
int fb_gpu_landed_frames(void);

/* fbdev.c: a device frame landed on the surface (satisfies its clear) */
void fb_world_landed(void);

/* The generated-stage split (C2+C3): the compiler embedded the pair's
 * SPIR-V at build time and emits this call before the flush. The pair
 * draws INTO the frame (colour is loaded, not cleared) and joins the
 * parity gate: the flush compares the readback against the replayed
 * world plus the stage reference the compiler derived, and presents the
 * GPU pixels only when that comparison is exact. A frame that differs
 * keeps the CPU pixels, with a reason. Returns 1 only when the pair
 * really rendered. */
int _sh_gpu_stages(const unsigned char *vspv, unsigned long vlen,
                   const unsigned char *fspv, unsigned long flen);

/* The CPU implementation of that split, emitted immediately beside it.
 * `stage_ref` evaluates the SAME bound stage functions the SPIR-V was
 * compiled from and reports the rectangle (centre/half-extent in milli-NDC)
 * and colour they draw for the stage host's fixed quad. This is what a
 * CPU-only run draws and what the parity gate compares against — the
 * compiler derives it, so no program supplies numbers for it. */
void fb_stage_ref(long long cx, long long cy, long long hw, long long hh,
                  int r, int g, int b);

#endif /* FB_GPU_H */
