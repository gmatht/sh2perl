/* fbwin-attr-layout.c — are the hand-declared X11 structs in fbwin.c
 * the same structs X11 has?
 *
 * WHY THE COMPARISON IS A SEPARATE PROGRAM:
 * fbwin.c deliberately does NOT include <X11/Xlib.h>, because a
 * framebuffer box has no X11 headers and a device that cannot compile
 * without them is not a fallback. That is the right call, and it has a
 * price: the structs in fbwin.c are maintained by hand, and nothing in an
 * ordinary build can compare them to the real ones.
 *
 * The price is worth naming precisely, because the failure is silent.
 * A struct with a field missing still compiles, still passes to Xlib, and
 * the wrong field simply lands at the wrong offset. That is not a theory:
 * the first version of XSetWindowAttributes omitted `event_mask` and put
 * override_redirect at byte 80 where X11 puts it at 88; and XConfigureEvent
 * once omitted `event`, making width read the client's x (measured:
 * a 1280x720 window announcing 320x194). Nothing complained. So this
 * program includes the REAL header and compares every field, and the
 * window test runs it.
 *
 * Build:  cc -Wall -O1 fbwin-attr-layout.c -o fbwin-attr-layout -lX11
 * Run:    ./fbwin-attr-layout        (exit 0 = the structs match)
 */
#include <X11/Xlib.h>

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

typedef uint64_t XID;
typedef void    *XDisplay;

/* …copied VERBATIM from fbwin.c. Keep the two in step; this file is what
 * proves they are in step with X11. */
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

/* …copied VERBATIM from fbwin.c. */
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
} FbwinXConfigureEvent;

/* …and the same comparison at COMPILE time, so an offset that moves here
 * fails the build rather than waiting for the run below — and, with the
 * numeric pins fbwin.c carries, an Xlib.h whose ConfigureNotify is not
 * where the hand-declared struct puts it cannot go unnoticed either. */
typedef char layout_x[
    (offsetof(XConfigureEvent, x) == offsetof(FbwinXConfigureEvent, x)) ? 1 : -1];
typedef char layout_width[
    (offsetof(XConfigureEvent, width) == offsetof(FbwinXConfigureEvent, width)) ? 1 : -1];
typedef char layout_size[
    (sizeof(XConfigureEvent) == sizeof(FbwinXConfigureEvent)) ? 1 : -1];

static int bad;

static void chk(const char *field, size_t real, size_t ours) {
    printf("  %-24s x11=%3zu fbwin=%3zu  %s\n", field, real, ours,
           real == ours ? "ok" : "MISMATCH");
    if (real != ours) bad = 1;
}

int main(void) {
    printf("fbwin's hand-declared XSetWindowAttributes vs <X11/Xlib.h>\n");
    chk("sizeof", sizeof(XSetWindowAttributes),
        sizeof(struct XSetWindowAttributesPublic));
    chk("background_pixmap", offsetof(XSetWindowAttributes, background_pixmap),
        offsetof(struct XSetWindowAttributesPublic, background_pixmap));
    chk("background_pixel", offsetof(XSetWindowAttributes, background_pixel),
        offsetof(struct XSetWindowAttributesPublic, background_pixel));
    chk("border_pixmap", offsetof(XSetWindowAttributes, border_pixmap),
        offsetof(struct XSetWindowAttributesPublic, border_pixmap));
    chk("border_pixel", offsetof(XSetWindowAttributes, border_pixel),
        offsetof(struct XSetWindowAttributesPublic, border_pixel));
    chk("bit_gravity", offsetof(XSetWindowAttributes, bit_gravity),
        offsetof(struct XSetWindowAttributesPublic, bit_gravity));
    chk("win_gravity", offsetof(XSetWindowAttributes, win_gravity),
        offsetof(struct XSetWindowAttributesPublic, win_gravity));
    chk("backing_store", offsetof(XSetWindowAttributes, backing_store),
        offsetof(struct XSetWindowAttributesPublic, backing_store));
    chk("backing_planes", offsetof(XSetWindowAttributes, backing_planes),
        offsetof(struct XSetWindowAttributesPublic, backing_planes));
    chk("backing_pixel", offsetof(XSetWindowAttributes, backing_pixel),
        offsetof(struct XSetWindowAttributesPublic, backing_pixel));
    chk("save_under", offsetof(XSetWindowAttributes, save_under),
        offsetof(struct XSetWindowAttributesPublic, save_under));
    chk("event_mask", offsetof(XSetWindowAttributes, event_mask),
        offsetof(struct XSetWindowAttributesPublic, event_mask));
    chk("do_not_propagate_mask",
        offsetof(XSetWindowAttributes, do_not_propagate_mask),
        offsetof(struct XSetWindowAttributesPublic, do_not_propagate_mask));
    chk("override_redirect", offsetof(XSetWindowAttributes, override_redirect),
        offsetof(struct XSetWindowAttributesPublic, override_redirect));
    chk("colormap", offsetof(XSetWindowAttributes, colormap),
        offsetof(struct XSetWindowAttributesPublic, colormap));
    chk("cursor", offsetof(XSetWindowAttributes, cursor),
        offsetof(struct XSetWindowAttributesPublic, cursor));

    printf("\nfbwin's hand-declared XConfigureEvent vs <X11/Xlib.h>\n");
    chk("sizeof", sizeof(XConfigureEvent), sizeof(FbwinXConfigureEvent));
    chk("type", offsetof(XConfigureEvent, type),
        offsetof(FbwinXConfigureEvent, type));
    chk("serial", offsetof(XConfigureEvent, serial),
        offsetof(FbwinXConfigureEvent, serial));
    chk("send_event", offsetof(XConfigureEvent, send_event),
        offsetof(FbwinXConfigureEvent, send_event));
    chk("display", offsetof(XConfigureEvent, display),
        offsetof(FbwinXConfigureEvent, display));
    chk("event", offsetof(XConfigureEvent, event),
        offsetof(FbwinXConfigureEvent, event));
    chk("window", offsetof(XConfigureEvent, window),
        offsetof(FbwinXConfigureEvent, window));
    chk("x", offsetof(XConfigureEvent, x),
        offsetof(FbwinXConfigureEvent, x));
    chk("y", offsetof(XConfigureEvent, y),
        offsetof(FbwinXConfigureEvent, y));
    chk("width", offsetof(XConfigureEvent, width),
        offsetof(FbwinXConfigureEvent, width));
    chk("height", offsetof(XConfigureEvent, height),
        offsetof(FbwinXConfigureEvent, height));
    chk("border_width", offsetof(XConfigureEvent, border_width),
        offsetof(FbwinXConfigureEvent, border_width));
    chk("above", offsetof(XConfigureEvent, above),
        offsetof(FbwinXConfigureEvent, above));
    chk("override_redirect", offsetof(XConfigureEvent, override_redirect),
        offsetof(FbwinXConfigureEvent, override_redirect));

    printf("\n%s\n",
           bad ? "MISMATCH — fbwin.c's structs do not match X11"
               : "structs match X11");
    return bad;
}
