# JavaScript Backend Walkthrough

The sh2perl transpiler converts shell scripts to JavaScript that runs on Node.js with the `sh2.*` runtime.

## Pipeline

```
Shell script (.sh)
  → AST (in-process, debashl parser)
  → ESTree JSON (in-process, debashl::estree)
  → JavaScript source (node subprocess, harness/estree-gen.mjs)
```

The CLI (`--target js`) runs steps 1-2 in-process and step 3 through a Node subprocess that calls `harness/estree-gen.mjs`.

## Quick Start

From the workspace root (`/home/john/src/sh2loop`):

### 1. Transpile a shell script to JavaScript

```bash
./otranspilerl/target/debug/otranspilerl-cli --target js sh2perl/examples/000__04a_basic_command_substitution.sh 2>/dev/null > output.js
```

### 2. Run the JavaScript with the sh2 runtime

```bash
node sh2perl/harness/js-runner.mjs output.js --source sh2perl/examples/000__04a_basic_command_substitution.sh
```

### Example

**Input** (`000__04a_basic_command_substitution.sh`):
```bash
echo "=== Basic Command Substitution ==="
echo "Current date: $(date +%Y)"
echo "Current directory: $(basename $(pwd))"
current_date=$(date +%Y%m)
current_dir=$(basename $(pwd))
echo "Stored date: $current_date"
echo "Stored directory: $current_dir"
echo "=== Basic Command Substitution Complete ==="
```

**Generated JavaScript** (`output.js`):
```javascript
let current_date = "", current_dir = "";
process.stdout.write("=== Basic Command Substitution ===\n");
process.stdout.write(String(`Current date: ${(sh2.lastExit = 0, sh2.date("%Y"))}`) + "\n");
process.stdout.write(String(`Current directory: ${(sh2.lastExit = 0, sh2.basename([(sh2.lastExit = 0, sh2.cwd)]))}`) + "\n");
current_date = (sh2.lastExit = 0, sh2.date("%Y%m"));
current_dir = (sh2.lastExit = 0, sh2.basename([(sh2.lastExit = 0, sh2.cwd)]));
process.stdout.write(String(`Stored date: ${current_date}`) + "\n");
process.stdout.write(String(`Stored directory: ${current_dir}`) + "\n");
(process.stdout.write("=== Basic Command Substitution Complete ===\n"), sh2.lastExit = 0, true);
```

**Runtime output:**
```
=== Basic Command Substitution ===
Current date: 2026
Current directory: sh2loop
Stored date: 202612
Stored directory: sh2loop
=== Basic Command Substitution Complete ===
```

## How It Works

### The sh2.* Runtime

The generated JavaScript calls into the `sh2` namespace for shell operations. The runtime is at `harness/sh2-namespace.mjs`.

Key operations:
- `sh2.date(fmt)`, `sh2.basename(path)`, `sh2.cwd` — command execution
- `sh2.lastExit` — exit status (like `$?` in shell)
- `sh2.split(str)` — field splitting (handles zsh vs bash differences)
- `sh2.builtin(cmd, args)` — builtin commands
- `sh2.fs.writeText(path, content)` — file writes
- Many more via `sh2.*`

### ESTree → JavaScript (estree-gen.mjs)

`harness/estree/estree-gen.mjs` converts ESTree JSON to JavaScript:

1. **astring** — standard ESTree printer
2. **lower.js** — optimization passes (hoist exits, drop dead flags, merge assignments)
3. **sh2loop rewrites** — dispatch `String(x).split(/\s+/).filter(...)` to `sh2.split(x)`, escape regex line terminators

The CLI spawns this as a Node subprocess (`estree_json_to_js` in `otranspilerl/src/lib.rs`).

## Ownership

- **Core-owned:** the ESTree JSON emitter (`sh2perl/src/estree.rs`) — produces the ESTree JSON from the shell AST
- **Harness-owned:** the JS printer (`harness/estree/estree-gen.mjs`), the runtime (`harness/sh2-namespace.mjs`), and the runner (`sh2perl/harness/js-runner.mjs`)
- **CLI-owned:** the `estree_json_to_js` bridge in `otranspilerl/src/lib.rs` that spawns node to call estree-gen

## Coverage (tested examples)

These examples transpile to real JS and execute via js-runner:

| Example | Features covered | Key sh2.* helpers |
|---|---|---|
| `000__04a_basic_command_substitution` | command substitution, variable assignment | `sh2.date`, `sh2.basename`, `sh2.cwd` |
| `000__02_output_formatting_commands` | echo, printf, mktemp, sha256/512 | `sh2.builtin`, `sh2.builtinValue`, `sh2.capture`, `sh2.mktempValue`, `sh2.fs` |
| `000__03_file_manipulation_commands` | cp, mv, rm, mkdir, touch | `sh2.captureSync`, `sh2.builtin`, `sh2.fs`, `sh2.mktempValue` |
| `000__04c_text_processing_commands` | sed, awk, grep, sort, tee | `sh2.builtin`, `sh2.exec`, `sh2.pipelineCapture`, `sh2.fs` |
| `002_control_flow` | if/else, for loops, functions | `sh2.fileTest`, `sh2.functions`, `sh2.positional` |
| `003_pipeline` | pipes, redirects | `sh2.pipeline`, `sh2.pipelineSync`, `sh2.builtinText` |
| `009_arrays` | indexed + associative arrays | `sh2.forLoopSync`, `sh2.arrayValues`, `sh2.errexit`, `sh2.pipefail` |
| `010_pattern_matching` | glob patterns, extglob, nocasematch | `sh2.shoptState`, `sh2.errexit` |
| `012_process_substitution` | `<(cmd)`, `>(cmd)`, mapfile | `sh2.grepMatches`, `sh2.arrayValues`, `sh2.pipelineSync` |
| `013_parameter_expansion` | ${var}, ${var:-d}, ${var^^}, ${var//pat/rep} | `sh2.vars`, `sh2.errexit`, `sh2.shoptState` |

All produce real JS (no `process.exit(2)` stubs) and run successfully through js-runner.

## Corpus results (559 examples) — after fix

- **550** produce real JS
- **5** are parse-error TODO stubs (`process.exit(2)`) — intentional, same as C backend
- **4** produce empty output (parse failures with no fallback) — parser gaps, not JS-specific
- **~10** have DEBUG lines leaked into the JS output (CLI writes debug to stdout) — a CLI bug, not a JS backend gap
- **0** `sh2.param: unknown op` failures — the `-` operator gap is now closed
- **532** JS programs exit with the same code as bash
- **11** JS programs have exit-code differences from bash — all are pre-existing case-statement lowering gaps (no match path doesn't set exit status), unrelated to this fix

## Closed gaps

- **`sh2.param` `-` operator** — `${var-default}` (non-colon default) now handled. Added `case '-':` to the `param()` switch in `harness/sh2-namespace.mjs` (lines 5121-5131). For lifted variables (`value !== undefined`), checks `v !== ''` to decide between the binding value and the default. For store variables, checks set-ness in vars/arrays/assoc/env. Both `parse-default-value-no-colon` and `parse-default-value-plain-dash` now produce JS that matches bash (both print `0640`, exit 0).

## Current gaps (out of scope for this fix)

- **Parse errors** degrade to an empty JS program with `process.exit(2)` (same behavior as the C backend)
- **WASM builds** skip the Node subprocess step — `--target js` returns ESTree JSON as-is (no JS text)
- The `sh2.*` runtime must be present for execution (not bundled with the generated JS)
- **DEBUG leak**: the CLI writes DEBUG lines to stdout, corrupting JS output for ~10 examples. Fix: redirect DEBUG to stderr in the CLI's transpile path.
