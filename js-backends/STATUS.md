# JS Backends Transposition Status

Every backend present in the repo has a corresponding
`sh2perl/js-backends/sh2-js-backends-<backend>.mjs` module. "Source helpers"
counts the runtime helper definitions in that backend's Rust source. "Exported
helpers" counts the functions exported by the JS module.

| Backend | Module | Source helpers | Exported helpers | node --check | Harness/tests | Result |
|---|---|---:|---:|---|---|---|
| c | sh2-js-backends-c.mjs | 23 | 24 | PASS | check.sh 0 failures, probes 13/13 | PASS |
| cuda | sh2-js-backends-cuda.mjs | 0 (no runtime helper table) | 1 (runtime object) | PASS | module loads | PASS |
| fish | sh2-js-backends-fish.mjs | 5 (ARR_HELPERS) | 9 | PASS | check.sh 0 failures, probes 13/13 | PASS |
| glsl | sh2-js-backends-glsl.mjs | 0 (no helper table; 3 scratch helpers) | 4 | PASS | module loads | PASS |
| go | sh2-js-backends-go.mjs | 44 (RUNTIME_HELPERS funcs) | 51 | PASS | check.sh 0 failures, probes 13/13 | PASS |
| java | sh2-js-backends-java.mjs | 48 (helper_src keys) | 54 | PASS | check.sh 0 failures, probes 13/13 | PASS |
| lint | sh2-js-backends-lint.mjs | 0 (analysis pass, no runtime) | 1 (runtime object) | PASS | module loads | PASS |
| perl | sh2-js-backends-perl.mjs | 1 (perl_str) | 1 | PASS | check.sh 0 failures, probes 13/13 | PASS |
| python | sh2-js-backends-python.mjs | 14+ (RUNTIME + SUBPROC) | 36 | PASS | check.sh 0 failures, probes 13/13 | PASS |
| rust | sh2-js-backends-rust.mjs | 118 (helper_source keys) | 122 | PASS | check.sh 0 failures, probes 13/13 | PASS |
| sh | sh2-js-backends-sh.mjs | 8 (runtime helpers; cmp polyfill documented as not transposed) | 9 | PASS | check.sh 0 failures, probes 13/13 | PASS |
| slice | sh2-js-backends-slice.mjs | 1 (slice/`!` path) | 4 | PASS | harness-js-backends.mjs 0 failures | PASS |
| vulkan | sh2-js-backends-vulkan.mjs | 0 (no runtime helper table) | 1 (runtime object) | PASS | module loads | PASS |
| zig | sh2-js-backends-zig.mjs | 32 (sh2* helpers) | 33 | PASS | check.sh 0 failures, probes 13/13 | PASS |
| zsh | sh2-js-backends-zsh.mjs | 5 (runtime helpers) | 7 | PASS | check.sh 0 failures, probes 13/13 | PASS |

## Verification
- `node --check` passed for all 15 modules.
- `bash check.sh` exited 0.
- `bash run-probes-temp.sh` reported 13/13 pass, 0 fail.
- `node harness-js-backends.mjs` reported 0 failures.

## Notes
- cuda, glsl, vulkan, lint have no runtime helper tables in source; their modules
  expose empty/minimal runtime objects and are documented as such.
- The sh backend's GNU cmp polyfill is a large shell function not transposed;
  all other sh runtime helpers are ported.
- Process-execution helpers in go/python/rust use Node child_process.
- No shared core files were edited.
