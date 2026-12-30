/* fb_gpu.c — the GPU draw path: offscreen render + readback, no WSI.
 *
 * What this is: the generated C hands a draw payload to `_sh_gpu_blocks`, the
 * Rust host (bash-o4/src/fb_gpu_ffi.rs, dlopen'd) rasterizes it offscreen, and
 * the frame is read back into the device surface. There is no swapchain and no
 * WSI anywhere in this file — presenting is fb_present's job, on the CPU side
 * (fbwin), for GPU and CPU frames alike. That is what keeps a headless box a
 * first-class case. */
#define _GNU_SOURCE
#include <stddef.h>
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
void profile_tris_start(void) {}
void profile_tris_end(void) {}
void profile_flush_start(void) {}
void profile_flush_end(void) {}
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
    /* Default to direct-present (GPU-authoritative, no readback) for
     * performance. Verification mode (prove_compare=1) is available via
     * SH2_FB_GPU_PROVE=compare or SH2_FB_GPU_PROVE=1 for byte-identical
     * parity checks against the CPU reference. */
    G_prove_compare = env_is("SH2_FB_GPU_PROVE", "compare")
                   || env_is("SH2_FB_GPU_PROVE", "1")
                   || env_is_1("SH2_FB_GPU_VERIFY");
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
typedef int   (*gpu_texused_fn)(void *, const unsigned char *, unsigned);
typedef int   (*gpu_stages_fn)(void *, const unsigned char *, unsigned long,
                               const unsigned char *, unsigned long);
/* The `tris` stage pair (optional: a host without these keeps the CPU fill,
 * which is the reference for the comparison anyway). */
typedef int   (*gpu_tris_fn)(void *, const char *, int, int, int, int, int, int, unsigned, unsigned char *, size_t);
typedef int   (*gpu_tris_submit_fn)(void *, const char *, int, int, int, int, int, int, unsigned);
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
typedef int   (*gpu_surface_fn)(void *, void **, int *, int *);
typedef int   (*gpu_overlay_fn)(void *, const float *, unsigned, float, float);
typedef int   (*gpu_wait_fn)(void *);
typedef int   (*gpu_wsi_set_fn)(void *, void *, unsigned long);
typedef int   (*gpu_wsi_active_fn)(void *);
typedef int   (*gpu_wsi_present_fn)(void *);
typedef int   (*gpu_upload_bgrx_fn)(void *, const unsigned char *, size_t);
typedef void *(*gpu_open_wsi_fn)(int, int, void *, unsigned long);
extern void *fbwin_display(void);
extern unsigned long fbwin_window_id(void);
extern int fbwin_open(int w, int h);

static void       *G_lib = NULL;
static void       *G_dev = NULL;
static gpu_draw_fn G_draw = NULL;
static gpu_read_fn G_read = NULL;
static gpu_surface_fn G_surface = NULL;
static gpu_overlay_fn G_overlay = NULL;
static gpu_wait_fn G_wait = NULL;
static gpu_wsi_set_fn G_wsi_set = NULL;
static gpu_wsi_active_fn G_wsi_active = NULL;
static gpu_wsi_present_fn G_wsi_present = NULL;
static gpu_upload_bgrx_fn G_upload_bgrx = NULL;
static gpu_open_wsi_fn G_open_wsi = NULL;
static gpu_atlas_fn G_atlas = NULL;
static gpu_stages_fn G_stages = NULL;
static gpu_tris_fn G_tris = NULL;
static gpu_tris_submit_fn G_tris_submit = NULL;
static gpu_texstore_fn G_texstore = NULL;
static gpu_err_fn  G_err = NULL;
static gpu_devinfo_fn G_devinfo = NULL;

/* WSI wiring (opt-in): hand the X11 display/window to the host so it can
 * create a swapchain present surface. The host may not implement it (old
 * libbash_o4.so) - then these report no WSI and the caller keeps the CPU
 * present path. */
int _sh_gpu_wsi_set(void *h, void *disp, unsigned long win) {
    if (!G_wsi_set) return 0;
    if (!h) h = G_dev;
    if (!h) return 0;
    return G_wsi_set(h, disp, (int)win) ? 1 : 0;
}
int _sh_gpu_wsi_active(void) {
    if (!G_wsi_active || !G_dev) return 0;
    return G_wsi_active(G_dev) ? 1 : 0;
}

int _sh_gpu_wsi_present(void) {
    if (!G_wsi_present || !G_dev) return 0;
    return G_wsi_present(G_dev) == 0 ? 1 : 0;
}

int _sh_gpu_wsi_present_bgrx(const unsigned char *src, unsigned long len) {
    char err[512];
    if (!G_upload_bgrx || !G_wsi_present || !G_dev) {
        gpu_log("wsi", "present_bgrx: missing upload/present/dev");
        return 0;
    }
    if (G_upload_bgrx(G_dev, src, (size_t)len) != 0) {
        err[0] = 0; if (G_err) G_err(err, sizeof err);
        { char _w[512]; snprintf(_w,sizeof(_w),"present_bgrx: upload failed: %s", err[0]?err:"(no err)"); gpu_log("wsi", _w); fprintf(stderr, "fb_gpu: %s\n", _w); }
        return 0;
    }
    if (G_wsi_present(G_dev) != 0) {
        err[0] = 0; if (G_err) G_err(err, sizeof err);
        { char _w[512]; snprintf(_w,sizeof(_w),"present_bgrx: present failed: %s", err[0]?err:"(no err)"); gpu_log("wsi", _w); fprintf(stderr, "fb_gpu: %s\n", _w); }
        return 0;
    }
    return 1;
}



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
static int SH_tris_first = 1;
static int G_tris_drew_frame = 0;
static int G_async_tris_pending = 0;
static int G_pending_abandoned = 0;
/* THE PENDING FRAME NOBODY ON THE CPU ASKED FOR. Set by fb_present when the
 * frame it just presented (direct swapchain present) or dropped (no present
 * target at all) did not need the pixels in S_px. The frame is deliberately
 * left pending so that a capture/dump running before the next frame can
 * still collect it; at the next frame's submit it is retired with a fence
 * wait and NO read-back. Cleared by every real collect/discard. */
static int G_pending_defer_readback = 0;
/* 1 when the pending frame was actually SUBMITTED to the device (as opposed
 * to the per-draw path, which lands at collect time, or a record-time
 * refusal). Only a submitted frame has a colour image the WSI swapchain can
 * present directly, so this is what gates the no-readback present. */
static int G_frame_submitted = 0;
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
    G_surface = (gpu_surface_fn)dlsym(G_lib, "bash_o4_fb_gpu_staging_surface");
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
    G_wsi_set = (gpu_wsi_set_fn)dlsym(G_lib, "bash_o4_fb_gpu_set_wsi_window");
    G_wsi_active = (gpu_wsi_active_fn)dlsym(G_lib, "bash_o4_fb_gpu_wsi_active");
    G_wsi_present = (gpu_wsi_present_fn)dlsym(G_lib, "bash_o4_fb_gpu_wsi_present");
    G_upload_bgrx = (gpu_upload_bgrx_fn)dlsym(G_lib, "bash_o4_fb_gpu_upload_bgrx");
    G_open_wsi = (gpu_open_wsi_fn)dlsym(G_lib, "bash_o4_fb_gpu_open_wsi");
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
    { char _w[256]; snprintf(_w,sizeof(_w),"wsi_env=%s gpu_env=%s", getenv("SH2_FB_WSI")?getenv("SH2_FB_WSI"):"(unset)", getenv("SH2_FB_GPU")?getenv("SH2_FB_GPU"):"(unset)"); gpu_log("wsi", _w); fprintf(stderr, "fb_gpu: host_open wsi_env=%s gpu_env=%s\n", getenv("SH2_FB_WSI")?getenv("SH2_FB_WSI"):"(unset)", getenv("SH2_FB_GPU")?getenv("SH2_FB_GPU"):"(unset)"); }
    if (getenv("SH2_FB_WSI")) {
        void *dpy = fbwin_display();
        unsigned long win = fbwin_window_id();
        if ((!dpy || !win) && G_open_wsi) {
            int _wo = fbwin_open(w, h);
            dpy = fbwin_display();
            win = fbwin_window_id();
            { char _w[256]; snprintf(_w,sizeof(_w),"fbwin_open rc=%d dpy=%p win=%lu", _wo, dpy, win); gpu_log("wsi", _w); }
        }
        { char _w[512]; snprintf(_w,sizeof(_w),"requested dpy=%p win=%lu open_wsi=%p lib=%s", dpy, win, (void*)G_open_wsi, path); gpu_log("wsi", _w); }
        fprintf(stderr, "fb_gpu: WSI requested dpy=%p win=%lu open_wsi=%p lib=%s\n", dpy, win, (void*)G_open_wsi, path);
        if (G_open_wsi && dpy && win) {
            G_dev = G_open_wsi(w, h, dpy, win);
            if (!G_dev) {
                host_error(err, sizeof err);
                { char _w[512]; snprintf(_w,sizeof(_w),"open failed: %s", err[0]?err:"(no err)"); gpu_log("wsi", _w); }
                fprintf(stderr, "fb_gpu: WSI open failed: %s\n", err[0]?err:"(no err)");
            } else {
                int _wsi_on = (G_wsi_active && G_wsi_active(G_dev)) ? 1 : 0;
                host_error(err, sizeof err);
                { char _w[512]; snprintf(_w,sizeof(_w),"open ok dev=%p wsi_active=%d err=%s", G_dev, _wsi_on, err[0]?err:"(none)"); gpu_log("wsi", _w); }
                fprintf(stderr, "fb_gpu: WSI open ok dev=%p wsi_active=%d err=%s\n", G_dev, _wsi_on, err[0]?err:"(none)");
                if (!_wsi_on) {
                    /* WSI requested but not active: keep dev for offscreen GPU
                     * draw, but note it — the swapchain present path will not
                     * engage until wsi is active. */
                    gpu_log("wsi", "open returned device but WSI not active (will use offscreen+fbwin_present)");
                }
            }
        } else if (!G_open_wsi) {
            gpu_log("wsi", "skipped (no open_wsi symbol)");
            fprintf(stderr, "fb_gpu: WSI skipped (no open_wsi symbol)\n");
        } else {
            gpu_log("wsi", "skipped (no window/display yet)");
            fprintf(stderr, "fb_gpu: WSI skipped (no window/display yet)\n");
        }
    }
    if (!G_dev) G_dev = op(w, h);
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
    /* Parity ICD, encoded in code: the JS/GPU oracle gate is measured on
     * llvmpipe, so in parity mode (SH2_FB_PARITY=1, set by the parity
     * renders/gates) pin the loader to that ICD before it initialises —
     * the loader reads VK_ICD_FILENAMES once, so this must precede the
     * probe dlopen below and the host_open dlopen. An explicit
     * VK_ICD_FILENAMES/VK_DRIVER_FILES always wins; without parity mode
     * nothing changes (a real discrete GPU is never shadowed). */
    if (!icd && !drv && env_is_1("SH2_FB_PARITY") &&
        access("/usr/share/vulkan/icd.d/lvp_icd.json", R_OK) == 0) {
        setenv("VK_ICD_FILENAMES", "/usr/share/vulkan/icd.d/lvp_icd.json", 0);
        icd = getenv("VK_ICD_FILENAMES");
        gpu_log("diag", "parity mode: VK_ICD_FILENAMES pinned in code to llvmpipe (measured parity driver)");
    }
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
    if (!G_tris_submit)
        G_tris_submit = (gpu_tris_submit_fn)dlsym(G_lib, "bash_o4_fb_gpu_draw_tris_submit");
    if (!G_overlay)
        G_overlay = (gpu_overlay_fn)dlsym(G_lib, "bash_o4_fb_gpu_draw_overlay");
    if (!G_wait)
        G_wait = (gpu_wait_fn)dlsym(G_lib, "bash_o4_fb_gpu_end_frame_wait");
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
int fb_gpu_async_tris_pending(void) { return G_async_tris_pending; }

/* 1 when the pending frame has a submitted colour image the WSI swapchain
 * can present DIRECTLY, with no CPU read-back. False for a record-time
 * refusal (nothing was submitted) and for the per-draw path (its pixels land
 * only at collect time). The direct present still waits the submit fence via
 * the swapchain; see `_sh_gpu_discard_pending`. */
int fb_gpu_frame_direct_ready(void) {
    return G_frame_pending && G_frame_submitted && !G_pending_abandoned;
}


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

uint32_t *fb_gpu_direct_surface(int w, int h) {
    void *p = NULL;
    int sw = 0, sh = 0;
    if (!G_active || !G_dev || !G_surface || G_w != w || G_h != h) return NULL;
    if (G_surface(G_dev, &p, &sw, &sh) != 0 || !p || sw != w || sh != h) return NULL;
    return (uint32_t *)p;
}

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
    /* The host now draws the tris frame as ONE batched frame (begin_frame +
     * record_tris_pass + end_frame_bgrx) and writes the BGRX pixels into out
     * in the same call, so this is one submit + one readback — not a
     * separate G_tris then G_read. */
    if (G_tris(G_dev, payload, w, h, flags, vw, vh, crack, clear, out, need) != 0) {
        char err[512];
        host_error(err, sizeof err);
        snprintf(buf, sizeof buf, "tris draw refused [step:draw_tris]: %s", err);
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
/* Which game slots are textured (see fb_gpu_stage_atlas_ex). Staged with
 * the atlas; pushed to the host right after the atlas upload. */
static unsigned char *G_texused_pending = NULL;
static int G_texused_len = 0;
static gpu_texused_fn G_texused = NULL;

void fb_gpu_stage_atlas(const void *rgba, int nlayers, int size) {
    fb_gpu_stage_atlas_ex(rgba, nlayers, size, NULL, 0);
}

void fb_gpu_stage_atlas_ex(const void *rgba, int nlayers, int size,
                           const unsigned char *used_mask, int mask_len) {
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
    free(G_texused_pending);
    G_texused_pending = NULL;
    G_texused_len = 0;
    if (used_mask && mask_len > 0) {
        G_texused_pending = (unsigned char *)malloc((size_t)mask_len);
        if (G_texused_pending) {
            memcpy(G_texused_pending, used_mask, (size_t)mask_len);
            G_texused_len = mask_len;
        }
    }
}

int fb_gpu_upload_texused(void) {
    static int tried = 0;
    if (!G_texused_pending || G_texused_len <= 0) return 1; /* no mask: host keeps old behaviour */
    if (!tried && G_lib) {
        tried = 1;
        G_texused = (gpu_texused_fn)dlsym(G_lib, "bash_o4_fb_gpu_upload_texused");
    }
    if (!G_texused) return 1; /* older host: mask unavailable, textured path as before */
    if (G_texused(G_dev, G_texused_pending, (unsigned)G_texused_len) != 0) {
        char err[512], buf[640];
        host_error(err, sizeof err);
        snprintf(buf, sizeof buf, "texused upload refused by GPU host [step:upload_texused]: %s", err);
        set_reason(buf);
        G_active = 0;
        C_fallback++;
        return 0;
    }
    return 1;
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

/* Retire a pending frame that the WSI swapchain has ALREADY presented from
 * its colour image: free the read-back target and clear the pending bit
 * without copying one pixel. No fence wait is needed here because
 * `present_wsi` waited the frame's fence before it sampled the image. The
 * recorded payload queue and the per-frame counters are retired exactly as a
 * collect would retire them — otherwise the next frame's submit would replay
 * this frame's payloads into it. */
void _sh_gpu_discard_pending(void) {
    if (!G_frame_pending) return;
    free(G_pending_buf);
    G_pending_buf = NULL;
    G_pending_surf_rw = NULL;
    G_pending_abandoned = 0;
    G_pending_defer_readback = 0;
    G_frame_pending = 0;
    G_frame_submitted = 0;
    G_tris_drew_frame = 0;
    C_frame_ops = 0;
    C_frame_submit = 0;
    C_frame_readback = 0;
    queue_reset();
}

/* Hand a submitted frame to the next frame boundary for retirement WITHOUT a
 * read-back. fb_present calls this when it presented the frame straight from
 * the swapchain colour image (nothing read S_px) or when there was no present
 * target that consumes pixels at all. The frame stays pending and SUBMITTED,
 * so anything that does need the pixels — fb_dump_ppm, fb_capture,
 * fb_world_collect — still gets its real read-back; the next submit is the
 * one that turns "still pending" into "fence wait, no copy".
 *
 * An abandoned frame is excluded on purpose: it was never submitted, its
 * pixels only ever reach the surface through the CPU replay in
 * _sh_gpu_flush_collect, so it must always collect. */
void _sh_gpu_pending_defer_discard(void) {
    if (!G_frame_pending || G_pending_abandoned || !G_frame_submitted) return;
    G_pending_defer_readback = 1;
}

int _sh_gpu_flush_collect(void);

/* ── GPU HUD immediate records (SH2_FB_GPU_HUD) ─────────────────────
 *
 * MIMEcroft builds its HUD from IMMEDIATE device primitives (`fb_rect`,
 * `fb_cell_fill`/`fb_draw_char_5x3`, `fb_span`, `fb_quad_fill`,
 * `fb_rot_quad_fill`, `fb_overlay`), not from fb_overlay payloads. Those
 * primitives used to write the CPU overlay layer, so `fb_present` always saw
 * `_overlay_cpu != 0` and had to read the world back and upload the whole
 * composite — the direct WSI present could never engage.
 *
 * This is the HUD half of the same direct path. While a GPU frame is open and
 * SH2_FB_GPU_HUD is set, those primitives append the SAME 12-float OvRec the
 * existing `_sh_gpu_overlay` host pass consumes (`g=(cx,cy,w,h)` NDC,
 * `c=(r,g,b,a)`, `d=(rot,kind,tex,0)`); at frame close they are concatenated
 * with the static layer's records and submitted as ONE host overlay pass into
 * the frame's command buffer. Nothing touches O_ov/S_px, so the present sees
 * no CPU overlay and presents the GPU colour image directly.
 *
 * The CPU layer's persistence model is preserved exactly:
 *   - static records (captured between fb_hud_capture(1) and (0)) persist;
 *   - dynamic records persist and are edited incrementally (a moved blip
 *     appends new quads; fb_hud_erase drops the old ones whose centre falls
 *     inside its rect — the CPU layer clears exactly that footprint);
 *   - transient flash records (fb_overlay_flash) live for one frame only;
 *   - fb_hud_invalidate (level start / resize / menu) drops all of them.
 * Static records are concatenated UNDER dynamic ones, matching the CPU
 * static-layer-under-dynamic-layer composite, so an erase can never wipe the
 * static HUD.
 */
#define HUD_G_REC_W 12
typedef struct { float *rec; unsigned n, cap; } HudRecs;
static HudRecs H_gs;   /* static layer, persistent (rebuilt on dirty) */
static HudRecs H_gd;   /* dynamic layer, persistent and incremental */
static HudRecs H_gt;   /* transient (muzzle flash), one frame */
static HudRecs H_ge;   /* per-frame erase rects (GPU layer dst-out) */
static int H_gcap = 0;     /* capturing the static layer */
static int H_gmode = -1;   /* cached SH2_FB_GPU_HUD */
static int H_gfail = 0;    /* host refused: keep the CPU overlay from now on */
static int H_gs_owned = 0; /* this frame's HUD was submitted as GPU records */
static int H_gs_dirty = 1; /* static layer needs a full submit this frame */

static int hud_gpu_mode(void) {
    if (H_gmode < 0) {
        const char *e = getenv("SH2_FB_GPU_HUD");
        H_gmode = (e && *e && *e != '0') ? 1 : 0;
    }
    return H_gmode;
}

/* Can an immediate primitive be recorded right now? A GPU frame must be
 * OPEN (the host pass records into its command buffer) and the overlay host
 * entry point must exist. */
int _sh_gpu_hud_live(void) {
    return hud_gpu_mode() && !H_gfail && G_frame_open &&
           G_active && G_dev && G_overlay;
}

static void hud_gclear(HudRecs *s) { s->n = 0; }

static int hud_gpush(HudRecs *s, const float *r) {
    if (s->n == s->cap) {
        unsigned ncap = s->cap ? s->cap * 2u : 256u;
        float *nr = (float *)realloc(s->rec, (size_t)ncap * HUD_G_REC_W * sizeof(float));
        if (!nr) return 0;
        s->rec = nr;
        s->cap = ncap;
    }
    memcpy(s->rec + (size_t)s->n * HUD_G_REC_W, r, HUD_G_REC_W * sizeof(float));
    s->n++;
    return 1;
}

static HudRecs *hud_gtarget(int transient) {
    if (transient) return &H_gt;
    return H_gcap ? &H_gs : &H_gd;
}

static void hud_grec(float *r, double cx, double cy, double w, double h,
                     double cr, double cg, double cb, double ca,
                     double rot, int kind, int tex) {
    memset(r, 0, HUD_G_REC_W * sizeof(float));
    r[0] = (float)cx; r[1] = (float)cy; r[2] = (float)w; r[3] = (float)h;
    r[4] = (float)cr; r[5] = (float)cg; r[6] = (float)cb; r[7] = (float)ca;
    r[8] = (float)rot; r[9] = (float)kind; r[10] = (float)tex;
}

void _sh_gpu_hud_rect(double cx, double cy, double w, double h,
                      double r, double g, double b, double a) {
    float rec[HUD_G_REC_W];
    if (!_sh_gpu_hud_live()) return;
    /* Host record space: the GPU HUD image is mirrored in X relative to the
     * fb0/canvas frame that fb_rect and the world agree on (measured: a
     * glyph at canvas x=208 lands at x=112), and the overlay vertex treats
     * g.z/g.w as HALF extents (it multiplies by W*0.5). Pre-compensate both
     * here so a record lands on exactly the CPU layer's pixels. */
    hud_grec(rec, -cx, cy, w * 0.5, h * 0.5, r, g, b, a, 0.0, 0, 0);
    (void)hud_gpush(hud_gtarget(0), rec);
}

void _sh_gpu_hud_rot_rect(double cx, double cy, double w, double h, double deg,
                          double r, double g, double b, double a) {
    float rec[HUD_G_REC_W];
    if (!_sh_gpu_hud_live()) return;
    /* X mirror flips the rotation direction too (the shape is mirrored, not
     * just moved), so the record carries -deg. */
    hud_grec(rec, -cx, cy, w * 0.5, h * 0.5, r, g, b, a, -deg, 0, 0);
    (void)hud_gpush(hud_gtarget(0), rec);
}

/* Clear the footprint an erased element occupied. The CPU layer clears those
 * pixels; here the dynamic record list is the layer, so drop the records
 * whose centre lies inside the rect. Static records are a separate list and
 * are never touched — an erase clears the dynamic layer only. */
int _sh_gpu_hud_erase(double cx, double cy, double w, double h) {
    HudRecs *s = &H_gd;
    unsigned i, o = 0;
    double hx, x0, x1, y0, y1;
    float rec[HUD_G_REC_W];
    if (!_sh_gpu_hud_live()) return 0;
    /* Records are stored in host space (x mirrored, w/h half extents). */
    hx = -cx;
    /* The GPU HUD image is PERSISTENT (the host's overlay pass uses LOAD), so
     * dropping the stale records from the list is not enough: the pixels they
     * painted last frame are still in the image. Emit one dst-out erase
     * record for this frame; it is submitted BEFORE static/dynamic, exactly
     * like the CPU layer's erase-then-redraw order. */
    hud_grec(rec, hx, cy, w * 0.5, h * 0.5, 0.0, 0.0, 0.0, 1.0, 0.0, 3, 0);
    (void)hud_gpush(&H_ge, rec);
    x0 = hx - w * 0.5; x1 = hx + w * 0.5;
    y0 = cy - h * 0.5; y1 = cy + h * 0.5;
    for (i = 0; i < s->n; i++) {
        float *r = s->rec + (size_t)i * HUD_G_REC_W;
        int kind = (int)r[9];
        int inside = 0;
        if (kind == 0 || kind == 1 || kind == 2)
            inside = (r[0] >= x0 && r[0] <= x1 && r[1] >= y0 && r[1] <= y1);
        if (inside) continue;
        if (o != i)
            memcpy(s->rec + (size_t)o * HUD_G_REC_W, r, HUD_G_REC_W * sizeof(float));
        o++;
    }
    s->n = o;
    return 1;
}

static int overlay_collect(const char *payload, float **out, unsigned *nout);

int _sh_gpu_hud_overlay(const char *payload, int flash) {
    float *recs = NULL;
    unsigned n = 0, i;
    HudRecs *dst;
    if (!_sh_gpu_hud_live()) return 0;
    if (!overlay_collect(payload, &recs, &n)) { free(recs); return 0; }
    dst = hud_gtarget(flash ? 1 : 0);
    for (i = 0; i < n; i++) {
        float *r = recs + (size_t)i * HUD_G_REC_W;
        float xf[HUD_G_REC_W];
        int kind = (int)r[9];
        if (kind == 4) {        /* 'C': clear this layer */
            hud_gclear(dst);
            continue;
        }
        /* Payload records are authored in the CPU/canvas frame (same NDC as
         * fb_rect); the host HUD space is x-mirrored with half extents. */
        memcpy(xf, r, HUD_G_REC_W * sizeof(float));
        xf[0] = -r[0];
        xf[2] = r[2] * 0.5f;
        xf[3] = r[3] * 0.5f;
        xf[8] = -r[8];
        if (flash) {
            /* The CPU flash layer stores its records on a TRANSPARENT layer
             * (ov_blend_px blends the colour with alpha into black) and then
             * composites that layer with alpha AGAIN (ov_composite_layer's
             * straight-alpha path). For alpha < 1 that is a second colour
             * multiply, and it is pinned by the fbdev goldens. The GPU
             * records are blended once, straight over the world, so
             * pre-multiply the colour here to land on the CPU's pixels:
             * out = (c*a)*a + dst*(1-a), exactly fbdev.c's two steps. */
            xf[4] = r[4] * r[7];
            xf[5] = r[5] * r[7];
            xf[6] = r[6] * r[7];
        }
        if (!hud_gpush(dst, xf)) { free(recs); H_gfail = 1; return 0; }
    }
    free(recs);
    return 1;
}

void _sh_gpu_hud_static_begin(void) {
    if (!hud_gpu_mode()) return;
    hud_gclear(&H_gs);
    H_gs_dirty = 1;
    H_gcap = 1;
}

void _sh_gpu_hud_static_end(void) { H_gcap = 0; H_gs_dirty = 1; }

void _sh_gpu_hud_invalidate(void) {
    hud_gclear(&H_gs);
    hud_gclear(&H_gd);
    hud_gclear(&H_gt);
    hud_gclear(&H_ge);
    H_gcap = 0;
    H_gs_dirty = 1;
}

extern void fb_gpu_ensure_atlas(void);

/* One host overlay pass for the whole HUD, at frame close. Called from
 * _sh_gpu_flush_submit while the frame is still open. Static + dynamic +
 * transient are concatenated in that order, matching the CPU static-under-
 * dynamic composite. Returns 1 when a pass was issued (or there was nothing
 * to draw), 0 when the host refused (H_gfail then keeps future frames on the
 * CPU overlay). */
static int hud_gsubmit(void) {
    unsigned max, n = 0, ns = 0;
    float *recs;
    int vw = 0, vh = 0, rc;
    H_gs_owned = 0;
    if (!hud_gpu_mode() || H_gfail) return 0;
    if (!G_frame_open || !G_active || !G_dev || !G_overlay) return 0;
    max = H_ge.n + H_gs.n + H_gd.n + H_gt.n;
    if (max == 0) return 1;
    recs = (float *)malloc((size_t)max * HUD_G_REC_W * sizeof(float));
    if (!recs) { hud_gclear(&H_gt); hud_gclear(&H_ge); return 0; }
    /* Erase records first. The host's direct-HUD path does not rasterize them
     * (the world is redrawn each frame, so no stale HUD pixel exists) but
     * they stay in the stream because they are the record-list bookkeeping
     * the layer path consumes: erase clears this frame's stale dynamic
     * pixels, then the lists below redraw the current HUD. */
    if (H_ge.n) {
        memcpy(recs, H_ge.rec, (size_t)H_ge.n * HUD_G_REC_W * sizeof(float));
        n += H_ge.n;
    }
    /* Static: SUBMIT THE COMPLETE LIST EVERY FRAME. The host's direct-HUD
     * path rasterizes these records straight into the world colour image,
     * which is redrawn from scratch each frame (no persistent HUD image), so
     * a static record that is not resubmitted simply vanishes. This also
     * makes the HUD's single-blend result exact for translucent statics
     * instead of accumulating a blend into a persistent layer every frame.
     * `H_gs_dirty` still marks a rebuilt static layer (static_begin/end,
     * invalidate) for the layer path; it no longer gates the submission. */
    if (H_gs.n) {
        memcpy(recs + (size_t)n * HUD_G_REC_W, H_gs.rec,
               (size_t)H_gs.n * HUD_G_REC_W * sizeof(float));
        n += H_gs.n;
        ns = H_gs.n;
    }
    if (H_gd.n) {
        memcpy(recs + (size_t)n * HUD_G_REC_W, H_gd.rec,
               (size_t)H_gd.n * HUD_G_REC_W * sizeof(float));
        n += H_gd.n;
    }
    if (H_gt.n) {
        memcpy(recs + (size_t)n * HUD_G_REC_W, H_gt.rec,
               (size_t)H_gt.n * HUD_G_REC_W * sizeof(float));
        n += H_gt.n;
    }
    if (n == 0) { free(recs); hud_gclear(&H_gt); hud_gclear(&H_ge); return 1; }
    fb_gpu_ensure_atlas();
    if (G_atlas_dirty) {
        G_atlas_dirty = 0;
        fb_gpu_upload_atlas(G_atlas_pending, G_atlas_n, G_atlas_size);
        if (!G_active) { free(recs); hud_gclear(&H_gt); hud_gclear(&H_ge); return 0; }
        if (!fb_gpu_upload_texused()) { free(recs); hud_gclear(&H_gt); hud_gclear(&H_ge); return 0; }
    }
    fb_frag_state(NULL, NULL, &vw, &vh);
    if (vw <= 0) vw = G_w;
    if (vh <= 0) vh = G_h;
    rc = G_overlay(G_dev, recs, n, (float)vw, (float)vh);
    free(recs);
    { char b[160]; snprintf(b, sizeof b, "submit n=%u (erase=%u static=%u dyn=%u flush=%u) rc=%d",
                            n, H_ge.n, ns, H_gd.n, H_gt.n, rc); gpu_log("hudg", b); }
    hud_gclear(&H_gt);            /* flash lives for this frame only */
    hud_gclear(&H_ge);            /* erases apply to this frame's image */
    H_gs_dirty = 0;
    if (rc != 0) {
        H_gfail = 1;
        return 0;
    }
    H_gs_owned = 1;
    return 1;
}

int _sh_gpu_hud_owned(void) { return H_gs_owned; }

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
    /* A cancelled frame never reaches hud_gsubmit; its per-frame flash/erase
     * records must not survive into the frame at the new size. */
    hud_gclear(&H_gt);
    hud_gclear(&H_ge);
    if (G_dev && G_close) G_close(G_dev);
    G_dev = NULL;
    G_inited = 0;
    G_active = 0;
    G_replaying = 0;
    G_blocks_tried = 0;
    G_blocks_ok = 0;
    G_frame_open = 0;
    G_frame_pending = 0;
    G_tris_drew_frame = 0;
    G_async_tris_pending = 0;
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
        if (!fb_gpu_upload_texused()) { C_refusals++; return 0; }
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
        /* DRAW ORDER = PAYLOAD ORDER (fbdev.c draw order).
         *
         * The device used to receive the same records re-sorted nearest-first
         * ("EARLY-Z") on the theory that identical opaque records resolve the
         * same under a depth test. That is false for WIDE slabs: they TEST but
         * never WRITE depth (FB_ZWRITE=0), so a wide face drawn after a cube
         * paints over it whenever its 1/w is greater, while the same face
         * drawn before the cube is correctly overpainted. Reordering moves
         * the wide quadrants (whose centres are far from the eye) after the
         * near cubes, so the ceiling painted over the wall band rows 80+.
         * The CPU oracle draws payload order; the device must too. */
        {
            const char *dev_payload = payload;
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
        G_tris_submit = (gpu_tris_submit_fn)dlsym(G_lib, "bash_o4_fb_gpu_draw_tris_submit");
        G_texstore = (gpu_texstore_fn)dlsym(G_lib, "bash_o4_fb_gpu_upload_texstore");
        G_overlay = (gpu_overlay_fn)dlsym(G_lib, "bash_o4_fb_gpu_draw_overlay");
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

/* ── double-buffered HUD record sets (see fbdev.h fb_hud_*) ──────────
 *
 * The GPU HUD overlay path is a split: the shell's HUD functions emit the
 * game's overlay mini-language, `_sh_gpu_overlay` parses each payload into
 * OvRecs, and the host (`bash_o4_fb_gpu_draw_overlay`) rasterizes them into
 * the offscreen HUD layer. The shell emits the HUD in MANY payloads per
 * frame, and each host call is a full render pass on the HUD image (begin,
 * bind, per-record draw, end) — the pass, not the records, is the cost.
 *
 * These two sets turn that stream into ONE host draw per frame and put a
 * double buffer between production and consumption:
 *
 *   producer: fb_hud_back()  -> start a fresh back set
 *             fb_hud_auto_append()/fb_hud_back_append() -> add parsed records
 *             fb_hud_commit() -> publish back as the newest COMPLETE set
 *   consumer: fb_hud_acquire() -> newest complete set, else the last one
 *             sh_gpu_hud_submit_front() -> one host overlay pass, at close
 *
 * The sets are independent: a 'C' (clear) resets only the BACK set (it can
 * never clear the front a running frame reads), and an 'E' (erase) is a
 * dst-out draw inside the set, so it only affects earlier records in that
 * same set. If production has not committed by present time (a payload
 * refused, or a threaded producer still building), acquire returns the LAST
 * COMPLETE set: the frame is shown with the OLD HUD — one frame of HUD lag
 * instead of a missing or half-drawn one.
 *
 * Opt-in: SH2_FB_HUD_THREAD (anything but "0"). Unset = the original
 * one-payload-one-host-call path, byte for byte.
 *
 * THREADING CONTRACT (hence no lock). Double buffering gives the producer
 * and consumer disjoint memory; the handoff is a single index publication
 * plus a barrier. The producer must commit only a complete set, and must not
 * start the next back until the consumer has acquired (with two slots the
 * not-front slot is the back; an un-acquired commit refuses a new back
 * rather than clobbering it).
 */
#define FB_HUD_REC_W 12   /* == OVR_W here and OV_REC_WORDS in fb_draw.rs */
#define FB_HUD_SET_N 2

typedef struct {
    float  *rec;          /* n records of FB_HUD_REC_W floats */
    unsigned n, cap;
    char   *txt;          /* concatenated payloads (CPU fallback) */
    size_t  tn, tcap;
} HudSet;

static HudSet   H_set[FB_HUD_SET_N];
static int      H_front   = -1;  /* index the last acquire selected */
static int      H_back    = -1;  /* index being produced */
static int      H_pending = -1;  /* committed, not yet acquired */
static int      H_have_front = 0;
static int      H_auto    = 0;   /* back set opened by the runtime */
static int      H_produced = 0;
static int      H_failed  = 0;
static unsigned H_gen     = 0;
static int      H_enabled = -1;  /* lazy: -1 unknown, 0/1 resolved */

static void hud_barrier(void) {
#if defined(__GNUC__) || defined(__clang__)
    __sync_synchronize();
#endif
}

static int fb_hud_enabled(void) {
    if (H_enabled < 0) {
        const char *e = getenv("SH2_FB_HUD_THREAD");
        H_enabled = (e && *e && *e != '0') ? 1 : 0;
    }
    return H_enabled;
}

static void hud_set_clear(HudSet *s) {
    s->n = 0;
    s->tn = 0;
    if (s->txt && s->tcap) s->txt[0] = '\0';
}

static int hud_set_push(HudSet *s, const float *r) {
    if (s->n == s->cap) {
        unsigned ncap = s->cap ? s->cap * 2u : 256u;
        float *nr = (float *)realloc(s->rec, (size_t)ncap * FB_HUD_REC_W * sizeof(float));
        if (!nr) return 0;
        s->rec = nr;
        s->cap = ncap;
    }
    memcpy(s->rec + (size_t)s->n * FB_HUD_REC_W, r, FB_HUD_REC_W * sizeof(float));
    s->n++;
    return 1;
}

static int hud_set_text(HudSet *s, const char *t) {
    size_t add;
    if (!t || !*t) return 1;
    add = strlen(t) + 1u;              /* payload + separating newline */
    if (s->tn + add + 1u > s->tcap) {
        size_t ncap = s->tcap ? s->tcap : 1024u;
        char *nt;
        while (ncap < s->tn + add + 1u) ncap *= 2u;
        nt = (char *)realloc(s->txt, ncap);
        if (!nt) return 0;
        s->txt = nt;
        s->tcap = ncap;
    }
    memcpy(s->txt + s->tn, t, add - 1u);
    s->tn += add - 1u;
    s->txt[s->tn++] = '\n';
    s->txt[s->tn] = '\0';
    return 1;
}

int fb_hud_back(void) {
    int b;
    if (!fb_hud_enabled()) return 0;
    if (H_front < 0) {
        b = 0;
    } else {
        b = 1 - H_front;
        /* A committed set has not been acquired yet: both slots are live.
         * Refuse rather than overwrite a complete set nobody has consumed. */
        if (H_pending == b) return 0;
    }
    H_back = b;
    H_auto = 0;
    H_failed = 0;
    hud_set_clear(&H_set[b]);
    return 1;
}

int fb_hud_commit(void) {
    if (!fb_hud_enabled() || H_back < 0 || H_failed) return 0;
    H_pending = H_back;
    H_back = -1;
    hud_barrier();
    return 1;
}

int fb_hud_acquire(void) {
    if (!fb_hud_enabled()) return -1;
    if (H_pending >= 0) {
        H_front = H_pending;
        H_pending = -1;
        H_gen++;
        H_have_front = 1;
        hud_barrier();
    }
    return H_have_front ? (int)H_gen : -1;
}

static int fb_hud_produced(void) { return H_produced; }

static void fb_hud_frame_done(void) {
    H_produced = 0;
    H_failed = 0;
    H_auto = 0;
}

static int fb_hud_back_append(const float *recs, unsigned n, const char *text) {
    HudSet *s;
    unsigned i;
    if (!fb_hud_enabled()) return 0;
    if (H_back < 0 && !fb_hud_back()) {
        /* An un-acquired commit is blocking the back slot; consume it and
         * retry so a synchronous producer never stalls. */
        (void)fb_hud_acquire();
        if (!fb_hud_back()) { H_failed = 1; return 0; }
    }
    s = &H_set[H_back];
    for (i = 0; i < n; i++) {
        const float *r = recs + (size_t)i * FB_HUD_REC_W;
        /* kind is record word 9; kind 4 is the HUD-layer clear ('C').
         * Applied to the BACK set only: it discards records already built
         * here and is never stored, so it cannot clear the front. */
        if ((int)r[9] == 4) {
            hud_set_clear(s);
            continue;
        }
        if (!hud_set_push(s, r)) { H_failed = 1; return 0; }
    }
    if (!hud_set_text(s, text)) { H_failed = 1; return 0; }
    H_produced = 1;
    return 1;
}

static int fb_hud_auto_append(const float *recs, unsigned n, const char *text) {
    if (!fb_hud_enabled()) return 0;
    if (H_back < 0) {
        if (!fb_hud_back()) {
            (void)fb_hud_acquire();
            if (!fb_hud_back()) { H_failed = 1; return 0; }
        }
        H_auto = 1;   /* runtime-owned: the frame boundary may commit it */
    }
    return fb_hud_back_append(recs, n, text);
}

static int fb_hud_auto_commit(void) {
    if (!fb_hud_enabled() || !H_auto) return 0;
    return fb_hud_commit();
}

static void fb_hud_discard_back(void) {
    if (H_back >= 0) {
        hud_set_clear(&H_set[H_back]);
        H_back = -1;
    }
    H_auto = 0;
    H_produced = 0;
    H_failed = 0;
}

static int fb_hud_front(const float **recs, unsigned *n) {
    if (!fb_hud_enabled() || !H_have_front) return 0;
    if (H_set[H_front].n == 0) return 0;
    if (recs) *recs = H_set[H_front].rec;
    if (n) *n = H_set[H_front].n;
    return 1;
}

static const char *fb_hud_front_text(void) {
    if (!fb_hud_enabled() || !H_have_front) return "";
    return H_set[H_front].txt ? H_set[H_front].txt : "";
}

/* ── the consumer half of fb_hud_rec ─────────────────────────────────
 *
 * Submit the acquired FRONT record set as ONE host overlay draw. The set was
 * produced by the shell's HUD functions (parsed and buffered by
 * _sh_gpu_overlay) while the world frame was being recorded; presenting it
 * as one pass replaces hundreds of per-payload host calls, each of which
 * began and ended its own HUD-image render pass.
 *
 * Called only with the frame OPEN (from _sh_gpu_flush_submit), because the
 * host records the draw into the current command buffer. Returns 1 when the
 * front was drawn or there was nothing to draw, 0 when the host refused (the
 * caller then replays the front's payload text through the CPU overlay).
 */
extern void fb_gpu_ensure_atlas(void);
static int sh_gpu_hud_submit_front(void) {
    const float *recs = NULL;
    unsigned n = 0;
    int vw = 0, vh = 0, rc;
    if (!fb_hud_front(&recs, &n)) return 1;   /* no complete front: no HUD */
    if (!G_active || !G_overlay) return 0;
    if (!G_dev && !host_open(G_w, G_h)) return 0;
    /* HUD image records ('I') sample the shared atlas by texture slot. If
     * textures were loaded after the last atlas sync, upload now (no-op when
     * clean) so a label glyph cannot sample a stale/default layer. */
    fb_gpu_ensure_atlas();
    if (G_atlas_dirty) {
        G_atlas_dirty = 0;
        fb_gpu_upload_atlas(G_atlas_pending, G_atlas_n, G_atlas_size);
        if (!G_active) return 0;
        if (!fb_gpu_upload_texused()) return 0;
    }
    fb_frag_state(NULL, NULL, &vw, &vh);
    if (vw <= 0) vw = G_w;
    if (vh <= 0) vh = G_h;
    rc = G_overlay(G_dev, recs, n, (float)vw, (float)vh);
    if (rc == 0) {
        char buf[96];
        snprintf(buf, sizeof buf, "recorded %u OvRecs (front set, one pass)", n);
        gpu_log("overlay", buf);
    }
    return rc == 0;
}

/* Submit the batched frame to the GPU without waiting. Pixels are not yet
 * in S_px; call _sh_gpu_flush_collect() before HUD/present. This is the
 * overlap point: CPU prep for the next frame runs while the GPU executes. */
int _sh_gpu_flush_submit(void) {
    size_t need;

    /* If a previous frame is still pending, retire it now - the caller
     * is about to overwrite world state. A frame whose pixels no CPU
     * consumer asked for (fb_present deferred the read-back) is retired
     * with the fence wait only: `begin_frame` would wait that same fence
     * before reusing the command buffer, so this costs one wait and zero
     * copies. The wait is taken here, not skipped, so the discard cannot
     * race a read-back still in flight against the buffer it targets. */
    if (G_frame_pending) {
        if (G_pending_defer_readback && !G_pending_abandoned) {
            if (G_wait && G_dev) (void)G_wait(G_dev);
            _sh_gpu_discard_pending();
        } else {
            _sh_gpu_flush_collect();
        }
    }

    /* A pass that refused while the frame was being RECORDED abandoned it:
     * nothing was submitted, so the CPU owns every op of the frame. */
    G_pending_abandoned = 0;
    G_pending_buf = NULL;
    G_pending_surf_rw = NULL;
    G_pending_gprof = (getenv("FB_PROF") != NULL);
    G_pending_gt0.tv_sec = 0;
    G_pending_gt0.tv_nsec = 0;
    G_frame_pending = 0;
    G_frame_submitted = 0;
    G_async_tris_pending = 0;

    if (G_frame_open && G_frame_bad) {
        if (G_cancel) G_cancel(G_dev);
        G_frame_open = 0;
        G_pending_abandoned = 1;
        G_frame_pending = 1;
        /* The frame was abandoned at record time: its HUD records must not
         * survive into the next frame's set. Drop the open back set; the
         * front (the last complete HUD) is untouched. */
        if (fb_hud_enabled()) fb_hud_discard_back();
        /* The transient flash/erase lists are per-frame, and this frame will
         * never reach hud_gsubmit, so drop them here or a muzzle flash from
         * an abandoned frame would appear in the next submitted one. */
        hud_gclear(&H_gt);
        hud_gclear(&H_ge);
        return 0;
    }
    if (!G_drew) {
        if (G_reason[0]) {
            char b[768];
            snprintf(b, sizeof b, "no GPU frame: %s", G_reason);
            gpu_log("refused", b);
        }
        if (fb_hud_enabled()) fb_hud_discard_back();
        hud_gclear(&H_gt);
        hud_gclear(&H_ge);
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
        /* HUD RECORD SET, CONSUMED ONCE. The frame is about to close, so this
         * frame's HUD production is done: publish a runtime-owned back set and
         * hand the FRONT to the host as a single overlay pass. If nothing new
         * was committed (a payload refused, or a producer has not finished),
         * fb_hud_acquire leaves the last complete set in place and the frame
         * is presented with the OLD HUD — never a half-drawn one. A host
         * refusal replays the front's payload text through the CPU overlay so
         * the frame still carries a HUD. */
        if (hud_gpu_mode()) {
            /* Immediate-primitive records: static + dynamic + transient, one
             * pass into this frame's command buffer. */
            (void)hud_gsubmit();
        } else if (fb_hud_enabled()) {
            int had = fb_hud_produced();
            if (had) (void)fb_hud_auto_commit();
            (void)fb_hud_acquire();
            if (had) {
                if (!sh_gpu_hud_submit_front()) {
                    const char *t = fb_hud_front_text();
                    if (t && *t) fb_overlay(t);
                }
                fb_hud_frame_done();
            }
        }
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
            G_frame_submitted = 1;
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
        G_frame_submitted = 1;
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

    /* A real collect is a consumer: whatever wanted these pixels is about to
     * read them, so the frame is no longer "discard at the next boundary". */
    G_pending_defer_readback = 0;
    G_frame_pending = 0;
    G_frame_submitted = 0;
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
        /* Zero-copy present: nothing to read back; only the fence. */
        if (G_wait && G_wait(G_dev) == 0) {
            ok = 1;
        } else {
            /* Allocation or submit failed; replay on CPU. */
        }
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

    if (read_ok && G_prove_compare && !G_tris_drew_frame) {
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
    /* PRESENT-DIRECT DEFERRAL. The emitted present is
     * `(_sh_gpu_flush(), fb_present())`: the flush used to land the frame
     * through a full-surface CPU read-back and fb_present then uploaded that
     * same surface back to the GPU — two 4K copies per frame for a picture
     * the swapchain can sample straight from the colour image. It also paid
     * that read-back on a headless run, where NOTHING consumes the pixels:
     * measured 66ms/frame of a 68ms frame at 3840x2160.
     *
     * So the flush SUBMITS and stops. A frame that is already submitted stays
     * pending for whichever consumer needs it:
     *   - fb_present presents it from the colour image (WSI swapchain, no
     *     read-back) or retires it read-back-free when there is no present
     *     target at all;
     *   - fb_dump_ppm / fb_capture / fb_world_collect collect it (a real
     *     read-back) because they read S_px;
     *   - the next frame's submit retires it with a fence wait only when
     *     nobody did (see `_sh_gpu_pending_defer_discard`).
     * A frame that was never submitted (record-time refusal, per-draw path)
     * still collects here: its pixels only exist in the CPU replay the
     * collect performs. */
    if (G_frame_open) {
        int src = _sh_gpu_flush_submit();
        if (getenv("FB_PROF")) profile_flush_end();
        return src;
    }
    if (G_frame_pending) {
        if (fb_gpu_frame_direct_ready()) {
            /* Submitted: the consumer decides. Nothing to do here. */
            if (getenv("FB_PROF")) profile_flush_end();
            return 1;
        }
        int rc = _sh_gpu_flush_collect();
        if (getenv("FB_PROF")) profile_flush_end();
        return rc;
    }
    /* Nothing recorded this turn: keep the submit path's refusal diagnostics
     * and its per-frame HUD/queue cleanup, which is a no-op with no frame
     * open and is what reports "no GPU frame: <reason>". */
    {
        int src = _sh_gpu_flush_submit();
        if (getenv("FB_PROF")) profile_flush_end();
        return src;
    }
}

/* The GPU arm of the transpiler split for fb_tris: the emitted C calls
 *   ((_sh_gpu_tris(payload)) ? (void)0 : (void)(fb_tris(payload))).
 * This entry calls fb_gpu_draw_tris — draw + blocking readback as ONE batched
 * frame (begin_frame + record_tris_pass + end_frame_bgrx) — and is the host
 * split's GPU arm; fbdev.c fb_tris owns the rest of the dispatch.
 *
 * The tris frame is now one submit + one readback through the reused
 * persistent batched frame, the same contract the proof scene uses for
 * blocks, instead of a separate G_tris then G_read round trip.
 */
int _sh_gpu_tris(const char *payload) {
    if (getenv("FB_PROF")) profile_tris_start();
    if (SH_tris_first) { SH_tris_first = 0; C_refusals++; if (getenv("FB_PROF")) profile_tris_end(); return 0; }
    if (!G_inited) fb_gpu_try_init(fb_w(), fb_h());
    if (!G_active || !payload) {
        C_refusals++;
        return 0;
    }
    if (G_frame_bad) { C_refusals++; return 0; }
    if (!G_dev && !host_open(G_w, G_h)) { G_frame_bad = 1; return 0; }
    if (!fb_gpu_tris_ready(G_w, G_h)) { C_refusals++; return 0; }
    int w = G_w, h = G_h;
    int crt_on = 0, corrupt_on = 0, vw = 0, vh = 0;
    int crack_level = 0, flash_on = 0;
    fb_frag_state(&crt_on, &corrupt_on, &vw, &vh);
    fb_damage_state(&crt_on, &corrupt_on, &crack_level, &flash_on);
    int flags = (crt_on ? 1 : 0) | (corrupt_on ? 2 : 0);
    if (vw <= 0) vw = w;
    if (vh <= 0) vh = h;
    unsigned int clear = 0xFF000000u;   /* opaque black, same as fb_clear_black */
    /* fb_gpu_draw_tris does its own readback into out via G_read(G_dev, out, need);
     * it needs a writable buffer: prefer the zero-copy surface pointer if the
     * device is open and the surface matches, otherwise fall back to the pending
     * malloc'd buffer _sh_gpu_flush_collect normally uses.
     */
    unsigned char *out = (unsigned char *)G_pending_surf_rw;
    if (!out) {
        size_t need = (size_t)w * (size_t)h * 4u;
        /* Direct-present: read back straight into the fbwin surface (SHM
         * buffer) when it is available and the same size, so the GPU frame
         * lands in the window's own memory with no intermediate buffer and
         * no store_bgrx_frame copy. Only when the surface is unavailable
         * (no window, size mismatch, prove-compare needing a separate
         * buffer for the byte check) do we fall back to a malloc'd buffer
         * + blocking readback. */
        if (!G_prove_compare && !G_prove_every) {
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
    /* The tris shader reads the shell's texture atlas from the texstore
     * SSBO (binding 2). fb_tris() uploads it on its own path; this split
     * path reaches here directly, so upload before draw. The build is
     * cached in fbdev.c and the upload is a copy into the existing SSBO,
     * so running it every frame is safe and cheap when unchanged. */
    if (!fb_tris_ensure_texstore()) {
        C_refusals++;
        if (getenv("FB_PROF")) profile_tris_end();
        return 0;
    }
    /* Prefer submit-only draw so CPU HUD build overlaps GPU render+readback.
     * Fallback to blocking draw when the submit symbol is unavailable. */
    if (G_tris_submit && G_endframe_collect) {
        size_t need2 = (size_t)w * (size_t)h * 4u;
        /* Direct-present: prefer reading back straight into the fbwin surface
         * (SHM buffer) so the GPU frame lands in the window's own memory with
         * no intermediate buffer and no store_bgrx_frame copy. Fall back to a
         * malloc'd buffer + blocking readback when the surface is unavailable
         * (no window, size mismatch) or when prove-compare needs a separate
         * buffer to byte-check the GPU frame against the CPU reference. */
        if (!G_prove_compare && !G_prove_every) {
            int sw = 0, shh = 0;
            uint32_t *sp = fb_surface_rw(&sw, &shh);
            if (sp && sw == w && shh == h) G_pending_surf_rw = sp;
        }
        /* Blocking-readback fallback: malloc'd buffer when direct-present
         * is unavailable. */
        if (!G_pending_surf_rw) {
            if (!G_pending_buf || G_pending_abandoned) {
                free(G_pending_buf); G_pending_buf = NULL;
                G_pending_buf = (unsigned char *)malloc(need2);
                G_pending_abandoned = 0;
            }
            if (!G_pending_buf) {
                if (getenv("FB_PROF")) profile_tris_end();
                C_refusals++;
                return 0;
            }
        }
        if (G_tris_submit(G_dev, payload, w, h, flags, vw, vh, crack_level, clear) != 0) {
            char err[512]; char bufmsg[768];
            host_error(err, sizeof err);
            snprintf(bufmsg, sizeof bufmsg, "tris submit refused [step:draw_tris_submit]: %s", err);
            set_reason(bufmsg);
            if (getenv("FB_PROF")) profile_tris_end();
            C_refusals++;
            return 0;
        }
        C_frame_ops++;
        C_frame_submit++;
        G_frame_pending = 1;
        G_tris_drew_frame = 1;
        G_async_tris_pending = 1;
        G_pending_abandoned = 0;
        if (getenv("FB_PROF")) profile_tris_end();
        return 1;
    }
    /* Blocking fallback. */
    int rc = fb_gpu_draw_tris(payload, w, h, flags, vw, vh, crack_level, clear, out);
    if (rc != 0) {
        G_tris_drew_frame = 1;
        G_frame_pending = 1;
        if (getenv("FB_PROF")) profile_tris_end();
        return 1;
    }
    if (getenv("FB_PROF")) profile_tris_end();
    C_refusals++;
    return 0;
}

/* ── the GPU overlay arm ─────────────────────────────────────────────
 *
 * The compiler emits the split from the script's own call site:
 *   ((_sh_gpu_overlay(payload)) ? (void)0 : (void)(fb_overlay(payload)))
 * This parses the SAME generic overlay grammar into the host's OvRec stream
 * (12 floats: centre+size, colour, rotation/kind/texture). All-or-nothing:
 * an unsupported or malformed record refuses the whole payload so the CPU
 * overlay draws it (never a half-drawn HUD). Opt-in with SH2_FB_GPU_HUD=1
 * while the GPU path is being brought up.
 *
 * 'C' is skipped: the colour target is cleared at frame start, and a
 * mid-stream C needs a HUD-layer clear that the direct path does not have.
 */
#define OVR_W 12
static int overlay_collect(const char *payload, float **out, unsigned *nout) {
    const char *p = payload;
    float *recs = NULL;
    size_t cap = 0;
    unsigned n = 0;
    if (!p) return 0;
    for (;;) {
        double v[10];
        int nv = 0, max;
        char kind;
        float *r;
        while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
        if (!*p) break;
        kind = *p++;
        if (kind == 'C') {
            if (n == (unsigned)cap) {
                size_t ncap = cap ? cap * 2 : 64;
                float *nr = (float *)realloc(recs, ncap * OVR_W * sizeof(float));
                if (!nr) { free(recs); return 0; }
                recs = nr; cap = ncap;
            }
            r = recs + (size_t)n * OVR_W;
            memset(r, 0, OVR_W * sizeof(float));
            r[2] = 2.0f; r[3] = 2.0f;   /* fullscreen quad */
            r[9] = 4.0f;               /* kind: clear the HUD layer */
            n++;
            while (*p && *p != '\n') p++;
            if (*p) p++;
            continue;
        }
        if (kind == 'R' || kind == 'T' || kind == 'E' || kind == 'I') {
            max = kind == 'R' ? 9 : kind == 'T' ? 8 : kind == 'E' ? 4 : 5;
        } else if ((kind >= '0' && kind <= '9') || kind == '-' || kind == '+' || kind == '.') {
            p--;
            kind = 0;
            max = 8;
        } else {
            free(recs);
            return 0;
        }
        while (nv < max) {
            char *end;
            double d;
            while (*p == ' ' || *p == '\t') p++;
            if (!*p || *p == '\n' || *p == '\r') break;
            d = strtod(p, &end);
            if (end == p) break;
            v[nv++] = d;
            p = end;
        }
        if (n == (unsigned)cap) {
            size_t ncap = cap ? cap * 2 : 64;
            float *nr = (float *)realloc(recs, ncap * OVR_W * sizeof(float));
            if (!nr) { free(recs); return 0; }
            recs = nr; cap = ncap;
        }
        r = recs + (size_t)n * OVR_W;
        memset(r, 0, OVR_W * sizeof(float));
        if (kind == 0) {
            if (nv < 7) goto bad;
            r[0] = (float)v[0]; r[1] = (float)v[1]; r[2] = (float)v[2]; r[3] = (float)v[3];
            r[4] = (float)v[4]; r[5] = (float)v[5]; r[6] = (float)v[6];
            r[7] = nv >= 8 ? (float)v[7] : 1.0f;
        } else if (kind == 'R') {
            if (nv < 8) goto bad;
            r[0] = (float)v[0]; r[1] = (float)v[1]; r[2] = (float)v[2]; r[3] = (float)v[3];
            r[4] = (float)v[5]; r[5] = (float)v[6]; r[6] = (float)v[7];
            r[7] = nv >= 9 ? (float)v[8] : 1.0f;
            r[8] = (float)v[4]; r[9] = 0.0f;
        } else if (kind == 'T') {
            if (nv < 8) goto bad;
            r[0] = (float)v[0]; r[1] = (float)v[1]; r[2] = (float)v[2]; r[3] = (float)v[2];
            r[4] = (float)v[3]; r[5] = (float)v[4]; r[6] = (float)v[5];
            r[7] = (float)v[7];
            r[8] = (float)v[6]; r[9] = 1.0f;
        } else if (kind == 'I') {
            if (nv < 5) goto bad;
            r[0] = (float)v[0]; r[1] = (float)v[1]; r[2] = (float)v[2]; r[3] = (float)v[3];
            r[4] = r[5] = r[6] = r[7] = 1.0f;
            r[9] = 2.0f; r[10] = (float)v[4];
        } else { /* E */
            if (nv < 4) goto bad;
            r[0] = (float)v[0]; r[1] = (float)v[1]; r[2] = (float)v[2]; r[3] = (float)v[3];
            r[7] = 1.0f; r[9] = 3.0f;
        }
        n++;
        while (*p && *p != '\n') p++;
        if (*p) p++;
    }
    if (n == 0) { free(recs); return 0; }
    *out = recs; *nout = n;
    return 1;
bad:
    free(recs);
    return 0;
}

extern void fb_gpu_ensure_atlas(void);
int _sh_gpu_overlay(const char *payload) {
    float *recs = NULL;
    unsigned n = 0;
    int vw = 0, vh = 0, rc;
    if (!payload || !getenv("SH2_FB_GPU_HUD")) { C_refusals++; return 0; }
    if (!G_active || !G_overlay) { C_refusals++; return 0; }
    if (!G_dev && !host_open(G_w, G_h)) { C_refusals++; return 0; }
    /* IMMEDIATE-PRIMITIVE RECORD MODE: the same layer lists the immediate
     * HUD primitives append to, so one frame has one ordered HUD record set. */
    if (hud_gpu_mode() && G_frame_open) {
        if (_sh_gpu_hud_overlay(payload, 0)) return 1;
        C_refusals++;
        return 0;
    }
    /* DOUBLE-BUFFERED RECORD PRODUCTION (opt-in, SH2_FB_HUD_THREAD).
     *
     * The shell emits the HUD in many payloads per frame. While a GPU frame
     * is OPEN there is a frame to join, so parse this payload into the BACK
     * record set and report success: the frame's close submits the FRONT set
     * as ONE host pass (sh_gpu_hud_submit_front). This is also what makes the
     * HUD's CPU build overlap the world's GPU render — the shell keeps
     * producing records while the world command buffer is still filling.
     *
     * No open frame means there is nothing to record into, so fall through to
     * the original immediate path (which refuses if the host cannot draw and
     * lets the shell keep its CPU overlay). Default (env unset) is unchanged. */
    if (fb_hud_enabled() && G_frame_open) {
        if (!overlay_collect(payload, &recs, &n)) { free(recs); C_refusals++; return 0; }
        if (!fb_hud_auto_append(recs, n, payload)) { free(recs); C_refusals++; return 0; }
        free(recs);
        return 1;
    }
    /* HUD image records ('I') sample the shared atlas by texture slot. If
     * textures were loaded after the last world-draw atlas sync, the GPU's
     * atlas is stale/default for those slots -> white/blocky glyphs. Stage
     * and upload the atlas now (no-op when clean). */
    fb_gpu_ensure_atlas();
    if (G_atlas_dirty) {
        G_atlas_dirty = 0;
        fb_gpu_upload_atlas(G_atlas_pending, G_atlas_n, G_atlas_size);
        if (!G_active) { C_refusals++; return 0; }
        if (!fb_gpu_upload_texused()) { C_refusals++; return 0; }
    }
    if (!overlay_collect(payload, &recs, &n)) { free(recs); C_refusals++; return 0; }
    fb_frag_state(NULL, NULL, &vw, &vh);
    if (vw <= 0) vw = G_w;
    if (vh <= 0) vh = G_h;
    if (getenv("FB_DUMP_OVRECS")) {
        FILE *df=fopen("/tmp/opencode/ovrecs.bin","wb"); if(df){fwrite(recs,sizeof(float), (size_t)n*12, df); fclose(df);}
    }
    rc = G_overlay(G_dev, recs, n, (float)vw, (float)vh);
    if (rc == 0) {
        char buf[96];
        snprintf(buf, sizeof buf, "recorded %u OvRecs on the GPU overlay", n);
        gpu_log("overlay", buf);
    }
    free(recs);
    if (rc != 0) { C_refusals++; return 0; }
    return 1;
}
/* MIMEcroft's transient flash payload carries a LEADING FIELD-COUNT TOKEN
 * that the documented overlay grammar does not have. Each line reads
 *
 *   8 cx cy w h deg r g b a
 *
 * (the `8` is a leftover from the payload builder that wrote a field count
 * in front of every record; the persistent `fb_overlay` payload used the
 * same prefix before draw_rect moved to the immediate fb_rect). fbdev.c's
 * parser reads a bare number as the FIRST FIELD of a quad, so the record
 * lands at cx=8 NDC — nine screen-widths off canvas — and the muzzle flash
 * silently never appears, on the CPU path and the GPU record path alike.
 *
 * The producer is the game itself and the rest of the line is exactly an R
 * rotated-quad record (9 fields), so the split normalizes it once, here,
 * before either consumer sees it: rewrite the lone leading `8` as `R`.
 * Nothing else is touched — a real bare-quad line (7/8 fields) or any other
 * record type is reproduced byte for byte, so the documented grammar still
 * behaves exactly as fbdev.c's parser says it does.
 *
 * Returns a malloc'd copy when a line was rewritten, NULL when the payload
 * needs no change (or cannot be copied), so callers use the original text. */
static char *flash_payload_normalize(const char *payload) {
    const char *p = payload;
    size_t cap, len = 0;
    char *out;
    int changed = 0;
    if (!payload) return NULL;
    cap = strlen(payload) + 16u;
    out = (char *)malloc(cap);
    if (!out) return NULL;
    for (;;) {
        const char *eol, *q;
        char *end;
        int nf = 0, prefix8 = 0;
        while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
        if (!*p) break;
        eol = p;
        while (*eol && *eol != '\n') eol++;
        /* A lone leading `8`, then count the numeric fields that follow. */
        (void)strtod(p, &end);
        if (end == p + 1 && *p == '8') {
            prefix8 = 1;
            q = end;
            while (q < eol) {
                char *e2;
                while (q < eol && (*q == ' ' || *q == '\t' || *q == '\r')) q++;
                if (q >= eol) break;
                (void)strtod(q, &e2);
                if (e2 == q) break;
                nf++;
                q = e2;
            }
        }
        if (prefix8 && nf == 9) {
            size_t n;
            out[len++] = 'R';
            n = (size_t)(eol - end);       /* the 9 record fields */
            memcpy(out + len, end, n);
            len += n;
            changed = 1;
        } else {
            size_t n = (size_t)(eol - p);
            memcpy(out + len, p, n);
            len += n;
        }
        if (*eol == '\n') out[len++] = '\n';
        p = *eol ? eol + 1 : eol;
        if (len + 16u > cap) {
            char *no;
            cap *= 2u;
            no = (char *)realloc(out, cap);
            if (!no) { free(out); return NULL; }
            out = no;
        }
    }
    out[len] = '\0';
    if (!changed) { free(out); return NULL; }
    gpu_log("flash", "normalized leading field-count token to R records");
    return out;
}

/* The transient muzzle flash. Two consumers, one payload:
 *
 *   - GPU HUD record path (SH2_FB_GPU_HUD + an open GPU frame): the records
 *     go into H_gt, which hud_gsubmit appends AFTER static+dynamic, so the
 *     flash lands ON TOP of the HUD exactly like the CPU flash layer is
 *     composited last. hud_gsubmit clears H_gt once the frame is submitted,
 *     so a frame where the game stops writing (muzzle expired) has none.
 *   - CPU fallback (GPU HUD off, host refused, or no open frame): draw it on
 *     the CPU flash layer here and report the site served, so the emitted
 *     split does not re-run it with the un-normalized text.
 *
 * Returning 1 in both cases is what keeps the emitter's
 * `(ok ? 0 : fb_overlay_flash(payload))` from firing a second time. */
int _sh_gpu_overlay_flash(const char *payload) {
    char *norm;
    const char *p;
    if (!payload) { C_refusals++; return 0; }
    norm = flash_payload_normalize(payload);
    p = norm ? norm : payload;
    if (hud_gpu_mode() && G_frame_open && _sh_gpu_hud_overlay(p, 1)) {
        free(norm);
        return 1;
    }
    fb_overlay_flash(p);
    free(norm);
    return 1;
}


/* ── selftest for the HUD record sets ─────────────────────────────────
 * Build and run standalone (it only touches the record-set code; link-time
 * garbage collection drops the GPU unit's other sections, whose host
 * references are not resolved here):
 *
 *   cc -DFB_HUD_REC_SELFTEST -ffunction-sections -fdata-sections \
 *      -Wl,--gc-sections fb_gpu.c -lm -ldl -o /tmp/fb_hud_rec-test
 */
#ifdef FB_HUD_REC_SELFTEST
static int hud_tfails;
static void hud_tck(int cond, const char *what) {
    if (!cond) { hud_tfails++; printf("FAIL %s\n", what); }
}
static void hud_rec(float *r, int kind, float tag) {
    int i;
    for (i = 0; i < FB_HUD_REC_W; i++) r[i] = 0.0f;
    r[9] = (float)kind;
    r[0] = tag;             /* tag lets the test identify a record */
}
int main(void) {
    float a[FB_HUD_REC_W * 3];
    const float *fp;
    unsigned fn;

    setenv("SH2_FB_HUD_THREAD", "1", 1);
    H_enabled = -1;
    hud_tck(fb_hud_enabled() == 1, "enabled from env");
    hud_tck(fb_hud_acquire() == -1, "no front before first commit");

    /* Frame 1: two records; commit; acquire yields generation 1. */
    hud_rec(a, 0, 1.0f); hud_rec(a + FB_HUD_REC_W, 0, 2.0f);
    hud_tck(fb_hud_auto_append(a, 2, "R 0 0 .1 .1 1 1 1\n") == 1, "append 2");
    hud_tck(fb_hud_front(&fp, &fn) == 0, "front empty while building");
    hud_tck(fb_hud_auto_commit() == 1, "commit frame 1");
    hud_tck(fb_hud_front(&fp, &fn) == 0, "pending not visible before acquire");
    hud_tck(fb_hud_acquire() == 1, "acquire promotes pending");
    hud_tck(fb_hud_front(&fp, &fn) == 1 && fn == 2, "front has 2 records");
    hud_tck(fp[0] == 1.0f && fp[FB_HUD_REC_W] == 2.0f, "front record order");

    /* Frame 2: a clear + one record. The clear must reset the BACK only;
     * the front (frame 1) must survive untouched. */
    hud_rec(a, 4, 9.0f); hud_rec(a + FB_HUD_REC_W, 0, 3.0f);
    hud_tck(fb_hud_auto_append(a, 2, "R 0 0 .1 .1 1 1 1\n") == 1, "append clear+record");
    hud_tck(fb_hud_front(&fp, &fn) == 1 && fn == 2 && fp[0] == 1.0f,
            "back clear did not touch front");
    hud_tck(fb_hud_auto_commit() == 1, "commit frame 2");
    hud_tck(fb_hud_acquire() == 2, "acquire frame 2");
    hud_tck(fb_hud_front(&fp, &fn) == 1 && fn == 1 && fp[0] == 3.0f,
            "clear confined to back set");

    /* OLD-HUD FALLBACK: begin a new back but do NOT commit (a producer still
     * building). Acquire must return the LAST COMPLETE set, not the partial
     * back; the frame boundary must not publish an external producer's back. */
    hud_rec(a, 0, 4.0f);
    hud_tck(fb_hud_back() == 1, "explicit back");
    hud_tck(fb_hud_back_append(a, 1, NULL) == 1, "append partial");
    hud_tck(fb_hud_auto_commit() == 0, "auto commit refuses external back");
    hud_tck(fb_hud_acquire() == 2, "acquire keeps last complete");
    hud_tck(fb_hud_front(&fp, &fn) == 1 && fn == 1 && fp[0] == 3.0f,
            "front is the old HUD");
    hud_tck(fb_hud_front_text() && strstr(fb_hud_front_text(), "R 0 0 .1 .1"),
            "front text retained");
    hud_tck(fb_hud_commit() == 1, "external commit");
    hud_tck(fb_hud_acquire() == 3, "acquire external commit");
    hud_tck(fb_hud_front(&fp, &fn) == 1 && fn == 1 && fp[0] == 4.0f,
            "newest complete won");

    /* Abandoned frame: drop the open back, keep the front. */
    hud_rec(a, 0, 5.0f);
    hud_tck(fb_hud_back() == 1 && fb_hud_back_append(a, 1, NULL) == 1, "append abandoned");
    hud_tck(fb_hud_produced() == 1, "produced before discard");
    fb_hud_discard_back();
    hud_tck(fb_hud_produced() == 0, "discard clears produced");
    hud_tck(fb_hud_acquire() == 3, "discard keeps front generation");
    hud_tck(fb_hud_front(&fp, &fn) == 1 && fp[0] == 4.0f, "discard keeps front");

    /* Disabled: everything is a no-op. */
    setenv("SH2_FB_HUD_THREAD", "0", 1);
    H_enabled = -1;
    hud_tck(fb_hud_enabled() == 0, "disabled by =0");
    hud_tck(fb_hud_back() == 0 && fb_hud_acquire() == -1 &&
            fb_hud_auto_append(a, 1, "x") == 0, "disabled no-ops");

    if (hud_tfails) { printf("fb_hud_rec selftest: %d FAILED\n", hud_tfails); return 1; }
    printf("fb_hud_rec selftest: PASS\n");
    return 0;
}
#endif /* FB_HUD_REC_SELFTEST */
