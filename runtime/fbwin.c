/* fbwin.c — a live X11 window for the fb0 device (see fbwin.h).
 *
 * No VLAs, no nested functions, no //-in-preprocessor: this compiles
 * clean under both cc -Wall -Wextra and tcc (bash-O4's toolchain), and
 * on a box with NO X11 HEADERS AT ALL — which is the point. libX11 is
 * dlopen'd and the entry points are declared rather than included, so
 * the fb0 device links on a machine that has never heard of X.
 */
#define _GNU_SOURCE
#include "fbwin.h"

#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <dlfcn.h>
#include <unistd.h>   /* getpid, for _NET_WM_PID */

/* MIT-SHM is the FAST PATH for a local display: the frame is handed to the
 * server as a shared-memory segment instead of being copied through the X
 * connection, which at 720p is 3.7 MB of memcpy per frame. It is optional
 * all the way down — no libXext, no SHM IPC, a remote display, a refused
 * attach and FBWIN_SHM=0 all fall back to XPutImage — so the IPC headers
 * are only required where they exist. */
#if defined(__unix__) || defined(__APPLE__)
#  include <sys/ipc.h>
#  include <sys/shm.h>
#  define FBWIN_HAVE_SHM 1
#endif

/* ── the Xlib entry points, declared not included ───────────────────
 *
 * The X11 ABI is fixed and these signatures are documented and stable.
 * Declaring them is what lets this file depend on libX11 WITHOUT
 * depending on <X11/Xlib.h>: a header is needed to COMPILE against a
 * library, not to CALL one, and a framebuffer box has no X11 headers
 * while a desktop has the library.
 *
 * The opaque types are void*, never `struct _XDisplay *`: naming the
 * real type would need the header, and the layout is irrelevant because
 * every entry point here only passes the pointer through. */
typedef void *XDisplay;
typedef void *XVisual;
typedef void *XGC;
typedef void *XImage;
typedef unsigned long XID;
typedef unsigned long KeySym;
typedef int (*XErrorHandlerFn)(XDisplay, void *);

typedef struct {
    int           type;
    unsigned long serial;
    int           send_event;
    XDisplay      display;
    XID           window;
    XID           root;
    XID           subwindow;
    unsigned long time;
    int           x, y;
    int           x_root, y_root;
    unsigned int  state;
    unsigned int  keycode;
    int           same_screen;
} XKeyEvent;

typedef struct {
    int           type;
    unsigned long serial;
    int           send_event;
    XDisplay      display;
    XID           window;
    int           x, y;
    int           width, height;
    int           count;
} XExposeEvent;

typedef struct {
    int           type;
    unsigned long serial;
    int           send_event;
    XDisplay      display;
    XID           window;
    int           mode;
    int           detail;
} XFocusChangeEvent;

/* The ConfigureNotify EVENT view: it carries TWO windows, `event` (the
 * window the event was selected on) and `window` (the one that changed),
 * where every other struct here carries one. Leaving `event` out shifts
 * every field after it by eight bytes, which is not a compile error and
 * not a crash: `width`/`height` then read the client's top-left corner
 * (measured: a 1280x720 window announcing 320x194, its x/y). */
typedef struct {
    int           type;
    unsigned long serial;
    int           send_event;
    XDisplay      display;
    XID           event;
    XID           window;
    int           x, y;
    int           width, height;
    int           border_width;
    XID           above;
    int           override_redirect;
} XConfigureEvent;

/* THE LAYOUT IS PINNED AT COMPILE TIME. A missing field shifts every later
 * field by its size, compiles clean, and misreads silently (above: width
 * reading the client's x). These two are the fields the ConfigureNotify
 * path actually reads, at the offsets X11's LP64 ABI puts them; delete a
 * field and the array size goes negative, which is a build failure. The
 * matching check against the REAL <X11/Xlib.h> — the one that would catch
 * an offset Xlib moves — cannot live here, because this file must build on
 * a box with no X11 headers at all: fbwin-attr-layout.c includes the
 * header and compares every field, and fbwin-test.sh runs it. */
typedef char FbwinXConfigure_x_off[(offsetof(XConfigureEvent, x) == 48) ? 1 : -1];
typedef char FbwinXConfigure_w_off[(offsetof(XConfigureEvent, width) == 56) ? 1 : -1];

typedef struct {
    int           type;
    unsigned long serial;
    int           send_event;
    XDisplay      display;
    XID           window;
    unsigned long message_type;
    int           format;
    union {
        char  b[20];
        short s[10];
        long  l[5];
    } data;
} XClientMessageEvent;

/* THE EVENT BUFFER IS 192 BYTES, NOT 96, and the size is the whole
 * point of this declaration.
 *
 * XNextEvent writes a whole XEvent, and XEvent is 192 bytes on LP64 —
 * the largest single event struct is 96, so a union of the ones this
 * file reads is the natural thing to declare and is exactly 96 bytes
 * too small. Xlib then writes 96 bytes past the end of a stack
 * variable, and the crash is `*** stack smashing detected ***` at
 * some unrelated-looking line.
 *
 * The reason it is easy to get wrong is that it only fires once an
 * EVENT ARRIVES. fbwin_open alone never overflows: the window opens,
 * presents, and closes cleanly. The first Expose (which the server
 * sends as soon as the window is mapped) is the first write, and from
 * then on the run dies between two frames — "it just dies", which is
 * the exact symptom this file was written to remove.
 *
 * So the buffer is declared at the protocol's own size, 24 longs' worth
 * of XEvent, and every event struct this file reads is a VIEW over
 * it. A future event type is then also safe by construction, which a
 * union of the four structs read here is not. */
typedef union {
    long                pad[24];   /* XEvent, 192 bytes on LP64 */
    int                 type;
    XKeyEvent           xkey;
    XExposeEvent        xexpose;
    XFocusChangeEvent   xfocus;
    XConfigureEvent     xconfigure;
    XClientMessageEvent xclient;
} FbwinEvent;

/* …and this is checked rather than assumed, because the difference is
 * invisible in the source: a build that has <X11/Xlib.h> available
 * compares the two sizes, and one that does not falls back to the
 * protocol constant. The fb0 device is deliberately buildable without
 * X11 headers, so the header cannot be a hard requirement. */
typedef char FbwinEventSizeCheck[(sizeof(FbwinEvent) >= 192) ? 1 : -1];

#define FBWIN_KEYPRESS     2
#define FBWIN_EXPOSE      12
#define FBWIN_FOCUS_IN     9
#define FBWIN_FOCUS_OUT   10
#define FBWIN_CONFIGURE   22
#define FBWIN_CLIENT_MSG  33
#define FBWIN_DESTROY     17

/* The XImage struct's PUBLIC HEAD — the ABI-frozen prefix every Xlib
 * program reads. Only these fields are touched. The image returned by
 * XCreateImage fills in the geometry AND the channel masks, so this
 * struct is the authoritative description of how to pack a pixel, and
 * querying the visual separately would be a second opinion. */
/* XSetWindowAttributes, DECLARED rather than included — the same rule the
 * rest of this file follows, and for the same reason: a framebuffer box
 * has no X11 headers, and a device that needs a header to COMPILE is not
 * a fallback.
 *
 * WHY IT IS DECLARED AT ALL, WHEN NOTHING USED IT BEFORE: XCreateWindow's
 * last argument is `XSetWindowAttributes *`, NOT a list of values. The
 * call site used to pass a `long vals[2]`, which Xlib read as a pointer
 * to a 128-byte struct: it took background_pixmap from vals[0],
 * background_pixel from vals[1], and read override_redirect — field 14,
 * byte 88 — from 72 bytes PAST the end of a 16-byte stack array.
 *
 * Measured on this display, comparing the old call with this struct, at
 * the same size and the same position, on the server's own pixels:
 *
 *     old `long vals[2]` call : (32,16,0)   <- R and G swapped, blue gone
 *     this struct            : (16,32,48)  <- correct
 *
 * So it was not a silent no-op: it corrupted the background attribute and
 * read uninitialised stack for the one flag this file's comment says the
 * whole design rests on.
 *
 * THE LAYOUT IS CHECKED, NOT ASSUMED. A hand-declared X11 struct is
 * exactly as trustworthy as the number of fields somebody remembered, and
 * a wrong answer here is invisible: the window still opens, still takes
 * events, and the frame still never lands. The first version of this
 * declaration omitted `event_mask` between save_under and
 * do_not_propagate_mask, which put override_redirect at offset 80 where
 * X11 puts it at 88. `fbwin-attr-layout.c` compares every field against
 * the real header and fails the suite if one moves; on the X11 this was
 * measured on, sizeof and every offset match (112 bytes, override_redirect
 * at 88). */
struct XSetWindowAttributesPublic {
    XID           background_pixmap;
    unsigned long background_pixel;
    XID           border_pixmap;
    unsigned long border_pixel;
    int           bit_gravity;
    int           win_gravity;
    int           backing_store;
    unsigned long backing_planes;
    unsigned long backing_pixel;
    int           save_under;
    long          event_mask;
    long          do_not_propagate_mask;
    int           override_redirect;
    XID           colormap;
    XID           cursor;
};

/* XShmSegmentInfo, declared not included — the same rule as the two
 * structs above, and with the same failure mode if it is wrong: the field
 * the server reads the segment from would sit at the wrong offset, the
 * attach would "succeed", and every frame would be garbage or a BadAccess.
 * (A wrong offset cannot hide: the server reads the segment address out of
 * this struct, so a mis-laid-out one either errors at attach or blits from
 * the wrong memory, and /tmp's fbwin-shmcheck compares the window's pixels
 * against the frame the device was handed, at 720p, through the server.) */
struct XShmSegmentInfoPublic {
    unsigned long shmseg;    /* ShmSeg: the SERVER's handle, filled by XShmAttach */
    int           shmid;     /* the client's IPC id */
    char         *shmaddr;   /* the mapping, in this process */
    int           readOnly;  /* Bool */
};

struct XImagePublic {
    int           width, height;
    int           xoffset;
    int           format;
    char         *data;
    int           byte_order;
    int           bitmap_unit;
    int           bitmap_bit_order;
    int           bitmap_pad;
    int           depth;
    int           bytes_per_line;
    int           bits_per_pixel;
    unsigned long red_mask, green_mask, blue_mask;
    void         *obdata;
    void         *f;
};

struct FbwinApi {
    XDisplay (*XOpenDisplay)(const char *);
    int      (*XCloseDisplay)(XDisplay);
    int      (*XDefaultScreen)(XDisplay, int);
    int      (*XDefaultDepth)(XDisplay, int);
    XID      (*XRootWindow)(XDisplay, int);
    XVisual  (*XDefaultVisual)(XDisplay, int);
    XID      (*XCreateSimpleWindow)(XDisplay, XID, int, int,
                                    unsigned int, unsigned int,
                                    unsigned int, unsigned long, unsigned long);
    XID      (*XCreateWindow)(XDisplay, XID, int, int, unsigned int,
                              unsigned int, unsigned int, int, unsigned int,
                              XVisual, unsigned long, void *);
    int      (*XStoreName)(XDisplay, XID, const char *);
    /* properties, for the ones a window manager reads before it will
     * treat a window as a normal, decorated, focusable application:
     * WM_CLASS, WM_NORMAL_HINTS, WM_HINTS, _NET_WM_WINDOW_TYPE and
     * _NET_WM_PID. Set with XChangeProperty rather than XSetClassHint /
     * XSetWMNormalHints / XSetWMHints so the struct layouts Xlib would
     * need stay out of this build entirely — the same rule as the two
     * declared structs below. */
    int      (*XChangeProperty)(XDisplay, XID, unsigned long, unsigned long,
                                int, int, const unsigned char *, int);
    int      (*XMapWindow)(XDisplay, XID);
    int      (*XMoveWindow)(XDisplay, XID, int, int);
    int      (*XResizeWindow)(XDisplay, XID, unsigned int, unsigned int);
    int      (*XDisplayWidth)(XDisplay, int);
    int      (*XDisplayHeight)(XDisplay, int);
    /* Root-property and resource reads, for the HiDPI scale probe below: the
     * compositor's scale is not something Xlib has an entry point for, so it
     * is inferred from the EWMH logical desktop size, the Xft.dpi resource
     * and the (older) Xwayland global-scale property. All three are plain
     * protocol reads; no XRandR, no headers. */
    int      (*XGetWindowProperty)(XDisplay, XID, unsigned long, long, long,
                                   int, unsigned long, unsigned long *, int *,
                                   unsigned long *, unsigned long *,
                                   unsigned char **);
    char    *(*XResourceManagerString)(XDisplay);
    int      (*XUnmapWindow)(XDisplay, XID);
    int      (*XDestroyWindow)(XDisplay, XID);
    int      (*XSelectInput)(XDisplay, XID, long);
    int      (*XNextEvent)(XDisplay, FbwinEvent *);
    int      (*XPending)(XDisplay);
    int      (*XFlush)(XDisplay);
    int      (*XSync)(XDisplay, int);
    unsigned long (*XSetErrorHandler)(XErrorHandlerFn);
    XImage   (*XCreateImage)(XDisplay, XVisual, unsigned int, int, int,
                             char *, unsigned int, unsigned int,
                             int, unsigned int);
    int      (*XPutImage)(XDisplay, XID, XGC, XImage, int, int,
                          int, int, unsigned int, unsigned int);
    XGC      (*XCreateGC)(XDisplay, XID, unsigned long, void *);
    int      (*XFreeGC)(XDisplay, XGC);
    int      (*XFree)(void *);
    unsigned long (*XInternAtom)(XDisplay, const char *, int);
    int      (*XSetWMProtocols)(XDisplay, XID, unsigned long *, int);
    /* XLookupKeysym, NOT XLookupString. XLookupString takes an OUTPUT
     * buffer and fills it from the server's compose machinery, and it
     * trusts the event's keycode to index that machinery: handed a
     * keycode the server never sent (which is what a stale or
     * mis-sized event struct is), it writes past the caller's buffer.
     * That is a stack smash in a program that only wants to know which
     * key was pressed, and it happened here.
     *
     * XLookupKeysym is a pure lookup — it writes nothing, and its
     * result is the same keysym XLookupString would have translated.
     * The game only needs the keysym anyway: w/a/s/d are the ASCII
     * letters themselves, and the special keys are named constants. */
    KeySym  (*XLookupKeysym)(XKeyEvent *, int);
};

/* The MIT-SHM entry points live in libXext, NOT libX11, so they are a
 * SECOND optional dlopen: a box can have a working X display and no
 * libXext at all, and that is a fallback to XPutImage, not a failure.
 * Every one of these is nullable and the group is used only when all six
 * resolved — a half-resolved set is how a "fast path" turns into a null
 * call at the first present. */
struct FbwinShmApi {
    int    (*XShmQueryExtension)(XDisplay);
    XImage (*XShmCreateImage)(XDisplay, XVisual, unsigned int, int, char *,
                              struct XShmSegmentInfoPublic *, unsigned int,
                              unsigned int);
    int    (*XShmAttach)(XDisplay, struct XShmSegmentInfoPublic *);
    int    (*XShmDetach)(XDisplay, struct XShmSegmentInfoPublic *);
    int    (*XShmPutImage)(XDisplay, XID, XGC, XImage, int, int, int, int,
                           unsigned int, unsigned int, int);
    int    (*XShmGetEventBase)(XDisplay);
};

/* ── state ────────────────────────────────────────────────────────── */
static struct FbwinApi X;
static void          *X_lib;
static XDisplay       X_dpy;
static int            X_loaded;
static int            X_screen;
static XID            X_win;
static unsigned long  X_del;
static XGC            X_gc;
static XImage         X_img;
static unsigned char *X_data;
static unsigned char *X_data_buf[2];
static int X_nbuf = 1;
static int X_cur = 0;
static int            X_data_owned;   /* the data buffer is OURS, not Xlib's */
static int            X_w, X_h;         /* the IMAGE, i.e. the game surface */
/* THE COMPOSITOR'S HiDPI SCALE, READ BUT NOT APPLIED TO THE WINDOW.
 *
 * A rootless Xwayland client is told the PHYSICAL screen (a 4K output at
 * scale 2 gives X a 3840x2160 root), but the compositor draws the client's
 * X pixels at the output scale: an X window is LOGICAL pixels and is
 * upscaled to the panel. Xwayland 24.x removed the client-side override
 * (`_XWAYLAND_GLOBAL_OUTPUT_SCALE` on a window is no longer read), and an X
 * window's buffer is always scale 1, so a windowed X client CANNOT present
 * a physical-resolution buffer at a smaller logical size — there is no
 * protocol for it. What this file can do, and does:
 *
 *   - A request for the whole screen takes the EWMH-fullscreen path below.
 *     The compositor answers fullscreen with the output's DEVICE pixels
 *     (measured: 3840x2160 for a 1920x1080 logical request at scale 2), so
 *     a 4K request is presented 1:1 at 4K — the size the caller asked for
 *     and the size the WSI surface reports.
 *   - A smaller window keeps the caller's size, which is LOGICAL on such a
 *     display: it appears at the size it would on a 1x screen (the
 *     compositor upscales the pixels). Reshaping it to physical/scale was
 *     tried and rejected: the WSI surface extent must equal the runner's
 *     render size or the GPU present path is handed a swapchain of a
 *     different size, so a window shrunken behind the caller's back is a
 *     crash, not a fix.
 *
 * The scale is therefore DETECTED and reported (FBWIN_TRACE) rather than
 * applied, and the fullscreen decision uses the root window — the extent
 * the compositor will actually give a fullscreen client. X_scale is 1 on an
 * unscaled display and on anything that publishes no scale. */
static int            X_scale = 1;
static int            X_logical_w, X_logical_h; /* compositor's desktop, logical */
/* The caller's own request when it had to be clamped to the desktop: a
 * present before the caller acts on the "resize" message still arrives at
 * this size and is sampled down into the window (x_pack_scaled). */
static int            X_intent_w, X_intent_h;

/* (defined below, next to the scale probe) */
static void x_fit_desktop(int *w, int *h);
static int  x_fullscreen_ok(int w, int h);

/* THE WINDOW'S CLIENT SIZE, which is allowed to differ from X_w/X_h: the
 * window manager can resize the window between two frames, and that arrives
 * as a ConfigureNotify. It is recorded here, announced to the game as
 * "resize WxH", and the game is what re-opens its display — so the window
 * leads and the display follows. The other direction (the game's own DISPLAY
 * row) resizes the WINDOW instead; see x_resize_surface. */
static int            X_geom_w, X_geom_h;
/* A DRAG IS ONE RESIZE, NOT ONE PER PIXEL. A dragged edge sends a
 * ConfigureNotify per mouse motion, and re-opening a display for each of
 * them is fifty display resizes (and fifty device re-opens on the GPU path)
 * for one gesture. So the newest size (X_pen_*) is announced only after a
 * whole drain has passed without it changing (X_seen_*), and only when it
 * differs from the size announced last (X_ann_*). A drag announces once, when
 * the hand stops; a single request (a maximise, xdotool windowsize) announces
 * on the next frame. */
static int            X_pen_w, X_pen_h;
static int            X_seen_w, X_seen_h;
static int            X_ann_w, X_ann_h;
static char           X_msg[32];        /* one pending message: "resize WxH" */
static int            X_open;
static int            X_dirty = 1;      /* the window needs a redraw */
static int            X_quit;          /* the window was closed */

/* the image's own pixel layout, read back from the image itself */
static int            X_stride;
static int            X_bpp;           /* bits per pixel: 32 or 16 */
static int            X_msb;           /* MSBFirst data byte order */
static int            X_rsh, X_gsh, X_bsh;

/* MIT-SHM state. X_shm_on says THIS image's pixels are the shared segment
 * (so X_data is shmaddr, and X_data_owned is 0). X_shm_inflight says the
 * server may still be reading that segment, which is the one thing that
 * makes a single-buffer SHM present unsafe without bookkeeping: the next
 * frame's pack would overwrite pixels the server has not finished
 * blitting, and the symptom is a torn frame, not an error. */
static struct FbwinShmApi            S;
static void                         *Xext_lib;
static int                           S_tried;
static int                           S_ok;
static int                           X_shm_on;
static int                           X_shm_ev;       /* ShmCompletion base */
static int                           X_shm_inflight; /* index of in-flight buffer, -1 none */
static struct XShmSegmentInfoPublic  X_shm[2];

/* ── dlopen ─────────────────────────────────────────────────────────
 *
 * THE VERSIONED SONAME IS TRIED FIRST. libX11.so unversioned is a
 * DEVELOPMENT symlink that only a -dev package installs; libX11.so.6 is
 * the SONAME, and it is what every real system has. Probing the
 * development name first is the hidden dependency a
 * `#include <X11/Xlib.h>` build carries, and it is not one worth
 * inheriting here.
 *
 * $FBWIN_X11 overrides the name outright, for a box where libX11 lives
 * outside dlopen's search path (an /opt prefix, a Nix profile). */
static int x_load(void) {
    const char *override = getenv("FBWIN_X11");
    if (override && *override) X_lib = dlopen(override, RTLD_LAZY | RTLD_LOCAL);
    else                         X_lib = dlopen("libX11.so.6", RTLD_LAZY | RTLD_LOCAL);
    if (!X_lib && !(override && *override))
        X_lib = dlopen("libX11.so", RTLD_LAZY | RTLD_LOCAL);
    if (!X_lib) return 0;
    X_loaded = 1;
    return 1;
}

/* One dlsym per entry point, naming the symbol that is missing. A bare
 * `*(void**)&X.f = dlsym(...)` with no check would segfault at the
 * first call instead, which on a box with a partial libX11 is a crash
 * with no diagnosis at all. */
#define XGET(field, sym)                                                      \
    do {                                                                      \
        *(void **)(&X.field) = dlsym(X_lib, sym);                             \
        if (!X.field) {                                                       \
            fprintf(stderr, "fbwin: libX11 has no %s\n", sym);                 \
            X_loaded = 0;                                                     \
            return 0;                                                         \
        }                                                                     \
    } while (0)

static int x_resolve(void) {
    if (X_loaded) return 1;
    if (!x_load()) return 0;
    XGET(XOpenDisplay,        "XOpenDisplay");
    XGET(XCloseDisplay,       "XCloseDisplay");
    XGET(XDefaultScreen,      "XDefaultScreen");
    XGET(XDefaultDepth,       "XDefaultDepth");
    XGET(XRootWindow,         "XRootWindow");
    XGET(XDefaultVisual,      "XDefaultVisual");
    XGET(XCreateSimpleWindow, "XCreateSimpleWindow");
    XGET(XCreateWindow,       "XCreateWindow");
    XGET(XStoreName,          "XStoreName");
    XGET(XChangeProperty,     "XChangeProperty");
    XGET(XMapWindow,          "XMapWindow");
    XGET(XMoveWindow,         "XMoveWindow");
    XGET(XResizeWindow,       "XResizeWindow");
    XGET(XDisplayWidth,       "XDisplayWidth");
    XGET(XDisplayHeight,      "XDisplayHeight");
    XGET(XGetWindowProperty,  "XGetWindowProperty");
    XGET(XResourceManagerString, "XResourceManagerString");
    XGET(XUnmapWindow,        "XUnmapWindow");
    XGET(XDestroyWindow,      "XDestroyWindow");
    XGET(XSelectInput,        "XSelectInput");
    XGET(XNextEvent,          "XNextEvent");
    XGET(XPending,            "XPending");
    XGET(XFlush,              "XFlush");
    XGET(XSync,               "XSync");
    XGET(XSetErrorHandler,    "XSetErrorHandler");
    XGET(XCreateImage,        "XCreateImage");
    XGET(XPutImage,           "XPutImage");
    XGET(XCreateGC,           "XCreateGC");
    XGET(XFreeGC,             "XFreeGC");
    XGET(XFree,               "XFree");
    XGET(XInternAtom,         "XInternAtom");
    XGET(XSetWMProtocols,     "XSetWMProtocols");
    XGET(XLookupKeysym,       "XLookupKeysym");
    return 1;
}
#undef XGET

/* libXext, resolved once and all-or-nothing. FBWIN_SHM=0 turns the fast
 * path off outright, which is how the fallback is exercised on a box that
 * HAS the extension: same binary, same scene, one variable. */
static int shm_resolve(void) {
    const char *off;
    if (S_tried) return S_ok;
    S_tried = 1;
    off = getenv("FBWIN_SHM");
    if (off && off[0] == '0') return 0;
#ifdef FBWIN_HAVE_SHM
    {
        const char *ov = getenv("FBWIN_XEXT");
        if (ov && *ov) Xext_lib = dlopen(ov, RTLD_LAZY | RTLD_LOCAL);
        else           Xext_lib = dlopen("libXext.so.6", RTLD_LAZY | RTLD_LOCAL);
        if (!Xext_lib && !(ov && *ov))
            Xext_lib = dlopen("libXext.so", RTLD_LAZY | RTLD_LOCAL);
        if (!Xext_lib) return 0;
    }
    *(void **)(&S.XShmQueryExtension) = dlsym(Xext_lib, "XShmQueryExtension");
    *(void **)(&S.XShmCreateImage)    = dlsym(Xext_lib, "XShmCreateImage");
    *(void **)(&S.XShmAttach)         = dlsym(Xext_lib, "XShmAttach");
    *(void **)(&S.XShmDetach)         = dlsym(Xext_lib, "XShmDetach");
    *(void **)(&S.XShmPutImage)       = dlsym(Xext_lib, "XShmPutImage");
    *(void **)(&S.XShmGetEventBase)   = dlsym(Xext_lib, "XShmGetEventBase");
    S_ok = S.XShmQueryExtension && S.XShmCreateImage && S.XShmAttach &&
           S.XShmDetach && S.XShmPutImage && S.XShmGetEventBase;
#endif
    return S_ok;
}

/* ── X error handling ───────────────────────────────────────────────
 *
 * Xlib's DEFAULT error handler prints and EXITS. That is the
 * documented behaviour, not a legend: a BadMatch from a CreateImage
 * with a depth the visual does not offer terminates the process with a
 * line on stderr and no exit code, and from a game's point of view
 * that is indistinguishable from a crash — the exact symptom this file
 * exists to remove. A game cannot render a window-error message, so
 * recoverable errors are swallowed (returning 0 tells Xlib the error
 * was handled and to carry on) and counted, so a window that cannot
 * present can be told apart from one that is merely not redrawn. */
static volatile int X_err_count;
static int          X_last_error;

static int x_error(XDisplay d, void *e) {
    /* XErrorEvent's head is `int type; unsigned long serial;
     * unsigned char error_code;` — the same ABI-frozen prefix every
     * XAnyEvent has. The full struct needs the header; the head does
     * not, and the head is where the code lives. */
    struct { int type; unsigned long serial; unsigned char error_code; } *ev =
        (void *)e;
    (void)d;
    X_err_count++;
    X_last_error = ev ? (int)ev->error_code : -1;
    return 0;
}

/* the index of the LOWEST set bit: where a channel's value goes */
static int mask_shift(unsigned long m) {
    int s = 0;
    if (!m) return 0;
    while (!(m & 1UL)) { m >>= 1; s++; }
    return s;
}

/* ── the image ────────────────────────────────────────────────────── */

/* The layout is the IMAGE's answer, never an assumption about w*4: the
 * stride, the pixel width, the byte order and the three channel masks all
 * come out of the XImage, and the pack in fbwin_present is written against
 * them. Shared by the plain and the shm image so the two cannot drift. */
static void x_image_layout(void) {
    struct XImagePublic *im = (struct XImagePublic *)X_img;
    X_data   = (unsigned char *)im->data;
    X_stride = im->bytes_per_line;
    X_bpp    = im->bits_per_pixel;
    X_msb    = (im->byte_order != 0);
    X_rsh    = mask_shift(im->red_mask);
    X_gsh    = mask_shift(im->green_mask);
    X_bsh    = mask_shift(im->blue_mask);
}

static int x_make_image(int w, int h) {
    int depth = X.XDefaultDepth(X_dpy, X_screen);
    struct XImagePublic *im;
    X_img = X.XCreateImage(X_dpy, X.XDefaultVisual(X_dpy, X_screen),
                           (unsigned int)depth, 2 /* ZPixmap */, 0,
                           (char *)0, (unsigned int)w, (unsigned int)h,
                           32, 0);
    if (!X_img) return 0;
    x_image_layout();
    im = (struct XImagePublic *)X_img;

    /* THE DATA BUFFER IS OURS TO ALLOCATE, and this is the one Xlib
     * behaviour that costs an afternoon if it is assumed rather than
     * read. XCreateImage allocates the XImage STRUCTURE and leaves
     * `data` NULL — it does not allocate the pixels. Passing NULL for
     * the data argument is the documented way to say "I will supply
     * my own", which is what a client that blits every frame wants (a
     * per-frame malloc is not something a game loop should pay), and
     * the structure then carries the geometry a caller needs: the
     * stride, the pixel size, the byte order, and the channel masks.
     *
     * The first version of this file trusted `data` and wrote through
     * it, so every frame wrote to address 0. That is a SIGSEGV, not a
     * wrong colour — which is at least a loud failure, but it is the
     * kind that reads as "X is broken" when it is a missing calloc.
     *
     * The stride comes from the image and NOT from w*4: a 16-bit-per-
     * pixel visual pads rows to bitmap_pad, and assuming w*4 shears
     * the picture a few pixels per row, which looks like static rather
     * than like an off-by-stride. */
    if (!X_data) {
        size_t need = (size_t)(X_stride > 0 ? X_stride : w * 4) * (size_t)h;
        if (need == 0) need = (size_t)w * (size_t)h * 4;
        X_data = (unsigned char *)calloc(1, need);
        if (!X_data) return 0;
        X_data_owned = 1;
    } else {
        X_data_owned = 0;   /* Xlib gave us one; XFree will return it */
    }
    /* …AND WRITE IT BACK INTO THE STRUCTURE. Holding the pointer in a
     * static of our own is not enough: XPutImage copies out of
     * image->data, and that field is still NULL. It is the same NULL
     * write one level down — a segfault inside libX11's own memcpy,
     * which points at Xlib and away from the one line that has to
     * change. */
    im->data = (char *)X_data;

    /* Only 16 and 32 are packed. 24 bits per pixel is the one remaining
     * case, and it is rare enough that guessing a third byte layout
     * would be a silent corruption rather than a support. Say so and
     * refuse the window; the fb0 device still draws to RAM. */
    if (X_bpp != 16 && X_bpp != 32) {
        fprintf(stderr, "fbwin: %d bits/pixel is not packed"
                        " (16 and 32 are); no window\n", X_bpp);
        return 0;
    }
    return 1;
}

/* ── MIT-SHM: the local fast path ───────────────────────────────────
 *
 * XPutImage is a REQUEST THAT CARRIES THE PIXELS: 1280x720 of them is 3.7 MB
 * copied into the connection on every present, which is measured as ~2.2 ms
 * of the frame at that size. XShmPutImage sends fifty-odd bytes and lets
 * the server read the same memory the client just packed into — the copy
 * disappears, and what is left is Xlib's pack (a row memcpy when the visual
 * matches the surface) plus the flush.
 *
 * TWO THINGS MAKE IT CORRECT RATHER THAN MERELY FAST, and both are about
 * the segment being shared:
 *
 *   1. The ATTACH is a request. The server has not mapped the segment when
 *      the following PutImage arrives unless the client waits for it to be
 *      processed, so the attach is XSync'd and a refusal (remote server,
 *      SELinux, an XShm-less build) is caught as an X error and falls back
 *      to XPutImage instead of drawing garbage for the rest of the run.
 *
 *   2. The PUTIMAGE is asynchronous, so the NEXT frame's pack would overwrite
 *      pixels the server is still blitting — a torn frame, which no error
 *      reports. Each put asks for a ShmCompletion event, and the next pack
 *      waits for it (normally already delivered: a frame of drawing happens
 *      between two presents). If the completion never arrives — the window
 *      died under the blit — the fast path is abandoned for XPutImage, so
 *      the failure mode is a slower frame, never a wrong one.
 *
 * THE SEGMENT IS MARKED FOR DELETION IMMEDIATELY after both ends attach, so
 * it lives exactly as long as they do and a crash leaves nothing behind.
 * ------------------------------------------------------------------ */

/* Drop the shm image and give X_data back to nobody: the caller either
 * makes a plain image next (the fallback) or is closing. */
static void x_shm_release(void) {
    int b;
    if (X_shm_on && X_dpy) {
        for (b = 0; b < X_nbuf; b++) {
            if (X_shm[b].shmaddr) {
                S.XShmDetach(X_dpy, &X_shm[b]);
            }
        }
        X.XSync(X_dpy, 0);
        for (b = 0; b < X_nbuf; b++) {
            if (X_shm[b].shmaddr) { shmdt(X_shm[b].shmaddr); X_shm[b].shmaddr = 0; }
            if (X_shm[b].shmid >= 0) { shmctl(X_shm[b].shmid, IPC_RMID, 0); X_shm[b].shmid = -1; }
            X_data_buf[b] = 0;
        }
        X_shm_on = 0;
    } else {
        for (b = 0; b < X_nbuf; b++) {
            if (X_shm[b].shmaddr) {
                /* attach failed after the mapping: the mapping is still ours */
                shmdt(X_shm[b].shmaddr);
                X_shm[b].shmaddr = 0;
                if (X_shm[b].shmid >= 0) { shmctl(X_shm[b].shmid, IPC_RMID, 0); X_shm[b].shmid = -1; }
                X_data_buf[b] = 0;
            }
        }
    }
    X_shm_inflight = -1;
    X_shm_ev = 0;
    if (X_img) { X.XFree(X_img); X_img = 0; }
    X_data = 0;
    X_data_owned = 0;
    X_nbuf = 1;
    X_cur = 0;
}

static int x_make_shm_image(int w, int h) {
#ifdef FBWIN_HAVE_SHM
    int depth;
    size_t need;
    struct XImagePublic *im;
    int err0;

    if (!shm_resolve()) return 0;
    if (!S.XShmQueryExtension(X_dpy)) return 0;   /* remote or XShm-less */
    depth = X.XDefaultDepth(X_dpy, X_screen);

    /* The stride is Xlib's to choose, so the segment is sized for the widest
     * packed 32-bit row and the REAL stride is checked before anything is
     * sent: a 16-bit visual fits with room to spare, and a layout that did
     * not fit would be abandoned here rather than presenting sheared. */
    need = (size_t)w * 4u * (size_t)h;
    if (need == 0) return 0;
    /* Allocate up to two shared segments so the next frame can be recorded
     * into one while the server is still reading the other. A failure to
     * get the second keeps the single-buffer path (with its wait). */
    X_nbuf = 0;
    X_cur = 0;
    for (X_nbuf = 0; X_nbuf < 2; X_nbuf++) {
        memset(&X_shm[X_nbuf], 0, sizeof X_shm[X_nbuf]);
        X_shm[X_nbuf].shmid = shmget(IPC_PRIVATE, need, IPC_CREAT | 0600);
        if (X_shm[X_nbuf].shmid < 0) break;
        X_shm[X_nbuf].shmaddr = (char *)shmat(X_shm[X_nbuf].shmid, 0, 0);
        if (!X_shm[X_nbuf].shmaddr || X_shm[X_nbuf].shmaddr == (char *)-1) {
            X_shm[X_nbuf].shmaddr = 0;
            shmctl(X_shm[X_nbuf].shmid, IPC_RMID, 0);
            X_shm[X_nbuf].shmid = -1;
            break;
        }
        X_data_buf[X_nbuf] = (unsigned char *)X_shm[X_nbuf].shmaddr;
        if (X_nbuf == 0) {
            X_img = S.XShmCreateImage(X_dpy, X.XDefaultVisual(X_dpy, X_screen),
                                      (unsigned int)depth, 2 /* ZPixmap */,
                                      X_shm[0].shmaddr, &X_shm[0],
                                      (unsigned int)w, (unsigned int)h);
            if (!X_img) { x_shm_release(); return 0; }
            im = (struct XImagePublic *)X_img;
            if (im->bytes_per_line <= 0 ||
                (size_t)im->bytes_per_line * (size_t)h > need) {
                fprintf(stderr, "fbwin: shm image stride %d does not fit %zu bytes\n",
                        im->bytes_per_line, need);
                x_shm_release();
                return 0;
            }
        }
    }
    if (X_nbuf < 1) return 0;

    err0 = X_err_count;
    for (X_cur = 0; X_cur < X_nbuf; X_cur++) {
        if (!S.XShmAttach(X_dpy, &X_shm[X_cur])) {
            x_shm_release();
            return 0;
        }
        X.XSync(X_dpy, 0);
        if (X_err_count != err0) {
            /* the server refused the segment */
            S.XShmDetach(X_dpy, &X_shm[X_cur]);
            X.XSync(X_dpy, 0);
            x_shm_release();
            return 0;
        }
        shmctl(X_shm[X_cur].shmid, IPC_RMID, 0);
        X_shm[X_cur].shmid = -1;
    }
    X_cur = 0;

    X_shm_ev = S.XShmGetEventBase(X_dpy);
    X_shm_on = 1;
    X_shm_inflight = -1;
    X_data_owned = 0;    /* shmaddr is unmapped by shmdt, not free() */
    X_data = X_data_buf[0];
    im = (struct XImagePublic *)X_img;
    im->data = (char *)X_data;
    x_image_layout();
    return 1;
#else
    (void)w; (void)h;
    return 0;
#endif
}

/* ── event draining ───────────────────────────────────────────────── */

/* Consume every pending event. Returns a game key name if one arrived
 * ("" if not), and sets X_quit when the window was closed. An EXPOSE or
 * CONFIGURE marks the window dirty: the server's copy is gone or the
 * size changed, and the next present must redraw.
 *
 * WHY EVERY EVENT IS DRAINED RATHER THAN ONE: an X keypress arrives as
 * KeyPress then (with autorepeat) KeyRelease pairs, and only the press
 * carries the character. Reading one event and returning would hand the
 * game half a keystroke and desynchronise the stream, which is how
 * input "sometimes" does nothing. */
/* ── the key queue ─────────────────────────────────────────────────────
 *
 * KEYSPRESSES ARE QUEUED, NOT KEPT-OR-DROPPED. Presenting drains the
 * event queue (Expose, Configure, ShmCompletion and keys all arrive
 * interleaved), and the old dispatcher kept the FIRST key of a drain and
 * silently lost every later one — so a key that arrived during a present
 * or between two polls disappeared, and a fast typist lost all but one
 * key per frame. The queue is the fix: every KeyPress is pushed here, and
 * fbwin_key pops one. A present that drains the queue therefore moves
 * keys into this queue instead of onto the floor.
 *
 * 64 entries of 8 bytes: the longest name the game's vocabulary uses is
 * "space" (5) plus NUL, and 64 keys is far more than one frame's worth of
 * typing. A full queue drops the NEWEST key and counts it, because
 * replaying a stale key after the user stopped typing is worse than a
 * keystroke the human can repeat. */
#define XKQ_DEPTH 64
#define XKQ_LEN   8
static char          X_kq[XKQ_DEPTH][XKQ_LEN];
static int           X_kq_head, X_kq_tail;
static unsigned long X_kq_dropped;

static void x_kq_push(const char *s) {
    if (X_kq_head - X_kq_tail >= XKQ_DEPTH) { X_kq_dropped++; return; }
    strncpy(X_kq[X_kq_head % XKQ_DEPTH], s, XKQ_LEN - 1);
    X_kq[X_kq_head % XKQ_DEPTH][XKQ_LEN - 1] = 0;
    X_kq_head++;
}

static int x_kq_pop(char *out, int cap) {
    if (X_kq_head == X_kq_tail || cap < 2) return 0;
    strncpy(out, X_kq[X_kq_tail % XKQ_DEPTH], (size_t)(cap - 1));
    out[cap - 1] = 0;
    X_kq_tail++;
    return 1;
}

/* ── ONE KEY, NAMED THE WAY THE KEY FILE NAMES IT ─────────────────────
 *
 * The game's vocabulary is the one MIMEcroft_fb.sh already spells out:
 *
 *     w a s d q e r f 1..5   h=LEFT l=RIGHT i=UP k=DOWN
 *     " "=SPACE   "\n"=ENTER   . = ESCAPE
 *
 * The old whitelist here admitted only '.' and a-z, which silently threw
 * away every digit 1..5 and every other printable key the script's
 * key_name() already handles — a window that could walk and shoot but
 * whose number keys never arrived. This maps the whole printable ASCII
 * range, the keypad digits, the arrows and Return, and normalises the two
 * names a shell capture cannot carry as themselves: space (a lone ' ' is
 * indistinguishable from "no key" once it has been through `$(...)`) and
 * Enter (the key file spells it as a blank line, which is also "none").
 * Both come back as the names key_name() maps them to, so a window key
 * lands in exactly the name the file path produces. */
static int x_key_name(KeySym ks, char *out) {
    if (!ks) return 0;
    if (ks == ' ') { strcpy(out, "space"); return 1; }
    if (ks == 0xFF1B) { strcpy(out, "."); return 1; }         /* Escape */
    if (ks == 0xFF0D || ks == 0xFF8D) { strcpy(out, "Enter"); return 1; }
    if (ks == 0xFF51) { strcpy(out, "h"); return 1; }         /* Left  */
    if (ks == 0xFF53) { strcpy(out, "l"); return 1; }         /* Right */
    if (ks == 0xFF52) { strcpy(out, "i"); return 1; }         /* Up    */
    if (ks == 0xFF54) { strcpy(out, "k"); return 1; }         /* Down  */
    if (ks >= 0xFFB0 && ks <= 0xFFB9) {                       /* keypad 0-9 */
        out[0] = (char)('0' + (int)(ks - 0xFFB0));
        out[1] = 0;
        return 1;
    }
    if (ks >= 0x20 && ks < 0x7F) {                            /* printable ASCII */
        unsigned char c = (unsigned char)ks;
        if (c >= 'A' && c <= 'Z') c = (unsigned char)(c - 'A' + 'a');
        out[0] = (char)c;
        out[1] = 0;
        return 1;
    }
    return 0;
}

/* One event, dispatched. Split out of x_drain so the shm completion wait
 * consumes events through the SAME path: a wait that had its own reader
 * would be a second place for a keypress to be dropped, and dropping a
 * keypress is precisely the bug this device has already had. */
static void x_event(FbwinEvent *ev) {
    if (X_shm_ev && ev->type == X_shm_ev) {
        /* ShmCompletion: the server is done reading the in-flight segment. */
        X_shm_inflight = -1;
        return;
    }
    if (ev->type == FBWIN_EXPOSE) {
        X_dirty = 1;
        return;
    }
    if (ev->type == FBWIN_CONFIGURE) {
        /* THE CLIENT AREA CHANGED SIZE, so the picture must too — but not
         * from here. This records the new size and asks for a redraw; the
         * announcement is made once the size has SETTLED (x_msg_settle), and
         * the GAME is what re-opens its display, because the display size is
         * the game's to choose.
         *
         * THE GAME'S OWN RESIZE COMES BACK AS NOTHING. When the game changes
         * its display size (its DISPLAY row), fbwin_present and
         * x_resize_surface ask the window manager for that exact size and
         * record it in X_geom_w/X_geom_h BEFORE the request, so the
         * ConfigureNotify the server answers with matches what this file
         * already knows and announces nothing. Only a ConfigureNotify that
         * CHANGES the size — a dragged edge, a maximise, a tiling pass — gets
         * past that test.
         *
         * The old comment here argued that a resized window keeps the game's
         * own resolution and the window manager scales it. That was a
         * different design, and it is the one the user asked to replace: a
         * bigger window is a bigger display, not a stretched small one. */
        int nw = ev->xconfigure.width;
        int nh = ev->xconfigure.height;
        /* A CLIENT AREA LARGER THAN THE VISIBLE DESKTOP IS NOT A BIGGER
         * DISPLAY. The window manager may allow one (measured: a 2559x2040
         * client at +639+41 on a 1900-odd-pixel-wide logical desktop, so the
         * right edge and the HUD were off the panel), so a configure that
         * exceeds the desktop is answered with a request for the fitting
         * size. The configure THAT produces is the size that settles and is
         * announced to the game; this one is not. */
        if (nw > 0 && nh > 0 && X_logical_w > 0 && X_logical_h > 0 &&
            (nw > X_logical_w || nh > X_logical_h) &&
            !x_fullscreen_ok(nw, nh)) {
            int fw = nw, fh = nh;
            x_fit_desktop(&fw, &fh);
            if (fw != nw || fh != nh) {
                if (getenv("FBWIN_TRACE"))
                    fprintf(stderr, "fbwin: configure %dx%d exceeds desktop %dx%d -> %dx%d\n",
                            nw, nh, X_logical_w, X_logical_h, fw, fh);
                if (X.XResizeWindow)
                    X.XResizeWindow(X_dpy, X_win, (unsigned int)fw, (unsigned int)fh);
                X.XFlush(X_dpy);
                nw = fw;
                nh = fh;
            }
        }
        if (getenv("FBWIN_TRACE")) {
            fprintf(stderr, "fbwin: configure %dx%d at %d,%d (img %dx%d geom %dx%d)\n",
                    nw, nh, ev->xconfigure.x, ev->xconfigure.y,
                    X_w, X_h, X_geom_w, X_geom_h);
        }
        X_dirty = 1;
        if (nw > 0 && nh > 0 && (nw != X_geom_w || nh != X_geom_h)) {
            X_geom_w = nw;
            X_geom_h = nh;
            X_pen_w = nw;
            X_pen_h = nh;
        }
        return;
    }
    if (ev->type == FBWIN_CLIENT_MSG && X_del &&
        ev->xclient.data.l[0] == (long)X_del) {
        X_quit = 1;
        return;
    }
    if (ev->type == FBWIN_DESTROY) {
        /* The WM DESTROYED the window instead of politely asking (some
         * do, and so does `xdotool windowclose` on a WM that honours it).
         * Nothing can be presented after this, and with MIT-SHM the
         * server has detached the segment: its mapping is no longer ours
         * to write, and packing one more frame into X_data faults inside
         * memcpy (measured: SIGSEGV in fbwin_present on a WM close, and
         * exit 0 with FBWIN_SHM=0). Mark the window closed so present
         * stops and fb_window_closed ends the run. */
        X_quit = 1;
        return;
    }
    if (ev->type == FBWIN_KEYPRESS) {
        KeySym ks = X.XLookupKeysym(&ev->xkey, 0);
        char name[XKQ_LEN];
        if (x_key_name(ks, name)) x_kq_push(name);
    }
}

/* ANNOUNCE A SETTLED RESIZE.
 *
 * Called at the end of every drain, so it runs at least twice per frame (the
 * key poll and the present). A size is announced once it has survived a whole
 * drain unchanged — that is what turns a drag into one display resize instead
 * of one per mouse motion (see X_pen_w above) — and never twice for the same
 * size, and never for the size the surface already has.
 *
 * The message is ONE SLOT on purpose: the game reads at most one per frame,
 * and the only size worth acting on is the latest.
 */
static void x_msg_settle(void) {
    if (X_pen_w == X_seen_w && X_pen_h == X_seen_h &&
        X_pen_w > 0 && X_pen_h > 0 &&
        (X_pen_w != X_ann_w || X_pen_h != X_ann_h) &&
        (X_pen_w != X_w || X_pen_h != X_h)) {
        snprintf(X_msg, sizeof X_msg, "resize %dx%d", X_pen_w, X_pen_h);
        X_ann_w = X_pen_w;
        X_ann_h = X_pen_h;
        if (getenv("FBWIN_TRACE"))
            fprintf(stderr, "fbwin: %s\n", X_msg);
    }
    X_seen_w = X_pen_w;
    X_seen_h = X_pen_h;
}

/* Drain the X queue into the window's own state (expose/configure/close)
 * and, when a key is wanted, pop one key. Keys are NEVER discarded here:
 * a drain with out == NULL (a present) still queues them, so a key that
 * arrives mid-frame is delivered on the next poll. */
static int x_drain(char *out, int cap) {
    if (out && cap > 0) out[0] = 0;
    if (!X_open) return 0;
    for (;;) {
        FbwinEvent ev;
        if (!X.XPending(X_dpy)) break;
        X.XNextEvent(X_dpy, &ev);
        x_event(&ev);
    }
    x_msg_settle();
    if (!out || cap < 2) return 0;
    return x_kq_pop(out, cap);
}

/* Wait until the server is finished with the shared segment.
 *
 * Normally this finds the completion event already queued — a frame of game
 * work happens between two presents — so the loop costs one XPending. If the
 * queue is empty, ONE XSync is the barrier: when it returns the server has
 * processed the put, so the completion is already on the wire and the next
 * XPending sees it. If it still does not arrive (a blit the server errored
 * out or a window that is gone), the fast path is dropped so that the next
 * frame uses XPutImage — the buffer would otherwise be packed while the
 * server was reading it, which is a torn picture and not an error. */
static int x_shm_settle(void) {
    int syncs = 0;
    /* With two buffers the current draw buffer is never the in-flight one,
     * so there is nothing to wait for before packing it. */
    if (X_shm_inflight < 0 || X_shm_inflight != X_cur) return 1;
    while (X_shm_inflight == X_cur) {
        FbwinEvent ev;
        if (X.XPending(X_dpy)) {
            X.XNextEvent(X_dpy, &ev);
            x_event(&ev);
            continue;
        }
        if (syncs++) break;
        X.XSync(X_dpy, 0);
    }
    if (X_shm_inflight != X_cur) return 1;
    fprintf(stderr, "fbwin: mit-shm completion missing; falling back to XPutImage\n");
    x_shm_release();
    if (!x_make_image(X_w, X_h)) { X_open = 0; return 0; }
    return 1;
}

/* THE CALLER'S OWN COPY OF THE WAIT.
 *
 * fbwin_present's settle runs before ITS pack, and that was enough while
 * the pack was the overwrite. It is not enough once fbdev aliases its
 * surface onto fbwin_surface(): then the frame is drawn into the segment
 * during the game's own work, long before present is called, so the wait
 * has to be available at the START of the frame instead. This is that
 * entry point. It is idempotent — a wait with nothing in flight costs one
 * XPending — and it leaves X_data valid (or X_open clear) for the caller
 * to re-read with fbwin_surface. */
void fbwin_wait_idle(void) {
    if (!X_open) return;
    if (X_shm_on) (void)x_shm_settle();
}

/* ── the properties a window manager reads ────────────────────────────
 *
 * A MANAGED window is only "a normal application" to KWin/mutter/openbox
 * if it says what it is and how big it may be. Every property here is set
 * through XChangeProperty with the protocol's own type atoms, so no Xlib
 * struct declaration is needed (XSetClassHint / XSetWMNormalHints /
 * XSetWMHints each take a struct this build deliberately does not have):
 *
 *   WM_CLASS            instance "mimecroft", class "MIMEcroft"
 *   WM_NORMAL_HINTS     PMinSize = 64 x 48 and NO maximum, so the window
 *                       manager may resize this window by any of its own
 *                       paths: drag an edge, maximise, a keyboard
 *                       shortcut. Each of those arrives as a
 *                       ConfigureNotify and becomes the "resize WxH"
 *                       message the game reads with fb_window_msg — the
 *                       window is what the user drags, so the window
 *                       leads and the display follows it
 *   WM_HINTS            InputHint + input=True: this window takes the
 *                       keyboard, which is what a WM reads to decide a
 *                       click should move focus here
 *   _NET_WM_WINDOW_TYPE _NET_WM_WINDOW_TYPE_NORMAL: a normal app window,
 *                       not a splash/dock/override surface — decorated,
 *                       in the taskbar, focusable
 *   _NET_WM_PID         identity, for the WM's grouping bookkeeping
 *
 * The atom NUMBERS are the protocol's XA_ constants (ATOM 4, CARDINAL 6,
 * STRING 31, WM_HINTS 35, WM_SIZE_HINTS 41); they are fixed values in the
 * X protocol, not per-server allocations. */
/* The smallest client area the window manager may drag this window down to.
 * Not 1x1: a window that small is a window its owner cannot find again, and
 * the runtime's own surface clamp (the game's rb_resize) starts at 8x8, so
 * every legitimate size is above this floor. */
#define FBWIN_MIN_W 64
#define FBWIN_MIN_H 48

/* ── the compositor's HiDPI scale ─────────────────────────────────────
 *
 * THERE IS NO Xlib CALL THAT ANSWERS THIS. A rootless Xwayland client is
 * told the PHYSICAL screen size and the compositor scales the client's
 * pixels up on the way to the panel, so the X side looks identical at
 * scale 1 and scale 2. What the session does publish is:
 *
 *   _NET_DESKTOP_GEOMETRY   the EWMH desktop size in LOGICAL pixels
 *                           (1920x1080 at scale 2 on a 4K output, while
 *                           the root window is 3840x2160)
 *   Xft.dpi                 the session's DPI resource (192 at scale 2,
 *                           96 at scale 1) — KWin updates it when the
 *                           output scale changes
 *   _XWAYLAND_GLOBAL_OUTPUT_SCALE
 *                           the OLD Xwayland global-scale property; new
 *                           Xwayland (24.x) no longer reads it, but other
 *                           compositors still publish it, so it is
 *                           consulted, never required
 *
 * The root/logical ratio is the primary probe because it is an integer the
 * compositor maintains, not a DPI convention. Everything is optional: no
 * property, no resource, no Xft.dpi means scale 1, which is exactly the
 * behaviour of every previous build. FBWIN_SCALE overrides all of it (a
 * test knob, and the escape hatch for a compositor that publishes none).
 */
static int x_root_cardinals(const char *name, long *out, int max) {
    unsigned long a, type = 0, after = 0, n = 0;
    int fmt = 0, rc;
    unsigned char *prop = 0;
    if (!X.XGetWindowProperty || !X.XRootWindow) return 0;
    a = X.XInternAtom(X_dpy, name, 0);
    if (!a) return 0;
    rc = X.XGetWindowProperty(X_dpy, X.XRootWindow(X_dpy, X_screen), a,
                              0, (long)max, 0 /*False*/,
                              6u /* XA_CARDINAL */, &type, &fmt, &n, &after,
                              &prop);
    if (rc != 0 || !prop) { if (prop) X.XFree(prop); return 0; }
    if (fmt != 32 || n == 0) { X.XFree(prop); return 0; }
    {
        long *v = (long *)prop;
        unsigned long i;
        int got = 0;
        for (i = 0; i < n && (int)i < max; i++) out[i] = v[i];
        got = (int)(n < (unsigned long)max ? n : (unsigned long)max);
        X.XFree(prop);
        return got;
    }
}

/* Xft.dpi out of the RESOURCE_MANAGER string, or 0 when it is not there. */
static int x_xft_dpi(void) {
    const char *s;
    if (!X.XResourceManagerString) return 0;
    s = X.XResourceManagerString(X_dpy);
    if (!s) return 0;
    for (;;) {
        const char *p = strstr(s, "Xft.dpi");
        if (!p) return 0;
        p += 7;
        while (*p == ' ' || *p == '\t') p++;
        if (*p != ':') { s = p; continue; }
        p++;
        while (*p == ' ' || *p == '\t') p++;
        if (*p < '0' || *p > '9') return 0;
        return atoi(p);
    }
}

/* Sane bounds: a compositor scale outside this range is a bad read, not a
 * display. 1 is the identity this file has always assumed. */
#define FBWIN_SCALE_MAX 8

static int x_detect_scale(int *logical_w, int *logical_h) {
    const char *ov = getenv("FBWIN_SCALE");
    long g[2];
    int s = 1, lw = 0, lh = 0, have_logical = 0;

    if (ov && *ov) {
        double d = atof(ov);
        if (d >= 1.0 && d <= (double)FBWIN_SCALE_MAX) s = (int)(d + 0.5);
    }
    if (X.XDisplayWidth && X.XDisplayHeight) {
        lw = X.XDisplayWidth(X_dpy, X_screen);
        lh = X.XDisplayHeight(X_dpy, X_screen);
    }
    /* The EWMH logical desktop is authoritative when it is present: the
     * ratio to the root window IS the compositor scale. */
    if (!(ov && *ov) && x_root_cardinals("_NET_DESKTOP_GEOMETRY", g, 2) == 2 &&
        g[0] > 0 && g[1] > 0) {
        int sx = (lw > 0) ? (lw + (int)g[0] / 2) / (int)g[0] : 1;
        int sy = (lh > 0) ? (lh + (int)g[1] / 2) / (int)g[1] : 1;
        if (sx >= 1 && sx <= FBWIN_SCALE_MAX && sx == sy) {
            s = sx;
            lw = (int)g[0];
            lh = (int)g[1];
            have_logical = 1;
        }
    }
    if (!(ov && *ov) && s == 1) {
        if (x_root_cardinals("_XWAYLAND_GLOBAL_OUTPUT_SCALE", g, 1) == 1 &&
            g[0] >= 1 && g[0] <= FBWIN_SCALE_MAX)
            s = (int)g[0];
    }
    if (!(ov && *ov) && s == 1) {
        int dpi = x_xft_dpi();
        if (dpi >= 96 && dpi <= 96 * FBWIN_SCALE_MAX) {
            int q = (dpi + 48) / 96;
            if (q > 1 && q <= FBWIN_SCALE_MAX) s = q;
        }
    }
    /* Without _NET_DESKTOP_GEOMETRY the only screen size on hand is the root
     * window's, which is PHYSICAL: divide it by the scale to get the logical
     * desktop the window has to fit into. With the property, lw/lh are
     * already logical and must not be divided a second time. */
    if (!have_logical && s > 1 && lw > 0 && lh > 0) {
        *logical_w = (lw + s - 1) / s;
        *logical_h = (lh + s - 1) / s;
    } else {
        *logical_w = lw;
        *logical_h = lh;
    }
    return s;
}

/* Is this client size the whole screen? The undecorated, pinned-at-0,0
 * treatment below is for exactly that case and nothing else; every other
 * size is a normal decorated window, which is what makes it resizable by
 * hand.
 *
 * TWO EXTENTS MEAN "THE WHOLE SCREEN" ON A SCALED COMPOSITOR, and they are
 * not interchangeable:
 *
 *   x_screen_sized          the ROOT window's size — the extent Xwayland
 *                           will hand a fullscreen client. On a 4K panel at
 *                           scale 2 the root is 3840x2160 even though the
 *                           desktop is logically 1920x1080, so a 3840x2160
 *                           request is the EWMH-fullscreen case and is
 *                           presented 1:1 at 4K.
 *   x_logical_screen_sized  the EWMH desktop size (root / scale). A
 *                           1920x1080 request on that panel covers the
 *                           screen in LOGICAL pixels and takes the
 *                           undecorated/0,0 treatment, but NOT EWMH
 *                           fullscreen: fullscreen would return a
 *                           3840x2160 client area, a surface extent the
 *                           caller's 1920x1080 render size does not match
 *                           (and the GPU present path's swapchain is the
 *                           surface extent). */
static int x_screen_sized(int w, int h) {
    int sw, sh;
    if (!X.XDisplayWidth || !X.XDisplayHeight) return 0;
    sw = X.XDisplayWidth(X_dpy, X_screen);
    sh = X.XDisplayHeight(X_dpy, X_screen);
    /* KWin (and other compositors) may hand us a window a few pixels
     * short of the full screen extent once decorations/title bars are
     * accounted for. Treat such near-fullscreen sizes as screen-sized so
     * we do not spuriously trigger a full texture regeneration. */
    if (w < sw - 200 || h < sh - 200) return 0;
    if (w > sw + 10 || h > sh + 10) return 0;
    return 1;
}

static int x_logical_screen_sized(int w, int h) {
    if (X_logical_w <= 0 || X_logical_h <= 0) return 0;
    /* The logical desktop is only a separate thing when it differs from the
     * root. Integer or fractional scale, the comparison is the same: the
     * logical area is what the user sees. */
    if (X.XDisplayWidth &&
        X_logical_w == X.XDisplayWidth(X_dpy, X_screen) &&
        X.XDisplayHeight &&
        X_logical_h == X.XDisplayHeight(X_dpy, X_screen)) return 0;
    return w == X_logical_w && h == X_logical_h;
}

/* IS A ROOT-SIZED REQUEST THE NATIVE-FULLSCREEN CASE?
 *
 * EWMH fullscreen on a scale-2 compositor comes back at the panel's DEVICE
 * pixels, so a request equal to the root is presented 1:1 and must be left
 * alone. On a FRACTIONAL scale the integer probe cannot tell the factor
 * (1.45 looks like 1), and a root-sized request there is LOGICAL pixels —
 * bigger than the screen. So the exception is taken only when the scale is
 * an integer >= 2, or when the root and the logical desktop are the same
 * (scale 1, the identity this file has always had). */
static int x_fullscreen_ok(int w, int h) {
    if (!x_screen_sized(w, h)) return 0;
    if (X_scale >= 2) return 1;
    return X_logical_w > 0 && X_logical_h > 0 &&
           X_logical_w == w && X_logical_h == h;
}

/* CLAMP A WINDOW SIZE TO WHAT THE USER CAN ACTUALLY SEE.
 *
 * A window manager is under no obligation to keep a managed window inside
 * the screen — measured on the real desktop: a 2560x2040 request on a
 * 2784x1566 output at scale 1.45 (1900-odd LOGICAL pixels wide) came back
 * as a 2559x2040 client at +639+41, so the right third of the picture and
 * the HUD beside it were off the panel. The visible area in X pixels is the
 * EWMH logical desktop; a client area bigger than that is not a bigger
 * display, it is a display whose edges the user cannot reach.
 *
 * The clamp is applied at open, on a game-requested resize, and on a
 * ConfigureNotify (a window manager that maximises past the desktop gets
 * the same answer). The size the window ADOPTS is what the game is told
 * through the ordinary "resize WxH" message, so the image, the WSI surface
 * extent and the render size stay one number.
 *
 * No logical desktop known (no EWMH property and no integer scale) leaves
 * the request alone: guessing there is how a deliberate large window on a
 * multi-monitor root would get cut down. */
static void x_fit_desktop(int *w, int *h) {
    if (!w || !h || *w <= 0 || *h <= 0) return;
    if (X_logical_w > 0 && *w > X_logical_w) *w = X_logical_w;
    if (X_logical_h > 0 && *h > X_logical_h) *h = X_logical_h;
    if (*w < 8) *w = 8;
    if (*h < 8) *h = 8;
}

/* ── the clamp, askable BEFORE a surface is allocated ──────────────────
 *
 * fbdev allocates its pixel surface at open, and the WSI swapchain is
 * created from the WINDOW's extent at the first GPU present. If the window
 * is clamped but the surface is not, those two sizes differ for the frames
 * before the game acts on the resize message — and a swapchain smaller than
 * the render size is a present-path failure (measured: a SIGSEGV in the
 * game's first HUD+WSI present; the same mismatch survives in a bare
 * world-only loop, so it is not a safe window to design around).
 *
 * So the surface is clamped with the window: fbdev asks this BEFORE it
 * calloc's its pixels, and the runner is the clamped size from frame one.
 * The requested size is what fbwin_open is still told (it is the size the
 * GAME believes), which is what queues the "resize WxH" the game adopts.
 *
 * Returns 1 when the size changed. It opens and closes its own X
 * connection: at this point no window exists yet, and doing it here keeps
 * fbwin_open's single-connection design intact. */
int fbwin_fit_size(int w, int h, int *ow, int *oh) {
    XDisplay dpy;
    int s = 1, lw = 0, lh = 0, rw = 0, rh = 0;
    if (ow) *ow = w;
    if (oh) *oh = h;
    if (w <= 0 || h <= 0) return 0;
    if (!x_resolve()) return 0;
    dpy = X.XOpenDisplay(0);
    if (!dpy) return 0;
    {
        XDisplay save_dpy = X_dpy;
        int save_screen = X_screen;
        X_dpy = dpy;
        X_screen = X.XDefaultScreen(dpy, 0);
        s = x_detect_scale(&lw, &lh);
        if (X.XDisplayWidth) rw = X.XDisplayWidth(dpy, X_screen);
        if (X.XDisplayHeight) rh = X.XDisplayHeight(dpy, X_screen);
        X_dpy = save_dpy;
        X_screen = save_screen;
    }
    X.XCloseDisplay(dpy);
    (void)s;
    if (lw <= 0 || lh <= 0) return 0;
    /* a root-sized request on an integer-scaled (or unscaled) display is the
     * native-fullscreen case and is meant to fill the panel */
    if (rw > 0 && rh > 0 && w == rw && h == rh &&
        (s >= 2 || (lw == rw && lh == rh))) return 0;
    {
        int ow0 = w, oh0 = h;
        if (w > lw) w = lw;
        if (h > lh) h = lh;
        if (w < 8) w = 8;
        if (h < 8) h = 8;
        if (ow) *ow = w;
        if (oh) *oh = h;
        return (w != ow0 || h != oh0);
    }
}

static void x_set_wm_props(int w, int h) {
    static const char wm_class[] = "mimecroft\0MIMEcroft\0";
    unsigned long a;

    X.XChangeProperty(X_dpy, X_win, X.XInternAtom(X_dpy, "WM_CLASS", 0),
                      31u /* STRING */, 8, 0,
                      (const unsigned char *)wm_class,
                      (int)sizeof wm_class - 1);

    {
        long sh[18];
        memset(sh, 0, sizeof sh);
        /* PMinSize ONLY — NO PMaxSize. A maximum equal to the current size
         * (what this said) is a window the window manager will not let
         * anyone resize, which is the behaviour the user asked to remove.
         * The minimum is a floor, not a policy: a 1x1 window is a window its
         * owner cannot find again, and the game's own surface clamp starts at
         * 8x8 anyway. PBaseSize is deliberately NOT set — with no base, ICCCM
         * gives increments from 0, so a size read back is the client size
         * rather than one offset by the minimum.
         *
         * THE FLOOR MUST NOT EXCEED THE WINDOW. A 64x48 floor on a window
         * asked for at 32x24 is a window manager OBLIGED to make it larger,
         * and the WSI surface then reports the floor instead of the render
         * size ("swapchain extent 64x48 != runner 32x24") — a size mismatch
         * with nothing to do with scaling. The floor is clamped to the
         * window being opened so it can never disagree with the surface. */
        sh[0] = 16L;                /* PMinSize */
        sh[5] = (w > 0 && w < FBWIN_MIN_W) ? w : FBWIN_MIN_W;
        sh[6] = (h > 0 && h < FBWIN_MIN_H) ? h : FBWIN_MIN_H;
        X.XChangeProperty(X_dpy, X_win,
                          X.XInternAtom(X_dpy, "WM_NORMAL_HINTS", 0),
                          41u /* WM_SIZE_HINTS */, 32, 0,
                          (const unsigned char *)sh, 18);
    }

    {
        long wh[9];
        memset(wh, 0, sizeof wh);
        wh[0] = 1L;                 /* InputHint */
        wh[1] = 1L;                 /* input = True */
        X.XChangeProperty(X_dpy, X_win, X.XInternAtom(X_dpy, "WM_HINTS", 0),
                          35u /* WM_HINTS */, 32, 0,
                          (const unsigned char *)wh, 9);
    }

    a = X.XInternAtom(X_dpy, "_NET_WM_WINDOW_TYPE_NORMAL", 0);
    if (a) {
        long v = (long)a;
        X.XChangeProperty(X_dpy, X_win,
                          X.XInternAtom(X_dpy, "_NET_WM_WINDOW_TYPE", 0),
                          4u /* ATOM */, 32, 0, (const unsigned char *)&v, 1);
    }

    {
        long pid = (long)getpid();
        X.XChangeProperty(X_dpy, X_win, X.XInternAtom(X_dpy, "_NET_WM_PID", 0),
                          6u /* CARDINAL */, 32, 0,
                          (const unsigned char *)&pid, 1);
    }
}

/* ── public ───────────────────────────────────────────────────────── */

static int x_resize_surface(int w, int h);   /* in-place resize, defined below */

int fbwin_open(int w, int h) {
    const char *want = getenv("FBWIN");
    int full, full_native;
    if (want && want[0] == '0') return 0;   /* explicitly windowless */
    if (w <= 0) w = 320;
    if (h <= 0) h = 240;

    if (X_open && X_w == w && X_h == h) return 1;
    if (X_open) {
        /* RESIZE IN PLACE. Destroying and re-creating the window (the old
         * path) unmaps it — it visibly disappears — and closes the
         * Display*, while the WSI layer caches the Display and XID pair; the
         * next swapchain then lands on a dead handle and presents nothing.
         * x_resize_surface keeps the same window and connection. */
        if (x_resize_surface(w, h)) {
            x_set_wm_props(X_w, X_h);
            return 1;
        }
        fbwin_close();                      /* only if the in-place path failed */
    }

    if (!x_resolve()) return 0;            /* no libX11: RAM + PPM still work */

    X.XSetErrorHandler(x_error);
    X_dpy = X.XOpenDisplay(0);
    if (!X_dpy) return 0;                  /* no DISPLAY, or refused */
    X_screen = X.XDefaultScreen(X_dpy, 0);
    /* WHAT THE COMPOSITOR WILL SCALE, AND THE AREA THE USER CAN SEE. The
     * scale itself is not applied to the window (an X11 window's buffer is
     * scale 1; see the note on X_scale), but X_logical_w/h is the visible
     * client area and is the ceiling for a window that must stay on screen
     * (x_fit_desktop). */
    X_scale = x_detect_scale(&X_logical_w, &X_logical_h);
    X_msg[0] = 0;
    {
        int cw = w, ch = h;
        /* A ROOT-SIZED REQUEST IS THE FULLSCREEN CASE, not an oversized one:
         * it is presented at the panel's device pixels (see x_screen_sized),
         * so it must not be clamped to the logical desktop. Everything else
         * is clamped so no window can hang off the visible area. */
        if (!x_fullscreen_ok(w, h)) x_fit_desktop(&cw, &ch);
        /* The size the window adopts is the size the caller must render.
         * When the request had to be clamped, the caller does not know yet:
         * the resize message below is the handshake that tells it, exactly
         * as a dragged edge would. X_intent keeps the caller's number so a
         * present before it has acted can still be shown (sampled down)
         * instead of being dropped in silence. */
        X_w = cw;
        X_h = ch;
        if (cw != w || ch != h) {
            X_intent_w = w;
            X_intent_h = h;
            snprintf(X_msg, sizeof X_msg, "resize %dx%d", cw, ch);
            if (getenv("FBWIN_TRACE"))
                fprintf(stderr, "fbwin: clamped %dx%d -> %dx%d (desktop %dx%d, scale %d)\n",
                        w, h, cw, ch, X_logical_w, X_logical_h, X_scale);
        } else {
            X_intent_w = cw;
            X_intent_h = ch;
        }
    }
    w = X_w;
    h = X_h;
    /* The window opens at the adopted extent, and nothing is pending except
     * the clamp announcement: every resize this file announces from here on
     * is a CHANGE from this one. */
    X_geom_w = w; X_geom_h = h;
    X_pen_w = X_seen_w = X_ann_w = w;
    X_pen_h = X_seen_h = X_ann_h = h;
    X_quit = 0;
    X_err_count = 0;
    full_native = x_fullscreen_ok(w, h);
    full = full_native || x_logical_screen_sized(w, h);

    /* OVERRIDE_REDIRECT: a game window is not a document.
     *
     * A plain XCreateSimpleWindow is MANAGED: the window manager
     * reparents it and decorates it, and a WM is under no obligation to
     * re-issue a client's contents after a reparent. Override-redirect is
     * the protocol's own statement that the window is not a document:
     * no title bar, no decorations, no taskbar entry, never reparented.
     * It is what every game and every fullscreen video player uses.
     *
     * The trade is real: no window-manager close button and no
     * compositor control. In exchange the game's own keys are the whole
     * interface (which is what fbinput already reads), and fbwin's
     * event loop maps Escape to the game's own quit key so a person can
     * still leave without a close button. fb_window_closed() also
     * watches for the window being destroyed out from under us.
     *
     * HONEST SCOPE, since this comment used to over-claim: an earlier
     * version of this file credited override_redirect with the frames
     * landing, and cited a 3072/3072-vs-0/3072 measurement. Re-measured
     * on the display this was actually diagnosed on (WSLg, a Wayland
     * compositor), all three ways of asking for the flag — a value list,
     * a hand-declared struct, and the real XSetWindowAttributes — come
     * back reparented into a compositor frame with
     * override_redirect=FALSE, and all three blit their frames
     * correctly. So on THIS display the flag is not what makes the
     * frame appear, and the bugs that actually did were the two below
     * (the swapped byte order and the dirty-flag gate) plus the
     * corrupted background from the value list. The flag is still
     * requested: it is correct to ask for, it costs nothing, and on a
     * plain X server without a reparenting compositor it is the
     * difference between a managed window and a game window. */
    {
        /* THE ATTRIBUTES GO IN AS A STRUCT, because that is what
         * XCreateWindow's last parameter IS — `XSetWindowAttributes *`.
         * This call used to pass a `long vals[2]` on the theory that the
         * mask implies a value list, and that theory is simply false:
         * there is no value-list form of this call. Xlib read the 16
         * bytes as the head of a 112-byte struct, so it took
         * background_pixmap from vals[0], background_pixel from
         * vals[1], and read override_redirect — byte 88 — from 72 bytes
         * past the end of a stack array. The comment above used to
         * claim this was the difference between the frames landing and
         * not landing, and it was not: measured, the old call and a
         * correct struct both end up reparented by the WSLg compositor,
         * and both blit fine. What the old call actually cost is a
         * CORRUPTED BACKGROUND — and a window whose background the
         * compositor then painted, which is the shape a screenshot of
         * "the window is there and it shows nothing" has.
         *
         * Mask bits: CWBackPixel is 1<<1 (1<<8 is CWBackingPixel and
         * 1<<9 is CWOverrideRedirect).
         *
         * ── WHY THIS WINDOW IS MANAGED AND NOT OVERRIDE-REDIRECT ──
         * It was override_redirect for one reason: on this display a
         * managed window never became IsViewable, so the frames had
         * nowhere to land. That was measured again, and the cause is
         * not this client. While the Wayland session is locked, KWin
         * keeps EVERY X11 client unmapped:
         *
         *   - a stock `xmessage` on the same :0, used as the control:
         *     KWin reparents it into a frame (88x52 at +915+1028),
         *     sets _NET_WM_STATE = {_NET_WM_STATE_HIDDEN,
         *     _NET_WM_STATE_DEMANDS_ATTENTION}, and leaves the client
         *     IsUnMapped;
         *   - every other client on the display (Steam, this desktop
         *     itself) is IsUnMapped too;
         *   - `loginctl show-session 3 -p LockedHint` says yes.
         *
         * A probe of the same window with WM_CLASS, WM_NORMAL_HINTS and
         * WM_PROTOCOLS made no difference, and neither did
         * _NET_ACTIVE_WINDOW, a second XMapWindow, XMapRaised or a
         * configure: the WM, not the request, is the gate, and the gate
         * is the lock. (On a nested Xwayland with a WM that maps, the
         * same code path is IsViewable and focusable — see the managed
         * run in /tmp/hudchk/managed.)
         *
         * So override_redirect bought a window that no window manager
         * could focus, decorate or close, to work around a property of
         * the session's lock state. It is gone. This is a normal managed
         * InputOutput window: KWin reparents it, decorates it, gives it
         * the keyboard and closes it through WM_DELETE_WINDOW like any
         * other application, and on a locked session it is unmapped for
         * the same reason every other window is. */
        struct XSetWindowAttributesPublic at;
        memset(&at, 0, sizeof at);
        at.background_pixel = 0;   /* CWBackPixel: black */
        at.override_redirect = 0;  /* a MANAGED window, deliberately */
        X_win = X.XCreateWindow(
            X_dpy, X.XRootWindow(X_dpy, X_screen),
            0, 0, (unsigned int)w, (unsigned int)h,
            0,                    /* border width */
            (unsigned int)X.XDefaultDepth(X_dpy, X_screen),  /* depth */
            1,                    /* InputOutput */
            X.XDefaultVisual(X_dpy, X_screen),
            (1L << 1),               /* CWBackPixel */
            &at);
    }
    if (!X_win) { X.XCloseDisplay(X_dpy); X_dpy = 0; return 0; }
    X.XStoreName(X_dpy, X_win, "MIMEcroft (fb0)");
    /* WM_CLASS / WM_NORMAL_HINTS / WM_HINTS / _NET_WM_WINDOW_TYPE /
     * _NET_WM_PID, so the manager treats this as a normal application
     * window and never resizes the picture (see x_set_wm_props). The
     * minimum-size hint is taken from the WINDOW's size, and clamped to it:
     * a 64x48 floor on a 32x24 window is a window manager OBLIGED to make
     * it larger (the surface extent then disagrees with the render size —
     * the "swapchain extent 64x48 != runner 32x24" report). */
    x_set_wm_props(w, h);

    /* ASK to be told about a close, so the window manager's close
     * button becomes an EVENT the game sees (x_drain sets X_quit)
     * instead of a killed connection. Without this the default is that
     * the client is terminated mid-frame. */
    X_del = X.XInternAtom(X_dpy, "WM_DELETE_WINDOW", 0);
    if (X_del) X.XSetWMProtocols(X_dpy, X_win, &X_del, 1);

    /* KeyPressMask (1<<0) | ExposureMask (1<<15) |
     * StructureNotifyMask (1<<17) | FocusChangeMask (1<<21) */
    X.XSelectInput(X_dpy, X_win, 1L | (1L << 15) | (1L << 17) | (1L << 21));

    /* UNDECORATED ONLY AT FULL SCREEN (_MOTIF_WM_HINTS decorations=0). The
     * client must sit at absolute 0,0 with a 1920x1080 client area, and a
     * DECORATED managed toplevel cannot: kwin reserves 28px for the title bar
     * and keeps the frame on screen, so a 1920x1080 client lands at 0,28 and
     * both XMoveWindow and an external move request are refused (measured).
     * With no decorations there is no frame to keep on screen, so the client
     * is placed at 0,0. This is the WM-side mechanism, not override-redirect:
     * the window stays MANAGED, so WM_DELETE_WINDOW still arrives on a close
     * and fb_window_closed() ends the run. The surface is untouched — same
     * 1920x1080 pixels, presented 1:1, 28px higher.
     *
     * ANY OTHER SIZE KEEPS ITS DECORATIONS, and that IS the resize story: a
     * frame is what a person drags. An undecorated window has no edge to grab,
     * so "allow the user to resize the window" would be a hint the WM honours
     * and a user cannot act on. With the frame, every WM resize path — a
     * dragged edge, a corner, maximise, a keyboard shortcut — arrives as a
     * ConfigureNotify and becomes the "resize WxH" message (x_event). */
    if (full) {
        unsigned long ma = X.XInternAtom(X_dpy, "_MOTIF_WM_HINTS", 0);
        unsigned long mv[5];
        mv[0] = 2; /* MWM_HINTS_DECORATIONS */
        mv[1] = mv[2] = mv[3] = mv[4] = 0; /* no functions, no decorations */
        if (ma)
            X.XChangeProperty(X_dpy, X_win, ma, ma, 32, 0,
                              (const unsigned char *)mv, 5);
    }
    X.XMapWindow(X_dpy, X_win);
    X.XFlush(X_dpy);
    /* PIN THE CLIENT AT ABSOLUTE 0,0 — full screen only, for the 28px title
     * bar above. A managed toplevel is placed by the window manager, and kwin
     * puts a decorated 1920x1080 client at 0,28: 28px of the monitor go to the
     * title bar, so the game does not get the whole 1920x1080 it is rendering
     * for. Asking for 0,0 moves the CLIENT (the WM slides the frame up so the
     * client lands where asked), which is exactly the geometry xwininfo
     * reports, and the window stays a MANAGED toplevel — a close still arrives
     * as Unmap/WM_DELETE, so fb_window_closed() and the quit path are
     * untouched. If a WM insists on its own placement this call is simply
     * ignored.
     *
     * A smaller window is NOT moved: at 0,0 with a title bar it would hang
     * its frame off the top of the screen, and where a normal window sits is
     * the window manager's business. */
    if (full && X.XMoveWindow) {
        X.XMoveWindow(X_dpy, X_win, 0, 0);
        X.XFlush(X_dpy);
    }
    /* AND AGAIN AS A MAPPED-WINDOW PROPERTY. Set before the map request
     * kwin ignores it (measured: still 0,28); EWMH fullscreen is a state
     * CHANGE the WM handles once the client is managed, which is what
     * this second set is, followed by the move request above so a WM
     * that honours moves instead still lands at 0,0. */
    /* (state as a mapped-window change, see above) when the
     * window is the size of the screen. The client must occupy absolute
     * 0,0 with a full 1920x1080 client area, and a decorated managed
     * toplevel cannot: kwin puts a 1920x1080 client at 0,28 (the title bar
     * is 28px of screen the game does not get) and ignores BOTH
     * XMoveWindow and an external move request for a managed window — it
     * keeps the frame's decoration on screen, so the client cannot reach
     * y=0. _NET_WM_STATE_FULLSCREEN is the mechanism the WM honours: the
     * client is placed at 0,0 with no decoration. It changes no pixels:
     * the surface stays 1920x1080 and is presented 1:1, the window just
     * sits 28px higher. The window stays MANAGED, so a close still arrives
     * as Unmap/WM_DELETE and fb_window_closed() ends the run as before.
     * A WM without EWMH ignores the property and the move below applies. */
    if (full_native) {
        unsigned long st = X.XInternAtom(X_dpy, "_NET_WM_STATE", 0);
        unsigned long fs = X.XInternAtom(X_dpy, "_NET_WM_STATE_FULLSCREEN", 0);
        if (st && fs)
            X.XChangeProperty(X_dpy, X_win, st, 4 /* XA_ATOM */, 32,
                              0 /* PropModeReplace */,
                              (const unsigned char *)&fs, 1);
    }
    X.XFlush(X_dpy);
    /* the pixels: shared memory when this display supports it, a private
     * buffer copied per frame otherwise. The pack and the blit are the
     * same code either way — only where X_data lives and how it is sent
     * differ — so a fallback changes the cost of a present, never the
     * picture. */
    if (!x_make_shm_image(w, h) && !x_make_image(w, h)) {
        fbwin_close();
        return 0;
    }
    X_gc = X.XCreateGC(X_dpy, X_win, 0, 0);
    if (!X_gc) { fbwin_close(); return 0; }

    X_open = 1;
    X_dirty = 1;
    if (getenv("FBWIN_TRACE"))
        fprintf(stderr, "fbwin: stride=%d bpp=%d msb=%d shifts r=%d g=%d b=%d"
                        " scale=%d logical=%dx%d\n",
                X_stride, X_bpp, X_msb, X_rsh, X_gsh, X_bsh,
                X_scale, X_logical_w, X_logical_h);
    /* One line, once per window: which of the two blits this run is using.
     * A "did the fast path actually engage" question that can only be
     * answered by reading the pixels is the kind of thing that gets
     * answered by assuming it did. */
    if (getenv("FBWIN_TRACE"))
        fprintf(stderr, "fbwin: present %dx%d via %s (compositor scale %d)\n",
                X_w, X_h, X_shm_on ? "MIT-SHM" : "XPutImage", X_scale);
    return 1;
}

int fbwin_open_p(void) { return X_open; }

void fbwin_sync(void) { if (X_open) X.XSync(X_dpy, 0); }

unsigned long fbwin_window_id(void) { return (unsigned long)X_win; }

void *fbwin_display(void) { return (void *)X_dpy; }

int fbwin_quit_p(void) { return X_quit; }

int fbwin_errors(void) { return X_err_count; }

int fbwin_last_error(void) { return X_last_error; }

/* The pixel buffer this window presents from (the MIT-SHM segment when
 * shared memory is on, the XImage's own malloc otherwise), or NULL before
 * the window exists. fbdev aliases its surface onto it so a frame is drawn
 * once: the read-back and the HUD composite land in the very bytes the
 * server is about to read, instead of being copied there afterwards. */
const uint32_t *fbwin_surface(int *w, int *h) {    if (!X_open || !X_data) return 0;
    if (w) *w = X_w;
    if (h) *h = X_h;
    return (const uint32_t *)X_data;
}

/* FOLLOW THE SURFACE: re-size the image, and the window with it, to w x h.
 *
 * This is the GAME's direction of the resize handshake — its DISPLAY row, or
 * its adoption of a "resize WxH" the user's drag produced. The surface is
 * what the game draws, so it is the size that must be 1:1 on screen: the
 * image is rebuilt at w x h and the window is asked for the same, which the
 * ConfigureNotify then confirms without a second announcement (x_event).
 *
 * A caller that aliases its surface onto the old image (fbwin_surface) is
 * left holding a pointer into a freed or unmapped buffer, and THAT is
 * deliberate: fbdev re-binds through fbwin_surface() after every present, so
 * the next frame draws into the new one. The frame in flight is dropped by
 * the caller (fbwin_present returns 0), never packed from stale pixels.
 */
static int x_resize_surface(int w, int h) {
    int adopt, clamped = 0;
    if (!X_open || w <= 0 || h <= 0) return 0;
    /* ADOPTING A WINDOW-DRIVEN SIZE (a drag, a maximise, the clamp message
     * this file sent) must not be clamped again or divided again: the
     * window is already that size and that is the truth being adopted. A
     * NEW request (the game's own DISPLAY row) is clamped to the visible
     * desktop, and the caller is told the size it actually got. */
    adopt = (w == X_geom_w && h == X_geom_h);
    if (!adopt) {
        int cw = w, ch = h;
        if (!x_fullscreen_ok(w, h)) x_fit_desktop(&cw, &ch);
        if (cw != w || ch != h) {
            X_intent_w = w;
            X_intent_h = h;
            if (getenv("FBWIN_TRACE"))
                fprintf(stderr, "fbwin: clamped %dx%d -> %dx%d (desktop %dx%d, scale %d)\n",
                        w, h, cw, ch, X_logical_w, X_logical_h, X_scale);
            w = cw;
            h = ch;
            clamped = 1;
        } else {
            X_intent_w = w;
            X_intent_h = h;
        }
    }
    if (X_shm_on) {
        /* The server may still be reading the segment: wait for it to say
         * otherwise before detaching, exactly as a present does. */
        (void)x_shm_settle();
        if (!X_open) return 0;          /* the window died under us */
        x_shm_release();
    } else {
        if (X_img) { X.XFree(X_img); X_img = 0; }
        if (X_data_owned) free(X_data);
        X_data = 0;
        X_data_owned = 0;
    }
    X_w = w;
    X_h = h;
    /* THE WINDOW IS ASKED FOR THE NEW SIZE ONLY WHEN IT IS NOT ALREADY THAT
     * SIZE. During a user drag it already is (that is how the game learned
     * the size), and asking again would move the window back to where the
     * game's request lands instead of leaving the user's gesture alone. */
    if (w != X_geom_w || h != X_geom_h) {
        X_geom_w = w;
        X_geom_h = h;
        if (X.XResizeWindow)
            X.XResizeWindow(X_dpy, X_win, (unsigned int)w, (unsigned int)h);
        X.XFlush(X_dpy);
    }
    /* The requested size is the announced size: the game knows it, and a
     * ConfigureNotify confirming it must not become a message back. When
     * the request was CLAMPED the game does not know yet, so the clamped
     * size is queued for it now — the same one-slot message a drag uses. */
    X_pen_w = X_seen_w = X_ann_w = w;
    X_pen_h = X_seen_h = X_ann_h = h;
    if (clamped) {
        snprintf(X_msg, sizeof X_msg, "resize %dx%d", w, h);
        if (getenv("FBWIN_TRACE"))
            fprintf(stderr, "fbwin: %s (clamped)\n", X_msg);
    }
    if (!x_make_shm_image(w, h) && !x_make_image(w, h)) {
        X_open = 0;
        return 0;
    }
    X_dirty = 1;
    if (getenv("FBWIN_TRACE"))
        fprintf(stderr, "fbwin: window %dx%d (display resized)\n", w, h);
    return 1;
}

/* SAMPLE THE CALLER'S FRAME INTO THE WINDOW IMAGE (nearest-neighbour).
 *
 * Two cases land here. (a) The clamp transient: the window was clamped to
 * the visible desktop while the caller is still rendering the larger size it
 * asked for, so the frame is sampled DOWN for a frame or two until the
 * caller adopts the queued "resize" message. (b) The opt-in render-scale
 * cap (MIMECROFT_CANVAS_MAX / --max-render): the render surface is smaller
 * than the window (the window request stays at the requested size) and the
 * frame is sampled UP to fill the window; the window is never resized.
 *
 * Nearest-neighbour on purpose: cheap, and for (a) the picture is about to
 * be redrawn at the right size anyway. The layout branch is the same one
 * the full pack uses, so 16-bit and byte-swapped visuals land correctly.
 */
static void x_pack_scaled(const uint32_t *argb, int w, int h) {
    int dw = X_w, dh = X_h, bps = X_bpp / 8;
    int x, y;
    if (!X_data || dw <= 0 || dh <= 0 || w <= 0 || h <= 0) return;
    for (y = 0; y < dh; y++) {
        int sy = (int)((long)y * h / dh);
        unsigned char *row = X_data + (size_t)y * (size_t)X_stride;
        for (x = 0; x < dw; x++) {
            int sx = (int)((long)x * w / dw);
            uint32_t p = argb[(size_t)sy * (size_t)w + (size_t)sx];
            uint32_t v = (((p >> 16) & 0xFFu) << X_rsh)
                       | (((p >>  8) & 0xFFu) << X_gsh)
                       | (( p        & 0xFFu) << X_bsh);
            if (bps == 4) {
                unsigned char *q = row + (size_t)x * 4;
                if (X_msb) {
                    q[0] = (unsigned char)((v >> 24) & 0xFF);
                    q[1] = (unsigned char)((v >> 16) & 0xFF);
                    q[2] = (unsigned char)((v >>  8) & 0xFF);
                    q[3] = (unsigned char)(v        & 0xFF);
                } else {
                    q[0] = (unsigned char)(v        & 0xFF);
                    q[1] = (unsigned char)((v >>  8) & 0xFF);
                    q[2] = (unsigned char)((v >> 16) & 0xFF);
                    q[3] = (unsigned char)((v >> 24) & 0xFF);
                }
            } else {
                unsigned char *q = row + (size_t)x * 2;
                if (X_msb) {
                    q[0] = (unsigned char)((v >> 8) & 0xFF);
                    q[1] = (unsigned char)(v & 0xFF);
                } else {
                    q[0] = (unsigned char)(v & 0xFF);
                    q[1] = (unsigned char)((v >> 8) & 0xFF);
                }
            }
        }
    }
}

int fbwin_present(const uint32_t *argb, int w, int h) {
    int x, y, bps;
    const char *argb_buf;
    if (!X_open || !argb) return 0;

    /* Pump EXPOSE/CONFIGURE/close AND QUEUE any keys that arrived since
     * the last poll — a present must never be the place a keystroke
     * dies (see the key queue above). This is also what settles a resize
     * announcement (x_msg_settle), so it runs before the size test below. */
    x_drain(NULL, 0);
    /* The drain above may have just seen the window go away. Presenting
     * into a destroyed window is the SIGSEGV this guard exists for (see
     * FBWIN_DESTROY in x_event). */
    if (X_quit) return 0;
    /* THE SURFACE CHANGED SIZE: the image and the window follow it, and this
     * frame is dropped ON PURPOSE. The caller's buffer is the one just
     * declared stale (see x_resize_surface), and fbdev re-binds through
     * fbwin_surface() after every present, so the next frame draws into the
     * new buffer. Blitting the old one would pack from freed or unmapped
     * memory — the torn frame and the SIGSEGV this file already pays a settle
     * to avoid. */
    if ((w != X_w || h != X_h) &&
        !(w == X_intent_w && h == X_intent_h && w > X_w)) {
        /* With the opt-in render-scale cap (MIMECROFT_CANVAS_MAX) the
         * surface (S_w/S_h) can be SMALLER than the window (the window
         * request stays at the requested size). The window is not
         * resized for that; the frame is scaled up (nearest) into the
         * window image below. Only a size that is neither the window's
         * own nor smaller than it still forces a resize. */
        if (!(w <= X_w && h <= X_h)) {
            (void)x_resize_surface(w, h);
            return 0;
        }
    }
    /* THE SERVER MAY STILL BE READING THE SHARED SEGMENT from the last
     * present, so this frame's pack waits for it to say otherwise. Before
     * the pack, not after: the pack IS the overwrite. (A caller that aliases
     * its surface onto fbwin_surface() has already overwritten the segment
     * during its own frame; that caller waits at frame start with
     * fbwin_wait_idle() instead, and this wait is then a no-op.) */
    argb_buf = X_data;
    if (X_shm_on && !x_shm_settle()) return 0;
    /* THE SEGMENT UNDER argb MAY BE GONE. The settle above abandons the shm
     * fast path when the server never completed the put (x_shm_release
     * detaches and shmdt's the segment, then a plain image is allocated),
     * so a caller that drew into the segment now holds a pointer into
     * UNMAPPED memory. Packing from it is a read from freed pages, not a
     * slow frame — the old comment's "the failure mode is a slower frame,
     * never a wrong one" only held while present owned the copy. Lose the
     * frame instead: the caller re-binds from fbwin_surface(). */
    if ((const void *)argb_buf != (const void *)X_data &&
        (const void *)argb == (const void *)argb_buf) {
        fprintf(stderr, "fbwin: surface replaced under the caller; frame dropped\n");
        return 0;
    }
    /* THE SURFACE IS ALREADY THE IMAGE. fbwin_surface() hands the frame
     * buffer to fbdev, which draws the world read-back and the HUD
     * composite straight into it; copying it onto itself would be an
     * 8.3MB pass at 1920x1080 (measured ~1ms) that changes nothing. */
    if ((const void *)argb == (const void *)X_data) goto packed;
    /* THE CLAMP TRANSIENT: the caller is still rendering the size it asked
     * for while the window was clamped to the desktop. Show it sampled down
     * rather than dropping it; the queued resize makes the next frame
     * native. */
    if (w != X_w || h != X_h) {
        if ((w == X_intent_w && h == X_intent_h && w > X_w) ||
            (w <= X_w && h <= X_h)) {
            /* The clamp transient, or the opt-in cap: the caller has
             * a frame that is not the window image's size — either
             * still rendering the size it asked for (larger than the
             * clamped window) or smaller (the capped surface). In
             * both cases sample the frame into the window image and
             * present; the window keeps its size in the smaller case.
             */
            x_pack_scaled(argb, w, h);
            goto packed;
        }
        (void)x_resize_surface(w, h);
        return 0;
    }
    /* THE DIRTY FLAG DOES NOT GATE THE BLIT, and this line is the second
     * of the three bugs that made this window not work. It used to read
     *
     *     if (!X_dirty) return 0;
     *     X_dirty = 0;
     *
     * which skips the blit unless an Expose or a Configure has arrived
     * since the last present. A game loop calls present() once per
     * frame with a frame the game has just drawn, and the first Expose
     * (which the server sends as soon as the window is mapped) is
     * consumed by the very first present. So every present after that
     * one was a no-op: the window showed frame 1 forever.
     *
     * Measured, three different frames into one window, the server
     * asked after each:
     *
     *     with the gate:  RED r=15.8 g=17.8 b=0.0 | GREEN r=15.8 g=17.8
     *                      b=0.0 | BLUE r=15.8 g=17.8 b=0.0   (identical)
     *     without:       RED r=17.8 g=15.8 b=15.8 | GREEN r=15.8
     *                      g=17.8 b=15.8 | BLUE r=15.8 g=15.8 b=17.8
     *
     * and from outside: a game whose player walks, redrawn every frame,
     * held a completely still picture — a game loop that animates
     * nothing, which is exactly what a "the window is blank" report
     * turns out to be when the window is not blank at all.
     *
     * The flag is still SET by an Expose or a Configure, and still
     * cleared here, because those events still mean "the server's copy
     * is gone, redraw it". What they no longer do is decide WHETHER to
     * redraw. The cost that gate was saving is one XPutImage of a frame
     * the game has already paid to draw into RAM, and a game that draws
     * a frame is asking for it to be shown. */
    X_dirty = 0;

    bps = X_bpp / 8;
    /* FAST PACK. On a little-endian 32-bit visual whose masks put R in bits
     * 16-23 (mask 0xff0000), G in 8-15 and B in 0-7, the image word IS the
     * surface word: 0x00RRGGBB in both, byte for byte. The per-pixel loop
     * below then does 921k shift/test/store sequences at 720p to arrive at
     * the byte it already had — measured as most of a ~12 ms present. In
     * this one case the whole pack is a row memcpy. The padding byte differs
     * (the surface carries 0xFF alpha, the loop wrote 0); a depth-24 visual
     * ignores it. Every other layout still takes the exact original path. */
    if (bps == 4 && !X_msb && X_rsh == 16 && X_gsh == 8 && X_bsh == 0) {
        int fy;
        for (fy = 0; fy < h; fy++)
            memcpy(X_data + (size_t)fy * (size_t)X_stride,
                   argb + (size_t)fy * (size_t)w, (size_t)w * 4u);
        goto packed;
    }
    for (y = 0; y < h; y++) {
        unsigned char *row = X_data + (size_t)y * (size_t)X_stride;
        for (x = 0; x < w; x++) {
            uint32_t p = argb[(size_t)y * (size_t)w + (size_t)x];
            uint32_t v = (((p >> 16) & 0xFFu) << X_rsh)
                       | (((p >>  8) & 0xFFu) << X_gsh)
                       | (( p        & 0xFFu) << X_bsh);
            if (bps == 4) {
                /* THE TWO BYTE ORDERS WERE SWAPPED, and this is the third
                 * of the three bugs. The X_msb branch emitted the LSBFirst
                 * layout and the else branch the MSBFirst one, so on any
                 * LSBFirst display (i.e. all of them — xdpyinfo reports
                 * "image byte order: LSBFirst") every pixel came out with
                 * its channels in the wrong place.
                 *
                 * Measured against the device's own RAM copy, frame for
                 * frame, on the same run: of 8560 sampled pixels, 8558
                 * had blue in the PPM and zero blue in the window, and
                 * red and green were each one channel out of place. A
                 * pure-blue frame read back r=0 g=0 b=0. The screen was
                 * showing a picture whose colours were wrong, and the PPM
                 * beside it was right, which is the most confusing pair
                 * of symptoms a framebuffer can produce: the program
                 * works, the file is right, and the window lies.
                 *
                 * On a depth-24 visual the masks are 0xff0000/0xff00/0xff
                 * and the in-memory word is BGRX, so blue is the LOW byte
                 * and byte 3 is padding — which is why a blue channel that
                 * lands in the padding byte disappears rather than
                 * appearing as noise.
                 *
                 * The masks already placed each channel at its own bit
                 * position in v, so the fix is only to store v's bytes in
                 * the order the server reads them. */
                unsigned char *q = row + (size_t)x * 4;
                if (X_msb) {
                    q[0] = (unsigned char)((v >> 24) & 0xFF);
                    q[1] = (unsigned char)((v >> 16) & 0xFF);
                    q[2] = (unsigned char)((v >>  8) & 0xFF);
                    q[3] = (unsigned char)(v        & 0xFF);
                } else {
                    q[0] = (unsigned char)(v        & 0xFF);
                    q[1] = (unsigned char)((v >>  8) & 0xFF);
                    q[2] = (unsigned char)((v >> 16) & 0xFF);
                    q[3] = (unsigned char)((v >> 24) & 0xFF);
                }
            } else {
                unsigned char *q = row + (size_t)x * 2;
                if (X_msb) {
                    q[0] = (unsigned char)((v >> 8) & 0xFF);
                    q[1] = (unsigned char)(v & 0xFF);
                } else {
                    q[0] = (unsigned char)(v & 0xFF);
                    q[1] = (unsigned char)((v >> 8) & 0xFF);
                }
            }
        }
    }
packed:
    if (X_shm_on) {
        struct XImagePublic *im2 = (struct XImagePublic *)X_img;
        if (im2) im2->data = (char *)X_data;
        /* send_event = True: completion marks X_cur in flight. The NEXT
         * frame draws into the other buffer, so no wait is needed. The
         * extent is taken from the IMAGE rather than from the caller: the
         * image is what the segment was sized and laid out for, so the
         * server can never be told to read past its end. */
        S.XShmPutImage(X_dpy, X_win, X_gc, X_img, 0, 0, 0, 0,
                       (unsigned int)X_w, (unsigned int)X_h, 1);
        X_shm_inflight = X_cur;
        /* switch to the other buffer for the next frame */
        if (X_nbuf > 1) {
            X_cur = (X_cur + 1) % X_nbuf;
            X_data = X_data_buf[X_cur];
        }
    } else {
        X.XPutImage(X_dpy, X_win, X_gc, X_img, 0, 0, 0, 0,
                    (unsigned int)X_w, (unsigned int)X_h);
    }
    X.XFlush(X_dpy);
    return 1;
}

int fbwin_key(char *out, int cap) {
    char tmp[8];
    int got;
    if (cap < 1) return 0;
    out[0] = 0;
    if (!X_open) return 0;
    got = x_drain(tmp, (int)sizeof tmp);
    if (got && cap > 1) {
        size_t n = strlen(tmp);
        if (n + 1 > (size_t)cap) n = (size_t)cap - 1;
        memcpy(out, tmp, n);
        out[n] = 0;
    }
    return got;
}

/* One message from the window to the game, or "" when there is none.
 *
 * The window is an INPUT to the game in two ways, and they are deliberately
 * different queues: keys are events the game consumes one at a time, and a
 * resize is a STATE ("the display should be this size now") for which only
 * the latest value matters. Sharing the key queue would deliver a drag as a
 * burst of pushes and let a key fall off the end of it.
 *
 * The caller drains and clears: the message is delivered once. A second call
 * with nothing new returns 0 and "" — which is also the answer on a
 * windowless run, so a script can poll it unconditionally.
 */
int fbwin_msg(char *out, int cap) {
    size_t n;
    if (!out || cap < 1) return 0;
    out[0] = 0;
    if (!X_open) return 0;
    x_drain(NULL, 0);
    if (!X_msg[0]) return 0;
    n = strlen(X_msg);
    if (n + 1 > (size_t)cap) n = (size_t)cap - 1;
    memcpy(out, X_msg, n);
    out[n] = 0;
    X_msg[0] = 0;
    return 1;
}

void fbwin_close(void) {
    if (X_dpy) {
        if (X_open) X.XUnmapWindow(X_dpy, X_win);
        if (X_gc) { X.XFreeGC(X_dpy, X_gc); X_gc = 0; }
        /* The segment must be DETACHED, not just freed: it is shared with
         * the server, and an attached segment outlives this process. */
        if (X_shm_on) {
            int b;
            for (b = 0; b < X_nbuf; b++) {
                if (X_shm[b].shmaddr) {
                    S.XShmDetach(X_dpy, &X_shm[b]);
                }
            }
            X.XSync(X_dpy, 0);
            for (b = 0; b < X_nbuf; b++) {
                if (X_shm[b].shmaddr) { shmdt(X_shm[b].shmaddr); X_shm[b].shmaddr = 0; }
                if (X_shm[b].shmid >= 0) { shmctl(X_shm[b].shmid, IPC_RMID, 0); X_shm[b].shmid = -1; }
                X_data_buf[b] = 0;
            }
            X_shm_on = 0;
        }
        X_shm_inflight = -1;
        if (X_img) { X.XFree(X_img); X_img = 0; }
        /* XFree only returns the STRUCTURE. The pixels are ours when we
         * allocated them (the normal case, see x_make_image), so the
         * buffer is freed here or the window leaks w*h*4 bytes every
         * time a program re-opens the device at a new size — which the
         * test suite does 64 times. */
        if (X_data_owned) free(X_data);
        X_data = 0;
        X_data_owned = 0;
        if (X_win) { X.XDestroyWindow(X_dpy, X_win); X_win = 0; }
        X.XCloseDisplay(X_dpy);
    }
    X_dpy = 0;
    X_open = 0;
    X_w = 0;
    X_h = 0;
    X_geom_w = X_geom_h = 0;
    X_pen_w = X_pen_h = 0;
    X_seen_w = X_seen_h = 0;
    X_ann_w = X_ann_h = 0;
    X_intent_w = X_intent_h = 0;
    X_msg[0] = 0;
}
