/* fbdev-frame-diff.c — print what the DEVICE decodes, in hex, one line per
 * case line in the file it is given.
 *
 * It exists so the grammar can be diffed against the program that defines
 * it. Running bash's `printf '%b'` over the same cases (see
 * fbdev-frame-diff.sh) produces the reference; this produces what
 * fb_frame_b would write. Comparing them is the test; a C assertion that
 * re-derived bash's rules would agree with fbdev.c by construction, and a
 * diff of bash against itself would prove nothing. So this driver cannot be
 * replaced by `printf '%b' | xxd` — it is the only side that calls the
 * device's decoder.
 *
 * The caller passes the case list already filtered (blank and `#` lines
 * removed by fbdev-frame-diff.sh), so every line here is a case.
 *
 *   fbdev-frame-diff cases          → one lowercase hex line per case
 *
 * Empty output for a case is an empty line, and the count of lines is the
 * count of cases, so a divergence in LENGTH shows up as well as one in
 * value.
 */
#include "fbdev.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    FILE *f;
    char line[4096];
    if (argc != 2) {
        fprintf(stderr, "usage: %s cases.txt\n", argv[0]);
        return 2;
    }
    f = fopen(argv[1], "r");
    if (!f) {
        fprintf(stderr, "fbdev-frame-diff: cannot read %s\n", argv[1]);
        return 2;
    }
    while (fgets(line, sizeof line, f)) {
        unsigned char out[4096];
        size_t n, i, len = strlen(line);
        while (len && (line[len - 1] == '\n' || line[len - 1] == '\r')) line[--len] = 0;
        n = fb_frame_decode(line, out, sizeof out);
        for (i = 0; i < n; i++) printf("%02x", out[i]);
        printf("\n");
    }
    fclose(f);
    return 0;
}
