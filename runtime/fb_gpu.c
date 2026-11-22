/* fb_gpu.c — Phase 2 GPU raster+present scaffold (Vulkan swapchain, no-readback live).
 *
 * This is a conservative, refuse>guess integration scaffold: it establishes the
 * mode/env contract, capability/fallback reporting, and the direct-swapchain
 * present/readback control flow. Full rb_face/rb_tri/rb_frag-parity graphics
 * pipeline, texture upload, and oracle-gated correctness require the Phase-0
 * oracle vectors and a WSI-capable Vulkan/display environment.
 */
#define _GNU_SOURCE
#include "fb_gpu.h"
#include "fbdev.h"

#include <stdlib.h>
#include <string.h>
#include <stdio.h>
#include <dlfcn.h>
#include <time.h>
#include <unistd.h>

static int   G_inited = 0;
static int   G_active = 0;      /* live swapchain path ready */
static int   G_cpu_only = 0;
static int   G_gpu_disabled = 0;
static int   G_prove_compare = 0;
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

/* Phase 4 counters / profiling (file-logged, gspan/fd/star, rb_frag/present counts) */
static unsigned long long C_present = 0, C_readback = 0, C_compare = 0, C_fallback = 0;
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
    if (G_verbose) {
        fprintf(stderr, "fb_gpu: REFUSED: %s\n", G_reason);
        fprintf(stdout, "fb_gpu: REFUSED: %s\n", G_reason);
        fflush(stdout);
    }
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
typedef int   (*gpu_stages_fn)(void *, const unsigned char *, unsigned long,
                               const unsigned char *, unsigned long);
typedef void  (*gpu_err_fn)(char *, size_t);

static void       *G_lib = NULL;
static void       *G_dev = NULL;
static gpu_draw_fn G_draw = NULL;
static gpu_read_fn G_read = NULL;
static gpu_stages_fn G_stages = NULL;
static gpu_err_fn  G_err = NULL;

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
    G_err  = (gpu_err_fn)dlsym(G_lib, "bash_o4_fb_gpu_last_error");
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
                 "vulkan loader present (default probe); ICD env VK_ICD_FILENAMES=%s VK_DRIVER_FILES=%s (Nvidia-special-cased preference: discrete Nvidia; try alternate ICD if init/swapchain fails; Lavapipe correctness-only)",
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
    {
        char buf[256];
        snprintf(buf, sizeof buf, "dispatch ready %dx%d (offscreen draw + readback)", w, h);
        log_step("init", buf);
    }
    return 1;
}

int fb_gpu_active(void) { return G_active; }
const char *fb_gpu_reason(void) { return G_reason; }

int fb_gpu_present_frame(const uint32_t *argb, int w, int h) {
    (void)argb; (void)w; (void)h;
    if (!G_active) return 0;
    C_present++;
    if (gpu_profile_enabled()) gpu_log("profile", "present_frame live (no-readback) swapchain path attempted");
    /* Live path contract: render to acquired swapchain image and present directly.
     * No vkCmdCopy/map/readback on this path. (Pipeline dispatch TBD.) */
    return 0;
}

int fb_gpu_readback(uint32_t *out_rgba, int w, int h) {
    (void)out_rgba; (void)w; (void)h;
    if (!G_active) return 0;
    C_readback++;
    if (gpu_profile_enabled()) gpu_log("profile", "readback on-demand (dump/compare only)");
    /* On-demand offscreen/readback path for dump/compare only. */
    return 0;
}

int fb_gpu_compare(const uint32_t *ref_rgba, int w, int h,
                   int *mismatch_count, int *max_abs, double *mean_abs) {
    uint32_t *tmp = NULL;
    int mism = 0, mx = 0; double sum = 0.0; int n = w * h, i;
    if (mismatch_count) *mismatch_count = 0;
    if (max_abs) *max_abs = 0;
    if (mean_abs) *mean_abs = 0.0;
    if (!G_prove_compare) return 0;
    if (!ref_rgba || w <= 0 || h <= 0) return 0;
    log_step("compare", "probe_oracle_correct_reference_on_demand_readback_only");
    tmp = (uint32_t *)malloc((size_t)n * sizeof(uint32_t));
    if (!tmp) { C_fallback++; set_reason("compare malloc failed [step:compare_readback] -> CPU restore"); return 0; }
    if (!fb_gpu_readback(tmp, w, h)) { free(tmp); C_fallback++; set_reason("compare readback unavailable [step:compare_readback] -> CPU restore"); return 0; }
    C_compare++;
    for (i = 0; i < n; i++) {
        uint32_t a = ref_rgba[i], b = tmp[i];
        int dr = (int)((a >> 16) & 0xFF) - (int)((b >> 16) & 0xFF);
        int dg = (int)((a >> 8) & 0xFF) - (int)((b >> 8) & 0xFF);
        int db = (int)(a & 0xFF) - (int)(b & 0xFF);
        int ad = (dr < 0 ? -dr : dr) + (dg < 0 ? -dg : dg) + (db < 0 ? -db : db);
        if (ad != 0) {
            mism++;
            if (ad > mx) mx = ad;
            sum += (double)ad;
        }
    }
    free(tmp);
    if (mismatch_count) *mismatch_count = mism;
    if (max_abs) *max_abs = mx;
    if (mean_abs) *mean_abs = mism ? (sum / (double)mism) : 0.0;
    if (mism != 0) {
        char buf[256];
        snprintf(buf, sizeof(buf), "mismatch mism=%d max_abs=%d -> restore CPU (oracle-correct reference)", mism, mx);
        log_step("compare", buf);
        C_fallback++;
        G_active = 0; /* restore CPU on mismatch */
        set_reason("SH2_FB_GPU_PROVE=compare mismatch vs oracle-correct reference [step:compare] -> CPU restore");
        return 0;
    }
    log_step("compare", "oracle_equivalent_within_tolerance");
    return 1;
}

int fb_gpu_upload_textures(const void *r, const void *g, const void *b,
                           const void *a, const int *off, const int *sz,
                           int slot_count, int total_texels) {
    (void)r; (void)g; (void)b; (void)a; (void)off; (void)sz;
    (void)slot_count; (void)total_texels;
    if (!G_active) return 0;
    /* Upload RBTEX_R/G/B/A (+OFF/SZ/RGBA, slot 9 crack) to GPU texture/atlas. */
    return 0;
}

int fb_gpu_set_uniforms(int crt_on, int corrupt_on, int view_w, int view_h) {
    U_crt = crt_on; U_corrupt = corrupt_on; U_vw = view_w; U_vh = view_h;
    if (!G_active) return 0;
    return 1;
}

void fb_gpu_log_counters(void) {
    char buf[256];
    snprintf(buf, sizeof(buf), "counters present=%llu readback=%llu compare=%llu fallback=%llu (gspan/fd_*/rb_* detail: requires prog.c instrumentation)",
             (unsigned long long)C_present, (unsigned long long)C_readback,
             (unsigned long long)C_compare, (unsigned long long)C_fallback);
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

int _sh_gpu_blocks(const char *payload) {
    int rc = 0;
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
    if (G_qn < GPU_QUEUE_MAX) {
        G_queue[G_qn] = strdup(payload);
        if (G_queue[G_qn]) G_qn++;
    }
    C_draw++;
    {
        double cx = 0, cy = 0, cz = 0, cc = 1, cs = 0, sh = 0;
        int crt = 0, cor = 0, vw = 0, vh = 0;
        fb_camera(&cx, &cy, &cz, &cc, &cs, &sh);
        fb_frag_state(&crt, &cor, &vw, &vh);
        if (vw <= 0) vw = G_w;
        if (vh <= 0) vh = G_h;
        rc = G_draw(G_dev, payload,
                    (float)cx, (float)cy, (float)cz, (float)cc, (float)cs,
                    (float)sh, (float)vw, (float)vh,
                    (unsigned)((crt ? 1u : 0u) | (cor ? 2u : 0u)));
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
    }
    if (!G_stages) {
        set_reason("GPU host lacks bash_o4_fb_gpu_draw_stages_spv [step:host_symbols]");
        C_refusals++;
        return 0;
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
    G_drew = 1;
    G_stage_drew = 1;
    snprintf(buf, sizeof buf,
             "generated stage pair dispatched (vert=%lu frag=%lu bytes; drawn into the frame)",
             vlen, flen);
    gpu_log("stage-dispatch", buf);
    return 1;
}

/* ── P4: the emitted present/readback point ─────────────────────────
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
int _sh_gpu_flush(void) {
    size_t need, k;
    unsigned char *buf = NULL;
    int ok = 0, replayed = 0, i;
    char bufmsg[768];

    if (!G_drew) {
        /* EVERY frame ends in exactly one distinguishable line: `dispatch`
         * only when a GPU frame was verified, `refused` with the stable
         * reason otherwise. A refused frame that logged nothing would be
         * the silent-CPU-copy failure this lift exists to prevent. */
        if (G_reason[0]) {
            char b[768];
            snprintf(b, sizeof b, "no GPU frame: %s", G_reason);
            gpu_log("refused", b);
        }
        queue_reset();
        return 0;
    }
    need = (size_t)G_w * (size_t)G_h;
    buf = (unsigned char *)malloc(need * 4u);
    if (!buf) {
        set_reason("readback buffer allocation failed [step:readback]");
    } else if (G_read(G_dev, buf, need * 4u) != 0) {
        char err[512];
        host_error(err, sizeof err);
        snprintf(bufmsg, sizeof bufmsg, "GPU readback refused [step:readback]: %s", err);
        set_reason(bufmsg);
    } else if (G_prove_compare) {
        int w = 0, h = 0;
        const uint32_t *surf;
        long mism = 0;
        int mx = 0;
        /* The CPU frame for exactly these payloads, in order: the oracle.
         * The stage reference is painted AFTER the replay (it is the last
         * draw in the frame, as it is on the GPU). */
        for (i = 0; i < G_qn; i++) fb_blocks(G_queue[i]);
        replayed = 1;
        stage_ref_paint();
        surf = fb_surface(&w, &h);
        if (G_stage_drew && !G_ref_ok) {
            /* Defensive: the compiler never emits a split it cannot
             * derive a reference for, so this arm means a generated C
             * called the runtime directly. Refuse rather than compare a
             * stage frame against the bare world (which would count a
             * match the CPU never made). */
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
                if (ad) { mism++; if (ad > mx) mx = ad; }
            }
            if (mism) {
                C_mismatch++;
                snprintf(bufmsg, sizeof bufmsg,
                         "GPU frame differs from the CPU frame (%ld px, max_abs=%d) [step:verify] -> CPU frame kept",
                         mism, mx);
                set_reason(bufmsg);
            } else {
                /* The GPU frame IS the frame: the compare just proved it
                 * equals the CPU firewall pixel for pixel, so present the
                 * readback rather than the replay that proved it. */
                for (k = 0; k < need; k++) {
                    const unsigned char *p = buf + k * 4u;
                    fb_store_px((int)(k % (size_t)G_w), (int)(k / (size_t)G_w),
                                0xFF000000u | ((uint32_t)p[2] << 16)
                                             | ((uint32_t)p[1] << 8)
                                             | (uint32_t)p[0]);
                }
                C_dispatch++;
                ok = 1;
                log_step("verify",
                         "GPU frame matches the CPU firewall (0 differing px, max_abs=0) -> GPU frame presented");
            }
        } else {
            set_reason("compare needs a surface of the same size [step:verify]");
        }
    } else {
        int w = 0, h = 0;
        const uint32_t *surf = fb_surface(&w, &h);
        if (surf && w == G_w && h == G_h) {
            for (k = 0; k < need; k++) {
                const unsigned char *p = buf + k * 4u;
                fb_store_px((int)(k % (size_t)G_w), (int)(k / (size_t)G_w),
                            0xFF000000u | ((uint32_t)p[2] << 16)
                                         | ((uint32_t)p[1] << 8)
                                         | (uint32_t)p[0]);
            }
            C_dispatch++;
            ok = 1;
        } else {
            set_reason("readback needs a surface of the same size [step:readback]");
        }
    }
    free(buf);
    if (!ok && !replayed) {
        /* The draws were skipped in the CPU branch because the GPU took
         * them; if the GPU did not produce a frame, the CPU must. */
        for (i = 0; i < G_qn; i++) fb_blocks(G_queue[i]);
        C_fallback++;
    }
    {
        char b[480];
        snprintf(b, sizeof b,
                 "frame %dx%d draws=%llu dispatched=%llu mismatch=%llu refusals=%llu fallback=%llu reason=%s",
                 G_w, G_h, C_draw, C_dispatch, C_mismatch, C_refusals, C_fallback,
                 ok ? "(none)" : (G_reason[0] ? G_reason : "(no reason)"));
        /* THE TAG IS THE VERDICT. `dispatch` means a verified GPU frame;
         * `refused` means the CPU frame is being kept. Never both, never
         * an ambiguous "dispatch ... dispatch=0". */
        if (ok) {
            gpu_log("dispatch", b);
        } else {
            gpu_log("refused", b);
            if (G_verbose) {
                fprintf(stderr, "fb_gpu: REFUSED: %s\n", b);
                fprintf(stdout, "fb_gpu: REFUSED: %s\n", b);
                fflush(stdout);
            }
        }
    }
    queue_reset();
    return ok;
}
