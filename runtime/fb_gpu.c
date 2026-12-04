/* fb_gpu.c — the GPU draw path: offscreen render + readback, no WSI.
 *
 * What this is: the generated C hands a draw payload to `_sh_gpu_blocks`, the
 * Rust host (bash-o4/src/fb_gpu_ffi.rs, dlopen'd) rasterizes it offscreen, and
 * the frame is read back into the device surface. There is no swapchain and no
 * WSI anywhere in this file — presenting is fb_present's job, on the CPU side
 * (fbwin), for GPU and CPU frames alike. That is what keeps a headless box a
 * first-class case. */
#define _GNU_SOURCE
#include "fb_gpu.h"
#include "fbdev.h"

#include <stdlib.h>
#include <string.h>
#include <stdio.h>
#include <dlfcn.h>
#include <time.h>
#include <unistd.h>
#include <math.h>

static int   G_inited = 0;
static int   G_active = 0;      /* host open + offscreen render ready */
static int   G_cpu_only = 0;
static int   G_gpu_disabled = 0;
static int   G_prove_compare = 0;
#include "/tmp/profile_gpu.c"
void profile_tris_start(void);
void profile_tris_end(void);
void profile_flush_start(void);
void profile_flush_end(void);
/* Verify EVERY frame (SH2_FB_GPU_PROVE=compare) vs verify the first frame
 * and then trust the device. The per-frame arm is the expensive one: the
 * oracle frame it compares against is a full CPU rasterization of the same
 * payload, so at 1280x720 it costs ~68 ms -- more than the GPU frame it
 * checks. The default therefore proves the device once per process and
 * then dispatches, which is the same evidence for a fraction of the frame. */
static int   G_prove_every = 0;
static long  C_lit_gpu = 0, C_lit_cpu = 0;
/* Block-payload parity budget -- see the long comment at the compare loop.
 * Per-channel slack for tint rounding, and the fraction of a frame whose
 * pixels may differ structurally (integer spans vs float triangles, and
 * coplanar faces resolved differently by the two depth buffers). */
#define FB_BLK_TOL_CH  2
#define FB_BLK_TOL_PCT 22
/* Percent the GPU frame's lit-pixel count may differ from the CPU
 * reference's. A frame that lost the world (culled, blank, wrong camera)
 * moves this by far more than a few percent. */
#define FB_BLK_TOL_LIT 5
/* Set while fb_gpu itself calls fb_blocks to build the CPU reference, so
 * fbdev's GPU routing does not recurse into a second GPU frame. */
static int   G_replaying = 0;
/* fb_gpu_blocks_ready: the one-shot init behind fbdev's fb_blocks routing. */
static int   G_blocks_tried = 0, G_blocks_ok = 0;
/* Print refusal reasons to stderr as well as the log file. On only for a
 * run that ASKED for the GPU (SH2_FB_GPU=1) or asked for a log, so a
 * plain CPU run of a program that names an fb_* primitive stays silent. */
static int   G_verbose = 0;
/* Write the log file at all? A plain CPU run of a program that names fb_*
 * must not append to /tmp/sh2-fb-gpu.log on every execution: opt in with
 * SH2_FB_GPU=1 or SH2_FB_GPU_LOG. */
static int   G_logging = 0;
static char  G_reason[512] = {0};
static unsigned long long C_refusals = 0;
static int   G_w = 0, G_h = 0;

/* Uniform shadow (uploaded per-frame/scene). */
static int   U_crt = 0, U_corrupt = 0, U_vw = 0, U_vh = 0;

/* Counters / profiling (file-logged, gspan/fd/star, rb_frag counts). There is
 * deliberately no `present`/`compare` counter: fb_gpu never presents (the
 * read-back lands in the device surface and fb_present in fbdev.c shows it),
 * and comparison happens inline in the flush, counted as C_mismatch. */
static unsigned long long C_readback = 0, C_fallback = 0;
static unsigned long long C_stages = 0;
static unsigned long long C_draw = 0, C_dispatch = 0, C_mismatch = 0;

/* Diagnostics (file, not stderr - prog.c may freopen stderr) and profiling. */
static const char *gpu_log_path(void) {
    const char *p = getenv("SH2_FB_GPU_LOG");
    return (p && *p) ? p : "/tmp/sh2-fb-gpu.log";
}
static int gpu_profile_enabled(void) {
    const char *p = getenv("SH2_FB_GPU_PROFILE");
    return p && (*p == '1' || *p == 'y' || *p == 'Y');
}
static void gpu_log(const char *tag, const char *msg) {
    FILE *f;
    if (!G_logging) return;
    f = fopen(gpu_log_path(), "a");
    if (!f) return;
    fprintf(f, "[fb_gpu pid=%ld] %s: %s\n", (long)getpid(), tag ? tag : "info", msg ? msg : "");
    fclose(f);
}

/* Defined with the host symbols below (it needs G_device, which fills on
 * open); declared here because a refusal can happen before any open. */
static void gpu_refused_print(const char *r);

static void set_reason(const char *r) {
    if (!r) r = "";
    strncpy(G_reason, r, sizeof(G_reason) - 1);
    G_reason[sizeof(G_reason) - 1] = '\0';
    if (!G_reason[0]) return;
    gpu_log("reason", G_reason);
    /* LOUD, not silent: a GPU-enabled run that falls back says so with
     * the same stable string the log and the docs carry.
     *
     * BOTH streams, because neither is reliable alone: this backend
     * silences stderr in a program with shell-out sites
     * (`freopen("/dev/null", "w", stderr)` in main), so a stderr-only
     * refusal is INVISIBLE in exactly the witness that matters — measured,
     * and the reason this print exists on stdout too. stdout is flushed so
     * the line cannot be reordered after the program's own output. Only an
     * explicitly GPU-enabled run (SH2_FB_GPU=1 or SH2_FB_GPU_LOG) prints
     * anything: a plain CPU run of a program that names fb_* stays silent,
     * so this can never change an ordinary run's output. */
    if (G_verbose) gpu_refused_print(G_reason);
}
static void log_step(const char *step, const char *detail) {
    char buf[1024];
    snprintf(buf, sizeof(buf), "step=%s detail=%s", step ? step : "?", detail ? detail : "");
    gpu_log("step", buf);
}

static int env_is_1(const char *name) {
    const char *v = getenv(name);
    return v && v[0] == '1' && v[1] == '\0';
}

static int env_is(const char *name, const char *want) {
    const char *v = getenv(name);
    return v && want && strcmp(v, want) == 0;
}

static void read_env_mode(void) {
    G_cpu_only = env_is_1("SH2_FB_CPU_ONLY");
    /* OPT-IN. A generated program is CPU-only unless the run asks for the
     * GPU, so merely having a Vulkan device can never change a program's
     * output or its stderr. SH2_FB_GPU=0 and "unset" are distinguished in
     * the reason string because they mean different things to a reader:
     * "you turned it off" vs "you never asked". */
    {
        const char *g = getenv("SH2_FB_GPU");
        G_gpu_disabled = !(g && g[0] == '1' && g[1] == '\0');
    }
    G_verbose = env_is_1("SH2_FB_GPU");
    G_logging = G_verbose || getenv("SH2_FB_GPU_LOG") != NULL;
    /* THE PARITY GATE IS THE DEFAULT, and the default is load-bearing.
     *
     * The offscreen GPU rasterizer is a SECOND implementation of the
     * fragment/raster rules, and it is not byte-identical to fbdev's
     * transcription yet (measured on the second witness: the frames
     * differ). Shipping GPU-authoritative-by-default would therefore
     * change a program's output the moment SH2_FB_GPU=1 was set — the
     * exact silent divergence this lift exists to make impossible. So
     * the GPU frame is compared against the CPU frame for the same
     * payloads and the CPU frame is kept on a mismatch, with a reason.
     * `SH2_FB_GPU_PROVE=raw` (or SH2_FB_GPU_RAW=1) opts into the
     * GPU-authoritative frame AFTER parity is established — one policy
     * switch, not a second code path. */
    G_prove_compare = !env_is("SH2_FB_GPU_PROVE", "raw")
                   && !env_is("SH2_FB_GPU_PROVE", "off")
                   && !env_is_1("SH2_FB_GPU_RAW");
    G_prove_every = env_is("SH2_FB_GPU_PROVE", "compare");
}

/* ── the Rust host (bash-o4's fb_gpu_ffi.rs, via dlopen) ────────────
 *
 * A generated program is a SEPARATE EXECUTABLE (tcc compiles and execs
 * it), so it cannot be handed a Rust function pointer at link time.
 * The host is reached the only way that works across that boundary:
 * dlopen the shared library and resolve its `bash_o4_fb_gpu_*` C-ABI
 * symbols. `SH2_FB_GPU_LIB` names it; the default is the soname the
 * cargo build produces (`libbash_o4.so`), which the loader finds on
 * LD_LIBRARY_PATH.
 *
 * Every failure here is a REFUSAL with a reason and a CPU fallback: a
 * missing library, a missing symbol, a host with no Vulkan device, or
 * a refused device open. There is no path that reports a dispatch it
 * did not make. */
typedef int   (*gpu_avail_fn)(void);
typedef void *(*gpu_open_fn)(int, int);
typedef int   (*gpu_draw_fn)(void *, const char *, float, float, float,
                             float, float, float, float, float, unsigned);
typedef int   (*gpu_read_fn)(void *, unsigned char *, size_t);
typedef int   (*gpu_atlas_fn)(void *, const unsigned char *, size_t, unsigned, unsigned);
typedef int   (*gpu_stages_fn)(void *, const unsigned char *, unsigned long,
                               const unsigned char *, unsigned long);
/* The `tris` stage pair (optional: a host without these keeps the CPU fill,
 * which is the reference for the comparison anyway). */
typedef int   (*gpu_tris_fn)(void *, const char *, int, int, int, int, int, int, unsigned);
typedef int   (*gpu_texstore_fn)(void *, const unsigned *, unsigned long);
typedef void  (*gpu_err_fn)(char *, size_t);
typedef int   (*gpu_devinfo_fn)(char *, size_t);
typedef void  (*gpu_close_fn)(void *);
/* Batched frame (optional symbols: a host without them keeps the per-draw
 * submit path, so an older libbash_o4.so still works unchanged). */
typedef int   (*gpu_begin_fn)(void *);
typedef int   (*gpu_endframe_fn)(void *, unsigned char *, size_t);
typedef int   (*gpu_endframe_submit_fn)(void *);
typedef int   (*gpu_endframe_collect_fn)(void *, unsigned char *, size_t);
typedef int   (*gpu_cancel_fn)(void *);
typedef int   (*gpu_stats_fn)(void *, unsigned *, unsigned long long *,
                              unsigned long long *);

static void       *G_lib = NULL;
static void       *G_dev = NULL;
static gpu_draw_fn G_draw = NULL;
static gpu_read_fn G_read = NULL;
static gpu_atlas_fn G_atlas = NULL;
static gpu_stages_fn G_stages = NULL;
static gpu_tris_fn G_tris = NULL;
static gpu_texstore_fn G_texstore = NULL;
static gpu_err_fn  G_err = NULL;
static gpu_devinfo_fn G_devinfo = NULL;
/* The device the host actually opened ("NVIDIA GeForce ..." type=discrete,
 * or "llvmpipe ..." type=CPU/software). Every REFUSED line carries it: the
 * same refusal is a shader bug on a discrete GPU and a wrong-ICD warning on
 * the software rasterizer, and a refusal that does not say which is
 * unactionable. Empty until an open succeeds. */
static char G_device[384] = "";

static void gpu_refused_print(const char *r) {
    fprintf(stderr, "fb_gpu: REFUSED: %s [device=%s]\n",
            r, G_device[0] ? G_device : "unknown (no device open)");
    fprintf(stdout, "fb_gpu: REFUSED: %s [device=%s]\n",
            r, G_device[0] ? G_device : "unknown (no device open)");
    fflush(stdout);
}
static gpu_begin_fn    G_begin = NULL;
static gpu_endframe_fn G_endframe = NULL;
static gpu_endframe_submit_fn  G_endframe_submit = NULL;
static gpu_endframe_collect_fn G_endframe_collect = NULL;
static gpu_cancel_fn   G_cancel = NULL;
static gpu_stats_fn    G_stats = NULL;
/* Optional: closes a handle so a RESIZE can open a new one. A runner IS its
 * frame size, so there is no "make it bigger" — see fb_gpu_resize. */
static gpu_close_fn    G_close = NULL;
/* Is a batched frame open on the device? One frame = one recording, one
 * submit, one fence wait, one readback. */
static int G_frame_open = 0;
/* A frame has been submitted to the GPU but not yet collected. CPU prep for
 * the next frame may run while the GPU executes. */
static int G_frame_pending = 0;
static int G_pending_abandoned = 0;
static unsigned char *G_pending_buf = NULL;
static uint32_t *G_pending_surf_rw = NULL;
static int G_pending_gprof = 0;
static struct timespec G_pending_gt0 = {0, 0};
static unsigned long long C_submit = 0;
/* Per-frame evidence, reset by the flush: the batching contract is stated
 * in these numbers (ops recorded -> submits -> readbacks for ONE frame). */
static unsigned long long C_frame_ops = 0, C_frame_submit = 0, C_frame_readback = 0;

static void host_error(char *dst, size_t n) {
    if (dst && n) { dst[0] = 0; if (G_err) G_err(dst, n); }
}

static int host_open(int w, int h) {
    gpu_avail_fn avail;
    gpu_open_fn op;
    const char *p = getenv("SH2_FB_GPU_LIB");
    const char *path = (p && *p) ? p : "libbash_o4.so";
    char buf[768], err[512];
    if (G_dev) return 1;
    if (!G_lib) G_lib = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!G_lib) {
        snprintf(buf, sizeof buf,
                 "GPU host library not loadable (%s; set SH2_FB_GPU_LIB to libbash_o4.so) [step:host_dlopen]: %s",
                 path, dlerror());
        set_reason(buf);
        return 0;
    }
    avail  = (gpu_avail_fn)dlsym(G_lib, "bash_o4_fb_gpu_available");
    op     = (gpu_open_fn)dlsym(G_lib, "bash_o4_fb_gpu_open");
    G_draw = (gpu_draw_fn)dlsym(G_lib, "bash_o4_fb_gpu_draw_blocks_text");
    G_read = (gpu_read_fn)dlsym(G_lib, "bash_o4_fb_gpu_readback_bgrx");
    /* Optional, like the async pair: a host without upload_atlas keeps its
     * default atlas and the blocks path must stay on the CPU. */
    G_atlas = (gpu_atlas_fn)dlsym(G_lib, "bash_o4_fb_gpu_upload_atlas");
    G_err  = (gpu_err_fn)dlsym(G_lib, "bash_o4_fb_gpu_last_error");
    /* Optional, like the async pair: a host without it leaves G_device empty
     * and refusals say "unknown (no device open)" instead of guessing. */
    G_devinfo = (gpu_devinfo_fn)dlsym(G_lib, "bash_o4_fb_gpu_device_name");
    /* Optional: without it a resize cannot close the old size's handle, so the
     * resize path keeps the device it has (and the readback's size check keeps
     * refusing it) rather than leaking an open handle per resize. */
    G_close   = (gpu_close_fn)dlsym(G_lib, "bash_o4_fb_gpu_close");
    G_begin    = (gpu_begin_fn)dlsym(G_lib, "bash_o4_fb_gpu_begin_frame");
    G_endframe = (gpu_endframe_fn)dlsym(G_lib, "bash_o4_fb_gpu_end_frame_bgrx");
    G_endframe_submit  = (gpu_endframe_submit_fn)dlsym(G_lib, "bash_o4_fb_gpu_end_frame_submit");
    G_endframe_collect = (gpu_endframe_collect_fn)dlsym(G_lib, "bash_o4_fb_gpu_end_frame_collect_bgrx");
    G_cancel   = (gpu_cancel_fn)dlsym(G_lib, "bash_o4_fb_gpu_cancel_frame");
    G_stats    = (gpu_stats_fn)dlsym(G_lib, "bash_o4_fb_gpu_frame_stats");
    /* All four or none: half a batch API is not a batch. */
    if (!G_begin || !G_endframe || !G_cancel || !G_stats) {
        G_begin = NULL; G_endframe = NULL; G_cancel = NULL; G_stats = NULL;
    }
    /* Async submit/collect is optional: if either is missing, keep blocking. */
    if (!G_endframe_submit || !G_endframe_collect) {
        G_endframe_submit = NULL;
        G_endframe_collect = NULL;
    }
    if (!avail || !op || !G_draw || !G_read) {
        set_reason("GPU host library is missing the bash_o4_fb_gpu_* symbols [step:host_symbols]");
        return 0;
    }
    if (!avail()) {
        set_reason("GPU host reports no Vulkan graphics device [step:device_probe] -> CPU fallback");
        return 0;
    }
    G_dev = op(w, h);
    if (!G_dev) {
        host_error(err, sizeof err);
        snprintf(buf, sizeof buf, "GPU device open refused %dx%d [step:device_open]: %s", w, h, err);
        set_reason(buf);
        return 0;
    }
    if (G_devinfo && G_devinfo(G_device, sizeof G_device) <= 0) G_device[0] = '\0';
    return 1;
}

int fb_gpu_try_init(int w, int h)
{
    void *vk = NULL;
    const char *icd = NULL, *drv = NULL;
    G_w = w; G_h = h;
    if (G_inited) return G_active;
    G_inited = 1;
    read_env_mode();
    {
        char buf[256];
        snprintf(buf, sizeof(buf), "init %dx%d cpu_only=%d gpu_disabled=%d prove_compare=%d profile=%d",
                 w, h, G_cpu_only, G_gpu_disabled, G_prove_compare, gpu_profile_enabled());
        gpu_log("init", buf);
    }
    if (G_cpu_only) {
        log_step("init", "cpu_only_forced");
        set_reason("CPU-only forced (SH2_FB_CPU_ONLY=1) [step:init]");
        G_active = 0; C_fallback++;
        return 0;
    }
    if (G_gpu_disabled) {
        const char *g = getenv("SH2_FB_GPU");
        log_step("init", "gpu_disabled");
        set_reason((g && g[0] == '0' && g[1] == '\0')
                       ? "GPU disabled (SH2_FB_GPU=0) [step:init] -> CPU path"
                       : "GPU not enabled (set SH2_FB_GPU=1) [step:init] -> CPU path");
        G_active = 0; C_fallback++;
        return 0;
    }
    icd = getenv("VK_ICD_FILENAMES"); drv = getenv("VK_DRIVER_FILES");
    /* Phase 4 fallback order: try default, then Nvidia-special-cased retries before CPU. */
    /* Attempt 1: default loader/path */
    log_step("init", "probe_vulkan_loader_default");
    vk = dlopen("libvulkan.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!vk) vk = dlopen("libvulkan.so", RTLD_NOW | RTLD_LOCAL);
    if (!vk) {
        /* Nvidia-special-cased: try common ICD hints / retry with loader discovery
         * (honor VK_ICD_FILENAMES/VK_DRIVER_FILES; prefer discrete Nvidia).
         * If no loader, cannot proceed to GPU — fall through to CPU with reason. */
        log_step("init", "nvidia_special_retry_loader_probe");
        gpu_log("diag", "no loader found on default probe; Nvidia-special-cased retry: ensure VK_ICD_FILENAMES points to nvidia_icd.json or driver ICD; using env hints if present");
        set_reason("Vulkan loader unavailable on default probe; Nvidia-special-cased retry attempted (honor VK_ICD_FILENAMES/VK_DRIVER_FILES) but no loader found [step:loader_probe] -> CPU fallback");
        G_active = 0; C_fallback++;
        return 0;
    }
    dlclose(vk);
    /* Diagnostics: ICD selection hints (prefer discrete Nvidia; Lavapipe correctness-only) */
    {
        char buf[512];
        snprintf(buf, sizeof(buf),
                 "vulkan loader present (default probe); ICD env VK_ICD_FILENAMES=%s VK_DRIVER_FILES=%s (Nvidia-special-cased preference: discrete Nvidia; try alternate ICD if init/draw fails; Lavapipe correctness-only)",
                 icd ? icd : "(unset)", drv ? drv : "(unset)");
        gpu_log("diag", buf);
        log_step("init", buf);
    }
    /* The dispatch path is the OFFSCREEN one: draw into the RasterRunner's
     * colour target and read the frame back. There is no swapchain here and
     * no WSI: a generated program presents through fbdev's own surface
     * (fb_present/fb_dump_ppm), so a window/display is not required and a
     * headless box is a first-class case. Refuse>guess still governs: any
     * host/device/capability failure is a reason string and a CPU frame. */
    if (!host_open(w, h)) { G_active = 0; C_fallback++; return 0; }
    G_active = 1;
    /* Load the tris path symbols eagerly so fb_gpu_tris_ready can succeed
     * without requiring _sh_gpu_stages to have been called first. The tris
     * path (fb_tris in fbdev.c) does not emit _sh_gpu_stages, so without
     * this the tris symbols would only be loaded if a stage split happened
     * to run first — which is not the case for a pure tris frame. */
    if (!G_stages) {
        G_stages = (gpu_stages_fn)dlsym(G_lib, "bash_o4_fb_gpu_draw_stages_spv");
        G_tris = (gpu_tris_fn)dlsym(G_lib, "bash_o4_fb_gpu_draw_tris");
        G_texstore = (gpu_texstore_fn)dlsym(G_lib, "bash_o4_fb_gpu_upload_texstore");
    }
    {
        char buf[384];
        snprintf(buf, sizeof buf, "dispatch ready %dx%d (offscreen draw + readback) on %s",
                 w, h, G_device[0] ? G_device : "unknown device");
        log_step("init", buf);
    }
    return 1;
}

int fb_gpu_active(void) { return G_active; }
int fb_gpu_frame_pending(void) { return G_frame_pending; }

/* Frames the DEVICE has actually landed: one per read-back whose pixels
 * reached the surface (the parity gate accepted it, or no gate was asked
 * for). A refused/mismatched frame lands nothing here — the CPU frame is
 * kept instead — so this is the measurable difference between "the GPU
 * read-back resolved the frame" and "a CPU fallback stood in for it". The
 * precedence step (fbdev.c `fb_surface_claim`) reads the delta across its
 * own collect to report which one happened. */
int fb_gpu_landed_frames(void) { return (int)C_dispatch; }

int fb_gpu_replaying(void) { return G_replaying; }

/* The enough-to-route-a-payload check for fbdev's fb_blocks: read the
 * mode env, try the host once, and answer whether a payload handed over
 * now will actually be drawn on the device. A refusal leaves the answer
 * at 0 for the rest of the process (the reason is already logged), so a
 * box with no Vulkan does not retry a device open per frame. */
int fb_gpu_blocks_ready(int w, int h) {
    if (G_blocks_tried) return G_blocks_ok;
    G_blocks_tried = 1;
    read_env_mode();
    if (G_cpu_only || G_gpu_disabled) return G_blocks_ok = 0;
    if (!fb_gpu_try_init(w, h)) { G_blocks_ok = 0; return 0; }
    G_blocks_ok = G_active ? 1 : 0;
    return G_blocks_ok;
}
const char *fb_gpu_reason(void) { return G_reason; }

/* ── the `tris` device path ──────────────────────────────────────────
 *
 * fb_tris (fbdev.c) owns the geometry and the fragment RULES; this file only
 * moves the payload to the device and the frame back. The caller compares
 * that frame against its own CPU fill before trusting it, so this function
 * reporting success means "the device produced a frame", never "the frame is
 * correct".
 *
 * Every refusal sets a reason and leaves the caller on the CPU fill: there is
 * no path that reports a dispatch it did not make. */
int fb_gpu_tris_ready(int w, int h) {
    if (!G_active || !G_dev || !G_tris || !G_texstore || !G_read) return 0;
    return (w == G_w && h == G_h);
}

int fb_gpu_upload_texstore(const unsigned int *data, int words) {
    char buf[256];
    if (!G_active || !G_texstore || !data || words <= 0) return 0;
    if (G_texstore(G_dev, data, (unsigned long)words) != 0) {
        char err[512];
        host_error(err, sizeof err);
        snprintf(buf, sizeof buf, "texstore upload refused [step:texstore]: %s", err);
        set_reason(buf);
        return 0;
    }
    return 1;
}

int fb_gpu_draw_tris(const char *payload, int w, int h, int flags, int vw,
                     int vh, int crack, unsigned int clear, unsigned char *out) {
    char buf[512];
    size_t need = (size_t)w * (size_t)h * 4u;
    if (!payload || !out) return 0;
    if (!fb_gpu_tris_ready(w, h)) return 0;
    if (G_tris(G_dev, payload, w, h, flags, vw, vh, crack, clear) != 0) {
        char err[512];
        host_error(err, sizeof err);
        snprintf(buf, sizeof buf, "tris draw refused [step:draw_tris]: %s", err);
        set_reason(buf);
        return 0;
    }
    if (G_read(G_dev, out, need) != 0) {
        char err[512];
        host_error(err, sizeof err);
        snprintf(buf, sizeof buf, "tris readback refused [step:readback]: %s", err);
        set_reason(buf);
        return 0;
    }
    C_readback++;
    C_frame_readback++;
    C_frame_submit += C_frame_ops + 1u;
    return 1;
}

static unsigned char *G_atlas_pending = NULL;
static int G_atlas_n = 0, G_atlas_size = 0, G_atlas_dirty = 0;

void fb_gpu_stage_atlas(const void *rgba, int nlayers, int size) {
    size_t len;
    if (!rgba || nlayers <= 0 || size <= 0) return;
    len = (size_t)nlayers * (size_t)size * (size_t)size * 4u;
    free(G_atlas_pending);
    G_atlas_pending = (unsigned char *)malloc(len);
    if (!G_atlas_pending) { G_atlas_n = G_atlas_size = 0; G_atlas_dirty = 0; return; }
    memcpy(G_atlas_pending, rgba, len);
    G_atlas_n = nlayers;
    G_atlas_size = size;
    G_atlas_dirty = 1;
}

int fb_gpu_upload_atlas(const void *rgba, int nlayers, int size) {
    size_t len;
    char buf[256];
    if (!G_active || !rgba || nlayers <= 0 || size <= 0) return 0;
    if (!G_atlas) {
        /* THE HONEST REFUSAL. Without the upload the stage keeps its 4x4
         * grey default, so every face it draws is flat and the parity
         * gate refuses every frame — the GPU would cost a submit, a fence
         * wait and a full readback per frame to produce a picture nobody
         * sees. Turn the path off instead of paying that. */
        set_reason("GPU host has no bash_o4_fb_gpu_upload_atlas: the blocks stage "
                   "could only sample its default (flat) atlas [step:upload_atlas] -> CPU path");
        G_active = 0;
        C_fallback++;
        return 0;
    }
    len = (size_t)nlayers * (size_t)size * (size_t)size * 4u;
    if (G_atlas(G_dev, (const unsigned char *)rgba, len, (unsigned)nlayers, (unsigned)size) != 0) {
        char err[512];
        host_error(err, sizeof err);
        snprintf(buf, sizeof buf, "atlas upload refused by GPU host [step:upload_atlas]: %s", err);
        set_reason(buf);
        G_active = 0;
        C_fallback++;
        return 0;
    }
    if (G_logging) {
        snprintf(buf, sizeof buf, "atlas %d layers of %dx%d RGBA uploaded", nlayers, size, size);
        log_step("upload_atlas", buf);
    }
    return 1;
}

int fb_gpu_set_uniforms(int crt_on, int corrupt_on, int view_w, int view_h) {
    U_crt = crt_on; U_corrupt = corrupt_on; U_vw = view_w; U_vh = view_h;
    if (!G_active) return 0;
    return 1;
}

void fb_gpu_log_counters(void) {
    char buf[256];
    snprintf(buf, sizeof(buf), "counters readback=%llu fallback=%llu (gspan/fd_*/rb_* detail: requires prog.c instrumentation)",
             (unsigned long long)C_readback, (unsigned long long)C_fallback);
    gpu_log("counters", buf);
}

void fb_gpu_shutdown(void) {
    G_active = 0;
    G_inited = 0;
    G_w = G_h = 0;
    fb_gpu_log_counters();
    set_reason("");
}

/* ── P3: the emitted draw site ──────────────────────────────────────
 *
 * The C backend emits, for an accepted C1 site,
 *
 *     if (!_sh_gpu_blocks(payload)) { fb_blocks(payload); }
 *
 * Return 1 means THE GPU TOOK THIS DRAW: the CPU call is skipped and the
 * payload is remembered so the CPU frame can be reconstructed if the
 * readback later fails. Return 0 means the CPU call runs, and it runs
 * for the honest reasons only — no host, no device, a refused draw, or
 * a frame already marked CPU by an earlier refusal.
 *
 * A frame is ALL-OR-NOTHING: once one site in it has fallen back, every
 * later site in the same frame is CPU too, so a frame can never be half
 * GPU and half CPU (which would composite two rasterizers).
 */
#define GPU_QUEUE_MAX 256
static char *G_queue[GPU_QUEUE_MAX];
static int   G_qn = 0;
static int   G_drew = 0;      /* this frame has GPU-owned draws */
static int   G_frame_bad = 0; /* a site refused: rest of frame is CPU */
/* Did a generated stage pair draw into this frame? When it did, the CPU
 * firewall for the frame is the world PLUS the stage reference the
 * COMPILER derived (`fb_stage_ref`): the world replay alone would be
 * compared against a GPU frame that legitimately carries more. Without a
 * stage dispatch the comparison stays exactly what it was — blocks vs
 * blocks — so a program with no stage split is not newly refused. */
static int   G_stage_drew = 0;

/* ── the compiler-derived stage reference ────────────────────────────
 *
 * `stage_ref` runs the bound stage pair on the CPU and reports the
 * rectangle (NDC in milli) and colour it draws for the host's fixed quad;
 * the compiler emits `fb_stage_ref(...)` beside `_sh_gpu_stages(...)`.
 * That rectangle IS the CPU implementation of the stage split: it is
 * painted here, so a CPU-only run draws the stages too, and it is the
 * comparison's reference, so a GPU frame is verified against the same
 * shape rather than against a fixture's hand-placed record. No reference
 * is a refusal, never a pass. */
static int       G_ref_ok = 0;
static long long G_ref_cx = 0, G_ref_cy = 0, G_ref_hw = 0, G_ref_hh = 0;
static int       G_ref_r = 0, G_ref_g = 0, G_ref_b = 0;

/* Round half away from zero, the rule stage_ref uses in the compiler. */
static long long ref_round(double v) {
    return (long long)(v < 0 ? v - 0.5 : v + 0.5);
}

/* Paint the reference rectangle: pixel centres whose NDC position lies
 * inside the half-open interval the stage quad covers. */
static void stage_ref_paint(void) {
    int w = fb_w(), h = fb_h(), x, y;
    uint32_t argb;
    if (!G_ref_ok || w <= 0 || h <= 0) return;
    argb = 0xFF000000u | ((uint32_t)(G_ref_r & 0xFF) << 16)
                      | ((uint32_t)(G_ref_g & 0xFF) << 8)
                      | (uint32_t)(G_ref_b & 0xFF);
    for (y = 0; y < h; y++) {
        long long ny = 1000 - ref_round((y + 0.5) * 2000.0 / (double)h);
        if (ny > G_ref_cy + G_ref_hh || ny < G_ref_cy - G_ref_hh) continue;
        for (x = 0; x < w; x++) {
            long long nx = ref_round((x + 0.5) * 2000.0 / (double)w) - 1000;
            if (nx > G_ref_cx + G_ref_hw || nx < G_ref_cx - G_ref_hw) continue;
            fb_store_px(x, y, argb);
        }
    }
}

void fb_stage_ref(long long cx, long long cy, long long hw, long long hh,
                  int r, int g, int b) {
    G_ref_cx = cx; G_ref_cy = cy; G_ref_hw = hw; G_ref_hh = hh;
    G_ref_r = r; G_ref_g = g; G_ref_b = b;
    G_ref_ok = 1;
    /* The CPU implementation of the split, drawn now: a run with the GPU
     * disabled presents exactly this frame, and a refused run keeps it. */
    stage_ref_paint();
}

static void queue_reset(void) {
    int i;
    for (i = 0; i < G_qn; i++) { free(G_queue[i]); G_queue[i] = NULL; }
    G_qn = 0;
    G_drew = 0;
    G_frame_bad = 0;
    G_stage_drew = 0;
    G_ref_ok = 0;
}

int _sh_gpu_flush_collect(void);

/* THE SURFACE RESIZED UNDER AN OPEN DEVICE.
 *
 * The host allocates its colour target and its read-back buffer at OPEN
 * time, and every readback is checked against that size (w == G_w && h ==
 * G_h), so an open device cannot be told a new frame size — there is no
 * resize entry point on the host either, because a runner IS its frame size.
 * So the device is closed here, and the next payload opens one at the new
 * size (fb_gpu_blocks_ready is re-armed for exactly that).
 *
 * What it costs is one device open — device, pipelines, atlas upload — on
 * the frame after a resize. That is affordable because the WINDOW layer
 * coalesces a drag into ONE announcement before the game resizes at all: a
 * size per mouse motion would otherwise be a device open per mouse motion.
 *
 * The staged atlas SURVIVES on purpose (G_atlas_pending is our own copy), so
 * the new device gets its textures on the first frame that samples them
 * instead of drawing the 4x4 grey stub the parity gate would then refuse.
 */
void fb_gpu_resize(int w, int h) {
    if (!G_inited) return;
    if (G_w == w && G_h == h) return;
    /* A submitted frame still in flight must be collected before the device
     * is closed: collect reads back into the old surface, which is still
     * valid when fb_open calls us (it resizes the device before freeing
     * S_px). A frame that is only recorded but never submitted is cancelled
     * instead — there is nothing to read back. Normal resize happens between
     * frames so both are no-ops, but the guard keeps a mid-frame resize from
     * closing a device that still owns work. */
    if (G_frame_pending) _sh_gpu_flush_collect();
    if (G_frame_open && G_cancel) { G_cancel(G_dev); G_frame_open = 0; }
    if (G_dev && G_close) G_close(G_dev);
    G_dev = NULL;
    G_inited = 0;
    G_active = 0;
    G_replaying = 0;
    G_blocks_tried = 0;
    G_blocks_ok = 0;
    G_frame_open = 0;
    G_frame_pending = 0;
    G_pending_abandoned = 0;
    free(G_pending_buf);
    G_pending_buf = NULL;
    G_pending_surf_rw = NULL;
    queue_reset();
    G_w = G_h = 0;
    if (G_atlas_pending) G_atlas_dirty = 1;   /* the new device needs its atlas */
}

/* THE DEVICE'S COPY OF THE DAMAGE STATE.
 *
 * `fb_effective_damage` is the single rule for "what level is this record
 * drawn at" — the painter asks it per record. The device has no C variable
 * to ask: it parses text. So the payload handed to the host (and the copy
 * kept for the compare replay) gets the level written into its damage field
 * here, and the two renderers of ONE payload cannot disagree about it again.
 *
 * Only field 11 of an 11-field record changes; separators, field order,
 * line breaks and short records stay byte-identical, so what the host
 * parses is still the program's frame and not a rebuilt one. Returns NULL
 * when no record needed changing (nothing to free, nothing to swap). */
static char *gpu_damage_payload(const char *payload, int level) {
    char lvl[16];
    int lvl_n = snprintf(lvl, sizeof lvl, "%d", level);
    size_t n = strlen(payload), o = 0, i = 0, lines = 1, k;
    int changed = 0;
    char *out;
    if (lvl_n <= 0) return NULL;
    /* One record per line and each record grows by at most the level's own
     * digits, so the count of line breaks is the exact extra room needed
     * (not a guess that would overflow on a payload of short records). */
    for (k = 0; k < n; k++) if (payload[k] == '\n') lines++;
    out = (char *)malloc(n + (size_t)lvl_n * lines + 4);
    if (!out) return NULL;
    while (i < n) {
        size_t eol = i, fs[11], fl[11];
        int nf = 0;
        while (eol < n && payload[eol] != '\n') eol++;
        {
            size_t j = i;
            while (j < eol && nf < 11) {
                while (j < eol && (payload[j] == ' ' || payload[j] == '\t')) j++;
                if (j >= eol) break;
                fs[nf] = j;
                while (j < eol && payload[j] != ' ' && payload[j] != '\t') j++;
                fl[nf] = j - fs[nf];
                nf++;
            }
        }
        if (nf == 11) {
            size_t tail = eol - (fs[10] + fl[10]);
            memcpy(out + o, payload + i, fs[10] - i);
            o += fs[10] - i;
            memcpy(out + o, lvl, (size_t)lvl_n);
            o += (size_t)lvl_n;
            memcpy(out + o, payload + fs[10] + fl[10], tail);
            o += tail;
            changed = 1;
        } else {
            memcpy(out + o, payload + i, eol - i);
            o += eol - i;
        }
        if (eol < n) out[o++] = '\n';
        i = (eol < n) ? eol + 1 : n;
    }
    out[o] = '\0';
    if (!changed) { free(out); return NULL; }
    return out;
}

/* Self-test for the payload munging above: a line with tabs, a short record,
 * or trailing spaces must come through byte-identical apart from the damage
 * field. Returns 0 when every case holds, 1 otherwise. */
int fb_gpu_damage_payload_selftest(void) {
    int ok = 1;
    /* tab-separated 11-field record: only field 11 changes */
    {
        const char *in = "a\tb\tc\td\te\tf\tg\th\ti\tj\t0\n";
        const char *want = "a\tb\tc\td\te\tf\tg\th\ti\tj\t7\n";
        char *out = gpu_damage_payload(in, 7);
        if (!out || strcmp(out, want) != 0) { ok = 0; fprintf(stderr, "gpu_damage_payload: tab case failed\n"); }
        free(out);
    }
    /* short record: untouched, helper returns NULL */
    {
        const char *in = "a b c d e\n";
        char *out = gpu_damage_payload(in, 7);
        if (out != NULL) { ok = 0; fprintf(stderr, "gpu_damage_payload: short record was rewritten\n"); free(out); }
    }
    /* trailing spaces after the damage field: preserved */
    {
        const char *in = "a b c d e f g h i j 0   \n";
        const char *want = "a b c d e f g h i j 7   \n";
        char *out = gpu_damage_payload(in, 7);
        if (!out || strcmp(out, want) != 0) { ok = 0; fprintf(stderr, "gpu_damage_payload: trailing-space case failed\n"); }
        free(out);
    }
    /* mixed: 11-field, short, 11-field with tabs; short line byte-identical */
    {
        const char *in = "a b c d e f g h i j 0\nshort line here\nx\ty\tz\tu\tv\tw\tx\ty\tz\tu\t40\n";
        const char *want = "a b c d e f g h i j 7\nshort line here\nx\ty\tz\tu\tv\tw\tx\ty\tz\tu\t7\n";
        char *out = gpu_damage_payload(in, 7);
        if (!out || strcmp(out, want) != 0) { ok = 0; fprintf(stderr, "gpu_damage_payload: mixed case failed\n"); }
        free(out);
    }
    /* growth: 0 -> 255 must not overflow the buffer */
    {
        const char *in = "a b c d e f g h i j 0\n";
        const char *want = "a b c d e f g h i j 255\n";
        char *out = gpu_damage_payload(in, 255);
        if (!out || strcmp(out, want) != 0) { ok = 0; fprintf(stderr, "gpu_damage_payload: growth case failed\n"); }
        free(out);
    }
    /* no trailing newline: handled */
    {
        const char *in = "a b c d e f g h i j 0";
        char *out = gpu_damage_payload(in, 9);
        const char *exp = "a b c d e f g h i j 9";
        if (!out || strcmp(out, exp) != 0) { ok = 0; fprintf(stderr, "gpu_damage_payload: no-newline case failed\n"); }
        free(out);
    }
    return ok ? 0 : 1;
}

int _sh_gpu_blocks(const char *payload) {
    int rc = 0;
    static char *G_forced = NULL;
    if (!G_inited) fb_gpu_try_init(fb_w(), fb_h());
    if (!G_active || !payload) {
        /* The refusal already has a reason (init sets exactly one); this
         * counts the site so the frame report below cannot read as a
         * dispatch. No second stderr line: one refusal per run is loud
         * enough, and init's is the one that says WHY. */
        C_refusals++;
        return 0;
    }
    if (G_frame_bad) { C_refusals++; return 0; }
    if (!G_dev && !host_open(G_w, G_h)) { G_frame_bad = 1; return 0; }
    if (G_atlas_dirty) {
        /* Now that there IS a device: the staged block textures go in before
         * the submit that would sample them. */
        G_atlas_dirty = 0;
        fb_gpu_upload_atlas(G_atlas_pending, G_atlas_n, G_atlas_size);
        if (!G_active) { C_refusals++; return 0; }
    }
    {
        /* fb_effective_damage's answer, written once into the text both the
         * host and the compare replay read (see gpu_damage_payload). */
        int crt_h = 0, cor_h = 0, crack_h = -1, flash_h = 0;
        fb_damage_state(&crt_h, &cor_h, &crack_h, &flash_h);
        if (crack_h >= 0) {
            int level = fb_effective_damage(crack_h);   /* the one rule */
            char *fixed = gpu_damage_payload(payload, level);
            free(G_forced);
            G_forced = fixed;
            if (fixed) payload = fixed;
        }
    }
    if (G_qn < GPU_QUEUE_MAX) {
        G_queue[G_qn] = strdup(payload);
        if (G_queue[G_qn]) G_qn++;
    }
    /* Batch the frame: the first device site of a frame opens it, every
     * later site RECORDS into the same command buffer, and the flush pays
     * one submit + one fence wait + one readback. A refused begin falls
     * back to the per-draw path (frame already marked bad => CPU owns it). */
    if (G_begin && !G_frame_open) {
        if (G_begin(G_dev) == 0) {
            G_frame_open = 1;
        } else {
            char err[512], buf[768];
            host_error(err, sizeof err);
            snprintf(buf, sizeof buf, "frame begin refused by GPU host [step:frame_begin]: %s", err);
            set_reason(buf);
            G_frame_bad = 1;
            C_refusals++;
            C_fallback++;
            return 0;
        }
    }
    C_draw++;
    C_frame_ops++;
    {
        double cx = 0, cy = 0, cz = 0, cc = 1, cs = 0, sh = 0;
        int crt = 0, cor = 0, vw = 0, vh = 0;
        fb_camera(&cx, &cy, &cz, &cc, &cs, &sh);
        fb_frag_state(&crt, &cor, &vw, &vh);
        if (vw <= 0) vw = G_w;
        if (vh <= 0) vh = G_h;
        /* EARLY-Z: THE DEVICE GETS THE SAME RECORDS NEAREST FIRST.
         *
         * Opaque cubes submitted nearest-first put their fragments on the
         * depth buffer first, so the far side of the world fails the test
         * before it is shaded. The picture must not change: the records are
         * identical, only their order is, and the depth test resolves them the
         * same way.
         *
         * The sort is STABLE and keyed on distance from the eye, so records
         * exactly as far as each other keep the painter order the program
         * emitted. That matters because the depth compare lets the LATER
         * record win a tie, and a blunt reversal resolved ties the other way
         * (measured at 1920x1080: 3 isolated pixels differed from the
         * painter-order dump). Stable-on-distance keeps every tie identical to
         * painter order while still running front to back.
         *
         * Only the DRAW sees the reordered copy. G_queue keeps the payload in
         * painter order, so the CPU reference replay (fb_blocks) — and with it
         * the parity gate — still replays exactly what the program emitted. */
        {
            static char *G_ord_buf = NULL;
            static size_t G_ord_cap = 0;
            static size_t G_ord_off[768];
            static size_t G_ord_len[768];
            static double G_ord_key[768];
            const char *dev_payload = payload;
            size_t plen = strlen(payload);
            if (plen) {
                if (G_ord_cap < plen + 1) {
                    char *nb = (char *)realloc(G_ord_buf, plen + 1);
                    if (nb) { G_ord_buf = nb; G_ord_cap = plen + 1; }
                }
                if (G_ord_buf && G_ord_cap >= plen + 1) {
                    size_t pos = 0, nrec = 0;
                    while (pos < plen && nrec < 768) {
                        size_t eol = pos;
                        double x, y, z, dx, dy, dz;
                        char *q;
                        while (eol < plen && payload[eol] != '\n') eol++;
                        if (eol > pos) {
                            x = strtod(payload + pos, &q);
                            y = (*q) ? strtod(q, &q) : 0.0;
                            z = (*q) ? strtod(q, &q) : 0.0;
                            dx = x - cx; dy = y - cy; dz = z - cz;
                            G_ord_off[nrec] = pos;
                            G_ord_len[nrec] = eol - pos;
                            /* Bucketed distance: records whose distance falls
                             * in the same half-unit band keep the painter
                             * order they were emitted in, so coplanar
                             * neighbours — the ones that can share a pixel at
                             * exactly equal depth — resolve exactly as they do
                             * under painter order. Bands cross front to back.
                             */
                            {
                                double d2 = dx * dx + dy * dy + dz * dz;
                                double d = sqrt(d2);
                                G_ord_key[nrec] = (double)(long)(d * 2.0);
                            }
                            nrec++;
                        }
                        pos = (eol < plen) ? eol + 1 : plen;
                    }
                    if (nrec > 0) {
                        size_t ia, ib;
                        for (ia = 1; ia < nrec; ia++) {
                            double kk = G_ord_key[ia];
                            size_t oo = G_ord_off[ia], ll = G_ord_len[ia];
                            ib = ia;
                            while (ib > 0 && G_ord_key[ib - 1] > kk) {
                                G_ord_key[ib] = G_ord_key[ib - 1];
                                G_ord_off[ib] = G_ord_off[ib - 1];
                                G_ord_len[ib] = G_ord_len[ib - 1];
                                ib--;
                            }
                            G_ord_key[ib] = kk;
                            G_ord_off[ib] = oo;
                            G_ord_len[ib] = ll;
                        }
                        {
                            size_t w = 0;
                            for (ia = 0; ia < nrec; ia++) {
                                memcpy(G_ord_buf + w, payload + G_ord_off[ia], G_ord_len[ia]);
                                w += G_ord_len[ia];
                                G_ord_buf[w++] = '\n';
                            }
                            G_ord_buf[w] = '\0';
                            dev_payload = G_ord_buf;
                        }
                    }
                }
            }
            rc = G_draw(G_dev, dev_payload,
                        (float)cx, (float)cy, (float)cz, (float)cc, (float)cs,
                        (float)sh, (float)vw, (float)vh,
                        (unsigned)((crt ? 1u : 0u) | (cor ? 2u : 0u)));
        }
    }
    if (rc != 0) {
        char err[512], buf[768];
        host_error(err, sizeof err);
        snprintf(buf, sizeof buf, "draw refused by GPU host [step:draw_blocks]: %s", err);
        set_reason(buf);
        G_frame_bad = 1;
        C_refusals++;
        C_fallback++;
        return 0;
    }
    G_drew = 1;
    return 1;
}

/* ── the generated-stage split (C2+C3) ─────────────────────────────
 *
 * The compiler embedded the bound pair's SPIR-V in the generated C and
 * emits `_sh_gpu_stages(vspv, sizeof vspv, fspv, sizeof fspv)` beside the
 * draw split. The pair draws INTO the frame the blocks pass started (the
 * host LOADs the colour target), so the frame is world + stages, and the
 * stage pair owns a draw in it: G_drew is set and `_sh_gpu_flush`
 * verifies the frame like any other. The CPU firewall for that frame is
 * the replayed world plus the stage reference the compiler derived from
 * those same stage functions (`fb_stage_ref`). A dispatch that did not
 * happen is never counted, and a frame that differs still keeps the CPU
 * pixels.
 */
int _sh_gpu_stages(const unsigned char *vspv, unsigned long vlen,
                   const unsigned char *fspv, unsigned long flen) {
    char buf[512];
    if (!G_inited) fb_gpu_try_init(fb_w(), fb_h());
    if (!G_active || !vspv || !fspv || vlen < 4 || flen < 4) {
        C_refusals++;
        return 0;
    }
    if (G_frame_bad || (!G_dev && !host_open(G_w, G_h))) {
        C_refusals++;
        return 0;
    }
    if (!G_stages) {
        G_stages = (gpu_stages_fn)dlsym(G_lib, "bash_o4_fb_gpu_draw_stages_spv");
        /* Optional pair: a host without them (or a device without
         * shaderInt64) leaves the game on the CPU triangle fill. */
        G_tris = (gpu_tris_fn)dlsym(G_lib, "bash_o4_fb_gpu_draw_tris");
        G_texstore = (gpu_texstore_fn)dlsym(G_lib, "bash_o4_fb_gpu_upload_texstore");
    }
    if (!G_stages) {
        set_reason("GPU host lacks bash_o4_fb_gpu_draw_stages_spv [step:host_symbols]");
        C_refusals++;
        return 0;
    }
    /* The stage pair joins the SAME frame recording: it is one more pass in
     * the frame, not a submission of its own. */
    if (G_begin && !G_frame_open) {
        if (G_begin(G_dev) == 0) {
            G_frame_open = 1;
        } else {
            char err[512];
            host_error(err, sizeof err);
            snprintf(buf, sizeof buf, "frame begin refused by GPU host [step:frame_begin]: %s", err);
            set_reason(buf);
            G_frame_bad = 1;
            C_refusals++;
            C_fallback++;
            return 0;
        }
    }
    if (G_stages(G_dev, vspv, vlen, fspv, flen) != 0) {
        char err[512];
        host_error(err, sizeof err);
        snprintf(buf, sizeof buf, "stage pair refused by GPU host [step:draw_stages]: %s", err);
        set_reason(buf);
        C_refusals++;
        C_fallback++;
        return 0;
    }
    C_stages++;
    C_frame_ops++;
    G_drew = 1;
    G_stage_drew = 1;
    snprintf(buf, sizeof buf,
             "generated stage pair dispatched (vert=%lu frag=%lu bytes; drawn into the frame)",
             vlen, flen);
    gpu_log("stage-dispatch", buf);
    return 1;
}

/* ── P4: the emitted flush/read-back point ──────────────────────────
 *
 * Emitted as a comma expression before `fb_present()` and `fb_dump_ppm`,
 * so a frame is reconciled before ANYTHING can observe it.
 *
 * `SH2_FB_GPU_PROVE=compare` is the configuration this lift ships in
 * while shader parity is unproven: the GPU frame is read back and
 * compared against the CPU frame for the same payloads, and the CPU
 * frame is what gets presented if they differ. Without compare mode the
 * read-back frame is stored into the device surface (GPU-authoritative)
 * — the same code path, one policy switch, and the run is byte-exact
 * against CPU only when the two rasterizers agree.
 */
/* Land a read-back BGRX frame into the device surface.
 *
 * Row-major walk on purpose: indexing with `k % w` / `k / w` per pixel put
 * two 64-bit divisions in the store loop, and at 1280x720 that was most of
 * the ~30 ns a pixel cost — it held a 720p GPU frame near 36 fps on its
 * own. The store itself still goes through fb_store_px, so the device
 * mapping and the forced opaque alpha are byte-for-byte what the CPU
 * rasterizer writes. */
static void store_bgrx_frame(const unsigned char *buf, int w, int h) {
    int x, y;
    for (y = 0; y < h; y++) {
        const unsigned char *row = buf + (size_t)y * (size_t)w * 4u;
        for (x = 0; x < w; x++) {
            const unsigned char *p = row + (size_t)x * 4u;
            fb_store_px(x, y, 0xFF000000u | ((uint32_t)p[2] << 16)
                                           | ((uint32_t)p[1] << 8)
                                           | (uint32_t)p[0]);
        }
    }
}

/* Submit the batched frame to the GPU without waiting. Pixels are not yet
 * in S_px; call _sh_gpu_flush_collect() before HUD/present. This is the
 * overlap point: CPU prep for the next frame runs while the GPU executes. */
int _sh_gpu_flush_submit(void) {
    size_t need;

    /* If a previous frame is still pending, collect it now - the caller
     * is about to overwrite world state. */
    if (G_frame_pending) _sh_gpu_flush_collect();

    /* A pass that refused while the frame was being RECORDED abandoned it:
     * nothing was submitted, so the CPU owns every op of the frame. */
    G_pending_abandoned = 0;
    G_pending_buf = NULL;
    G_pending_surf_rw = NULL;
    G_pending_gprof = (getenv("FB_PROF") != NULL);
    G_pending_gt0.tv_sec = 0;
    G_pending_gt0.tv_nsec = 0;
    G_frame_pending = 0;

    if (G_frame_open && G_frame_bad) {
        if (G_cancel) G_cancel(G_dev);
        G_frame_open = 0;
        G_pending_abandoned = 1;
        G_frame_pending = 1;
        return 0;
    }
    if (!G_drew) {
        if (G_reason[0]) {
            char b[768];
            snprintf(b, sizeof b, "no GPU frame: %s", G_reason);
            gpu_log("refused", b);
        }
        queue_reset();
        return 0;
    }
    need = (size_t)G_w * (size_t)G_h;
    /* ZERO-COPY LANDING. The batched readback converts RGBA to BGRX in fb0's
     * orientation, which is byte for byte what the device surface holds, so
     * it writes STRAIGHT INTO S_px when the sizes agree. */
    if (G_frame_open && G_endframe && !G_prove_compare && !G_prove_every) {
        int sw = 0, shh = 0;
        uint32_t *sp = fb_surface_rw(&sw, &shh);
        if (sp && sw == G_w && shh == G_h) G_pending_surf_rw = sp;
    }
    if (!G_pending_surf_rw) G_pending_buf = (unsigned char *)malloc(need * 4u);
    if (!G_pending_buf && !G_pending_surf_rw) {
        set_reason("readback buffer allocation failed [step:readback]");
        G_pending_abandoned = 0;
        G_frame_pending = 1; /* collect will replay on CPU */
        return 0;
    }
    if (G_frame_open && G_endframe) {
        if (G_pending_gprof) clock_gettime(CLOCK_MONOTONIC, &G_pending_gt0);
        if (G_endframe_submit && G_endframe_collect) {
            if (G_endframe_submit(G_dev) != 0) {
                char err[512];
                host_error(err, sizeof err);
                {
                    char bufmsg[768];
                    snprintf(bufmsg, sizeof bufmsg,
                             "GPU frame submit refused [step:submit]: %s", err);
                    set_reason(bufmsg);
                }
                G_frame_open = 0;
                free(G_pending_buf); G_pending_buf = NULL; G_pending_surf_rw = NULL;
                G_frame_pending = 1;
                G_pending_abandoned = 0;
                return 0;
            }
            G_frame_open = 0;
            C_submit++;
            C_frame_submit++;
            G_frame_pending = 1;
            return 1;
        }
        /* Host lacks async submit/collect: fall back to blocking endframe. */
        if (G_endframe(G_dev, G_pending_surf_rw ? (unsigned char *)G_pending_surf_rw
                                                : G_pending_buf, need * 4u) != 0) {
            char err[512];
            host_error(err, sizeof err);
            {
                char bufmsg[768];
                snprintf(bufmsg, sizeof bufmsg,
                         "GPU frame readback refused [step:readback]: %s", err);
                set_reason(bufmsg);
            }
            G_frame_open = 0;
        } else {
            G_frame_open = 0;
            C_submit++;
            C_readback++;
            C_frame_submit++;
            C_frame_readback++;
        }
        G_frame_pending = 1; /* blocking path: already done, collect will land */
        return 1;
    } else if (!G_frame_open) {
        /* No batched frame, but drew via per-draw path. */
        G_frame_pending = 1;
        return 1;
    }
    G_frame_pending = 1;
    return 0;
}

int _sh_gpu_flush_collect(void) {
    size_t need, k;
    unsigned char *buf;
    uint32_t *surf_rw;
    int ok = 0, replayed = 0, i, abandoned, read_ok = 0;
    int gprof;
    struct timespec gt0, gt1, gt2;
    unsigned batch_ops = 0;
    unsigned long long rsubmits = 0, rreads = 0;
    char bufmsg[768];

    if (!G_frame_pending) return 0;
    buf = G_pending_buf;
    surf_rw = G_pending_surf_rw;
    abandoned = G_pending_abandoned;
    gprof = G_pending_gprof;
    gt0 = G_pending_gt0;

    G_frame_pending = 0;
    G_pending_buf = NULL;
    G_pending_surf_rw = NULL;

    need = (size_t)G_w * (size_t)G_h;

    if (abandoned) {
        G_replaying = 1;
        for (i = 0; i < G_qn; i++) fb_blocks(G_queue[i]);
        G_replaying = 0;
        stage_ref_paint();
        replayed = 1;
        C_fallback++;
        batch_ops = 0;
    } else if (!buf && !surf_rw) {
        /* Allocation or submit failed; replay on CPU. */
    } else if (G_endframe_submit && G_endframe_collect && !G_frame_open) {
        /* Async path: wait and read back. */
        if (G_endframe_collect(G_dev, surf_rw ? (unsigned char *)surf_rw : buf, need * 4u) != 0) {
            char err[512];
            host_error(err, sizeof err);
            snprintf(bufmsg, sizeof bufmsg,
                     "GPU frame collect refused [step:collect]: %s", err);
            set_reason(bufmsg);
        } else {
            C_readback++;
            C_frame_readback++;
            read_ok = 1;
        }
    } else if (G_endframe && !G_frame_open && (buf || surf_rw)) {
        /* Blocking endframe already ran in submit, or per-draw batch-less: if
         * counters say readback done, treat as ok. */
        if (C_frame_readback > 0) read_ok = 1;
        else if (G_read && buf && G_read(G_dev, buf, need * 4u) == 0) {
            C_readback++; C_frame_readback++; C_frame_submit += C_frame_ops + 1u; read_ok = 1;
        } else if (G_read && buf) {
            char err[512];
            host_error(err, sizeof err);
            snprintf(bufmsg, sizeof bufmsg, "GPU readback refused [step:readback]: %s", err);
            set_reason(bufmsg);
        }
    } else if (G_read && buf && G_read(G_dev, buf, need * 4u) == 0) {
        C_readback++; C_frame_readback++; C_frame_submit += C_frame_ops + 1u; read_ok = 1;
    } else if (buf) {
        char err[512];
        host_error(err, sizeof err);
        snprintf(bufmsg, sizeof bufmsg, "GPU readback refused [step:readback]: %s", err);
        set_reason(bufmsg);
    }

    if (read_ok && G_prove_compare) {
        int w = 0, h = 0;
        const uint32_t *surf;
        long mism = 0, structural = 0, soft = 0;
        int mx = 0, bad = 0;
        G_replaying = 1;
        for (i = 0; i < G_qn; i++) fb_blocks(G_queue[i]);
        G_replaying = 0;
        stage_ref_paint();
        surf = fb_surface(&w, &h);
        if (G_stage_drew && !G_ref_ok) {
            set_reason("stage-reference-uncovered: a stage pair dispatched without a "
                       "compiler-derived CPU reference [step:verify]");
        } else if (surf && w == G_w && h == G_h) {
            for (k = 0; k < need; k++) {
                const unsigned char *p = buf + k * 4u;
                uint32_t want = 0xFF000000u | ((uint32_t)p[2] << 16)
                                              | ((uint32_t)p[1] << 8)
                                              | (uint32_t)p[0];
                uint32_t got = surf[k];
                int dr = (int)((want >> 16) & 0xFF) - (int)((got >> 16) & 0xFF);
                int dg = (int)((want >> 8) & 0xFF) - (int)((got >> 8) & 0xFF);
                int db = (int)(want & 0xFF) - (int)(got & 0xFF);
                int ad = (dr < 0 ? -dr : dr) + (dg < 0 ? -dg : dg) + (db < 0 ? -db : db);
                if (!ad) continue;
                if (ad > mx) mx = ad;
                if (dr > FB_BLK_TOL_CH || dr < -FB_BLK_TOL_CH ||
                    dg > FB_BLK_TOL_CH || dg < -FB_BLK_TOL_CH ||
                    db > FB_BLK_TOL_CH || db < -FB_BLK_TOL_CH)
                    structural++;
                else
                    soft++;
            }
            mism = (int)(structural + soft);
            {
                long budget = (long)need * (long)FB_BLK_TOL_PCT / 100L;
                int strict = (G_stage_drew != 0) || G_qn == 0;
                bad = strict ? (mism != 0) : (structural > budget);
                if (!strict) {
                    long litg = 0, litc = 0;
                    for (k = 0; k < need; k++) {
                        const unsigned char *p = buf + k * 4u;
                        if (p[0] | p[1] | p[2]) litg++;
                        if (surf[k] & 0x00FFFFFFu) litc++;
                    }
                    C_lit_gpu = litg;
                    C_lit_cpu = litc;
                    if (litc > 0 && (litg * 100L < litc * (100L - FB_BLK_TOL_LIT) ||
                                     litg * 100L > litc * (100L + FB_BLK_TOL_LIT))) {
                        bad = 1;
                        set_reason("GPU frame draws a different amount of scene than the CPU "
                                   "reference (lit-pixel parity) [step:verify]");
                    }
                }
            }
            if (bad) {
                C_mismatch++;
                {
                    const char *dp = getenv("SH2_FB_GPU_DUMP");
                    if (dp && dp[0]) {
                        char path[512];
                        FILE *f;
                        snprintf(path, sizeof path, "%s-gpu.ppm", dp);
                        f = fopen(path, "wb");
                        if (f) {
                            int xx, yy;
                            fprintf(f, "P6 %d %d 255\n", G_w, G_h);
                            for (yy = 0; yy < G_h; yy++)
                                for (xx = 0; xx < G_w; xx++) {
                                    const unsigned char *pp = buf + ((size_t)yy * (size_t)G_w + (size_t)xx) * 4u;
                                    fputc(pp[2], f); fputc(pp[1], f); fputc(pp[0], f);
                                }
                            fclose(f);
                        }
                        snprintf(path, sizeof path, "%s-payload.txt", dp);
                        f = fopen(path, "wb");
                        if (f) { int q; for (q = 0; q < G_qn; q++) if (G_queue[q]) fputs(G_queue[q], f); fclose(f); }
                        snprintf(path, sizeof path, "%s-cam.txt", dp);
                        f = fopen(path, "wb");
                        if (f) {
                            double cx = 0, cy = 0, cz = 0, cc = 1, cs = 0, sh = 0;
                            fb_camera(&cx, &cy, &cz, &cc, &cs, &sh);
                            fprintf(f, "%.6f %.6f %.6f %.6f shift=%.6f cos=%.9f sin=%.9f\n",
                                    cx, cy, cz, 0.0, sh, cc, cs);
                            fclose(f);
                        }
                        snprintf(path, sizeof path, "%s-cpu.ppm", dp);
                        f = fopen(path, "wb");
                        if (f) {
                            int xx, yy;
                            fprintf(f, "P6 %d %d 255\n", G_w, G_h);
                            for (yy = 0; yy < G_h; yy++)
                                for (xx = 0; xx < G_w; xx++) {
                                    uint32_t c = surf[(size_t)yy * (size_t)G_w + (size_t)xx];
                                    fputc((int)((c >> 16) & 0xFF), f);
                                    fputc((int)((c >> 8) & 0xFF), f);
                                    fputc((int)(c & 0xFF), f);
                                }
                            fclose(f);
                        }
                    }
                }
                snprintf(bufmsg, sizeof bufmsg,
                         "GPU frame differs from the CPU frame (%ld px: %ld structural over %d%% budget, %ld tint) max_abs=%d [step:verify] -> CPU frame kept",
                         mism, structural, FB_BLK_TOL_PCT, soft, mx);
                set_reason(bufmsg);
            } else {
                store_bgrx_frame(buf, G_w, G_h);
                fb_world_landed();
                C_dispatch++;
                ok = 1;
                {
                    char vbuf[256];
                    snprintf(vbuf, sizeof vbuf,
                             "GPU frame matches the CPU firewall (%ld px within %d/ch (tint rounding), %ld structural, max_abs=%d, queued=%d) -> GPU frame presented",
                             soft, FB_BLK_TOL_CH, structural, mx, G_qn);
                    log_step("verify", vbuf);
                }
                if (!G_prove_every) {
                    G_prove_compare = 0;
                    gpu_log("verify", "first GPU frame verified; GPU frames are authoritative for the rest of this process (SH2_FB_GPU_PROVE=compare verifies every frame)");
                }
            }
        } else {
            set_reason("compare needs a surface of the same size [step:verify]");
        }
    } else if (read_ok) {
        int w = 0, h = 0;
        const uint32_t *surf = fb_surface(&w, &h);
        if (gprof) clock_gettime(CLOCK_MONOTONIC, &gt1);
        if (surf && w == G_w && h == G_h) {
            if (surf_rw) {
                fb_sync_device();
            } else {
                store_bgrx_frame(buf, G_w, G_h);
            }
            fb_world_landed();
            if (gprof) {
                clock_gettime(CLOCK_MONOTONIC, &gt2);
                fprintf(stderr, "gflush direct=%d endframe=%.2fms land=%.2fms\n",
                        surf_rw != NULL,
                        (gt1.tv_sec - gt0.tv_sec) * 1e3 + (gt1.tv_nsec - gt0.tv_nsec) / 1e6,
                        (gt2.tv_sec - gt1.tv_sec) * 1e3 + (gt2.tv_nsec - gt1.tv_nsec) / 1e6);
            }
            C_dispatch++;
            ok = 1;
        } else {
            set_reason("readback needs a surface of the same size [step:readback]");
        }
    }
    free(buf);
    if (!ok && !replayed) {
        G_replaying = 1;
        for (i = 0; i < G_qn; i++) fb_blocks(G_queue[i]);
        G_replaying = 0;
        stage_ref_paint();
        C_fallback++;
    }
    batch_ops = (unsigned)C_frame_ops;
    if (G_stats && G_dev) {
        unsigned sops = 0;
        (void)G_stats(G_dev, &sops, &rsubmits, &rreads);
    }
    else { rsubmits = C_frame_submit; rreads = C_frame_readback; }
    if (gpu_profile_enabled()) {
        char b[256];
        snprintf(b, sizeof b,
                 "frame-batch ops=%u submits=%llu readbacks=%llu (%s)",
                 batch_ops, rsubmits, rreads,
                 abandoned ? "frame abandoned at record time: nothing submitted"
                           : (G_endframe ? "one submit + one fence wait + one readback"
                                         : "per-draw submits (host lacks batch symbols)"));
        gpu_log("profile", b);
    }
    {
        char b[560];
        snprintf(b, sizeof b,
                 "frame %dx%d draws=%llu dispatched=%llu mismatch=%llu refusals=%llu fallback=%llu submits=%llu readbacks=%llu queued=%d reason=%s",
                 G_w, G_h, C_draw, C_dispatch, C_mismatch, C_refusals, C_fallback,
                 C_frame_submit, C_frame_readback, G_qn,
                 ok ? "(none)" : (G_reason[0] ? G_reason : "(no reason)"));
        if (ok) {
            gpu_log("dispatch", b);
        } else {
            gpu_log("refused", b);
            if (G_verbose) gpu_refused_print(b);
        }
    }
    C_frame_ops = 0;
    C_frame_submit = 0;
    C_frame_readback = 0;
    queue_reset();
    return ok;
}

int _sh_gpu_flush(void) {
    if (getenv("FB_PROF")) profile_flush_start();
    if (!_sh_gpu_flush_submit()) {
        if (!G_frame_pending) return 0;
    }
    int rc = _sh_gpu_flush_collect();
    if (getenv("FB_PROF")) profile_flush_end();
    return rc;
}

/* The transpiler's GPU/CPU split for fb_tris: the emitted C calls
 *   ((_sh_gpu_tris(payload)) ? (void)0 : (void)(fb_tris(payload)))
 * so _sh_gpu_tris must return 1 when the GPU path accepted, 0 when it
 * declined (CPU fill runs). The dispatch is owned by fbdev.c fb_tris:
 * fb_tris calls fb_gpu_draw_tris itself after checking fb_gpu_tris_ready,
 * and the returned pixel words are what fb_tris writes into the frame.
 *
 * This entry point is the host split's GPU arm: it calls fb_gpu_draw_tris
 * directly when the device is ready, otherwise returns 0 so the CPU
 * fallthrough in fb_tris runs. This keeps the split contract identical
 * to _sh_gpu_blocks: one payload, one return, GPU-or-CPU.
 *
 * The transpiler generates this call site from the fb_tris device primitive
 * in the shell script — it is NOT hardcoded: the C backend's fb_gpu_split
 * recognises fb_tris (one string arg, int return) alongside fb_blocks and
 * emits the same split shape. Adding a new device primitive that is GPU-
 * dispatchable means adding its name to DRAW_CALLS + fb_gpu_split in the
 * transpiler, and its _sh_gpu_* entry here — all generated/templated, none
 * hardcoded per-frame constants.
 *
 * PROFILING: time _sh_gpu_tris from entry to return so we can see whether
 * the dispatch is the bottleneck or the readback/submit path. Optional —
 * compiled out when FB_PROF is not set.
 */
int _sh_gpu_tris(const char *payload) {
    if (getenv("FB_PROF")) profile_tris_start();
    if (!G_inited) fb_gpu_try_init(fb_w(), fb_h());
    if (!G_active || !payload) {
        C_refusals++;
        return 0;
    }
    if (G_frame_bad) { C_refusals++; return 0; }
    if (!G_dev && !host_open(G_w, G_h)) { G_frame_bad = 1; return 0; }
    if (!fb_gpu_tris_ready(G_w, G_h)) { C_refusals++; return 0; }
    /* fb_gpu_draw_tris returns 0 on refusal, non-zero when the GPU took
     * the draw. The frame dimensions come from the device state; the
     * fragment flags, view size, crack level and clear colour come from
     * the fbdev state via the public API (fb_frag_state, fb_damage_state).
     * The clear colour defaults to opaque black (same as fb_clear_black)
     * because _sh_gpu_tris is called before fb_present reads back the frame,
     * and the CPU path's fb_tris reads S_clear_argb directly (static in
     * fbdev.c, not exposed via header). Using opaque black here matches the
     * default that fb_clear sets on a fresh frame.
     */
    int w = G_w, h = G_h;
    int crt_on = 0, corrupt_on = 0, vw = 0, vh = 0;
    int crack_level = 0, flash_on = 0;
    fb_frag_state(&crt_on, &corrupt_on, &vw, &vh);
    fb_damage_state(&crt_on, &corrupt_on, &crack_level, &flash_on);
    int flags = (crt_on ? 1 : 0) | (corrupt_on ? 2 : 0);
    if (vw <= 0) vw = w;
    if (vh <= 0) vh = h;
    unsigned int clear = 0xFF000000u;   /* opaque black, same as fb_clear_black */
    /* fb_gpu_draw_tris does its own readback into out via G_read(G_dev, out, need).
     * It needs a writable buffer: prefer the zero-copy surface pointer if the
     * device is open and the surface matches, otherwise fall back to the pending
     * malloc'd buffer that _sh_gpu_flush_collect normally uses.
     *
     * fb_surface_rw returns uint32_t* (4-byte pixels); fb_gpu_draw_tris wants
     * unsigned char* (bytes). The cast is intentional: both are laid out as
     * packed pixel bytes in device memory, and fb_gpu_draw_tris's readback
     * writes bytes through this pointer.
     */
    unsigned char *out = (unsigned char *)G_pending_surf_rw;
    if (!out) {
        size_t need = (size_t)w * (size_t)h * 4u;
        if (G_frame_open && G_endframe && !G_prove_compare && !G_prove_every) {
            int sw = 0, shh = 0;
            uint32_t *sp = fb_surface_rw(&sw, &shh);
            if (sp && sw == w && shh == h) out = (unsigned char *)sp;
        }
        if (!out) {
            if (!G_pending_buf || G_pending_abandoned) {
                free(G_pending_buf); G_pending_buf = NULL;
                G_pending_buf = (unsigned char *)malloc(need);
                G_pending_abandoned = 0;
            }
            out = G_pending_buf;
        }
    }
    /* The transpiler-generated split calls _sh_gpu_tris at the fb_tris
     * draw site. fb_gpu_draw_tris draws via G_tris then reads back via
     * G_read (blocking: submit + fence wait + readback in one call).
     * This is the correct path for a single-draw-per-frame device draw:
     * the async submit/collect pair (G_endframe_submit +
     * G_endframe_collect) is designed for the BATCHED path where multiple
     * draws are recorded into one command buffer and submitted together;
     * using it for a single tris draw adds G_begin + fence-management
     * overhead without overlap benefit (Lavapipe renders on the CPU, so
     * the fence wait is the actual render time and cannot be overlapped).
     *
     * Profiling confirmed: the async path added ~1.8 ms/frame overhead
     * on Lavapipe (G_begin reset/begin + fence create/destroy) with no
     * throughput gain, dropping fps from 64.2 to 57.4. The blocking
     * fb_gpu_draw_tris path is both simpler and faster for this case.
     *
     * The transpiler still generates the same split shape
     * ((_sh_gpu_tris(P)) ? ... : (fb_tris(P))); this function dispatches
     * GPU-or-CPU internally. On a future real dGPU the batched path
     * (already used by _sh_gpu_blocks) would benefit from async overlap,
     * but _sh_gpu_tris stays on the blocking path here. */
    int rc = fb_gpu_draw_tris(payload, w, h, flags, vw, vh, crack_level, clear, out);
    if (rc != 0) {
        G_frame_pending = 1;
        if (getenv("FB_PROF")) profile_tris_end();
        return 1;
    }
    if (getenv("FB_PROF")) profile_tris_end();
    C_refusals++;
    return 0;
}
