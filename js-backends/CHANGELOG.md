# Changelog — shared JS backend source (`js-backends/`)

One line per change. Format: `YYYY-MM-DD: <change> — <affected backends>`.

- 2026-12-22: Dedupe the fd bookkeeping in the emission path (`writeTarget`, `_withRedirects`, `_captureInto`); add a builtin-redirects probe pin — all.
- 2026-12-21: Shared source migrated to a symlink in all backends (except go template) — all 14 symlinked backends.
- 2026-12-21: Drift guard, matrix runner, setup symlink step, override mechanism documented — all.
- 2026-12-21: Added --json output to matrix runner and --check mode to setup — all.
- 2026-12-21: Documented shared-source layout in sh2perl/README.md — all.
