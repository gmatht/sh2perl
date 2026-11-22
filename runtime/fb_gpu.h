/* fb_gpu.h — the GPU draw/present path, and the emitted `_sh_gpu_*` split.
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
 * - Honors VK_ICD_FILENAMES/VK_DRIVER_FILES; lavapipe correctness-only.
 */
#ifndef FB_GPU_H
#define FB_GPU_H

#include <stdint.h>

/* Probe/init the GPU path for a window-backed surface of w*h. Returns 1 if the
 * live GPU swapchain path is ready, 0 on refusal/unavailable (reason set). Never
 * guesses: any uncertainty => 0. Safe to call when no display/Vulkan exists. */
int fb_gpu_try_init(int w, int h);

/* 1 when the live GPU swapchain path is active and will present without readback. */
int fb_gpu_active(void);

/* Human-readable refusal/fallback reason (stable string), or "" if none. */
const char *fb_gpu_reason(void);

/* Render+present the current CPU-side frame/state via the GPU path when active.
 * On the live path this MUST NOT read back. Returns 1 on presented, 0 on not
 * handled/failed (caller falls back to CPU present path). */
int fb_gpu_present_frame(const uint32_t *argb, int w, int h);

/* On-demand readback for dump/compare only (never used on the live present path).
 * Copies the latest GPU frame into out_rgba (w*h uint32_t 0xAARRGGBB) or returns
 * 0 if unavailable. */
int fb_gpu_readback(uint32_t *out_rgba, int w, int h);

/* Compare-mode hook: when SH2_FB_GPU_PROVE=compare, compare GPU vs CPU/oracle
 * reference buffer (w*h). Returns 1 if equivalent within policy, 0 if mismatch or
 * compare unavailable. mismatch_count/max_abs/mean_abs set when non-NULL. */
int fb_gpu_compare(const uint32_t *ref_rgba, int w, int h,
                   int *mismatch_count, int *max_abs, double *mean_abs);

/* Upload textures/uniforms for the rb_* raster parity path (Phase 2 scene/batch).
 * Pointers/lengths are caller-owned for the call; implementation copies as needed.
 * Returns 1 on accepted, 0 on refused (CPU fallback). */
int fb_gpu_upload_textures(const void *r, const void *g, const void *b,
                           const void *a, const int *off, const int *sz,
                           int slot_count, int total_texels);
int fb_gpu_set_uniforms(int crt_on, int corrupt_on, int view_w, int view_h);

/* Log present/readback/compare/fallback counters to SH2_FB_GPU_LOG (file). */
void fb_gpu_log_counters(void);

/* Shutdown/release GPU resources (idempotent). */
void fb_gpu_shutdown(void);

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
 */
int _sh_gpu_blocks(const char *payload);
int _sh_gpu_flush(void);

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
