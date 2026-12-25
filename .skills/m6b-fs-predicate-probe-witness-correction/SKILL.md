Use this plan to complete the M6 W7 fs-predicate seam corrective work on the sh2perl checkout in /home/john/src/sh2loop/sh2perl. Own the outcome end to end: inspect the actual rendering path, write and run the diagnostic probe, rewrite the witness wording, re-run, and verify. Do not commit, push, open a PR, or merge unless you find explicit evidence that the approved plan text required it (the cut plan text supplied for this thread does not).

## Context from prior turns

- Baseline and M6 mission framing are in the conversation memory; the exact numbers there are not needed to finish this corrective task.
- The fs-predicate shared verdict (M6b shared pass `shir_passes/fs_predicate.rs`, `FsPredicate` enum, `parse`) is already landed. Do not change it for this task.
- The renderer already has the native 3-token `[a, op, b]` arm in `test_render` (search for the arm that matches `a`, `op`, `b` and calls `fs_predicate::parse`) plus `binary_fs_test`, `test_argv`, and `test_tokens`. Those are reference points for what the probe should inspect, not work items.
- The live witness is `src/python_backend/w7_tests.rs`, function `fs_predicate_live_witness`. Its current comment asserts a specific causation chain: *parser concatenates adjacent unquoted words in a `[ ... ]` TestExpression string (e.g. `[ -nt /a /b ]` becomes `\" -nt /a/b\"`), so the tokenizer sees 2 tokens instead of 3 and falls back to `__sh_bash`*.
- Prior focused probe work in this thread showed that a literal `[ -nt /a/b ]` / `[ -ot /a/b ]` / `[ -ef /a/b ]` render as `__sh_bash(...)` here, not through the native arm. Do not assume that is a token-count-only problem; the probe must print the actual stored `TestExpression.expression` string and what `test_render`/`test_tokens` do with it.

## What to do

### 1. Inspect the real rendering path first

Before adding the probe, confirm with `command grep` / `awk` (not the ripgrep-wrapping `grep` alias):
- Where `test_render` is called from on a `Call{func:"test", args:[Str(text), ...]}` in `src/python_backend.rs`.
- What `test_render` receives as `s` in that path (the flat test string).
- How the flat test string gets into the IR (search for `Command::TestExpression` in `src/shir.rs` and read how `t.expression` is lowered into the `test(...)` IR call).
- The exact `[a, op, b]` native arm shape inside `test_render` so you can describe it precisely in the probe output and in the rewritten witness.

Do not guess the token count. The probe will print the real values.

### 2. Add a diagnostic probe

Add a Rust test (in `src/python_backend/w7_tests.rs` or a sibling probe file under `src/python_backend/`) that, for the literal body forms `[ -nt /a/b ]`, `[ -ot /a/b ]`, and `[ -ef /a/b ]`:

- constructs each source as `if [ -nt /a/b ]; then echo newer; else echo not_newer; fi\n` and the `-ot`/`-ef` mirrors,
- uses `crate::Parser` to parse the source,
- locates the `Command::TestExpression` (or the resulting `test(...)` IR call) and prints the **stored `TestExpression.expression` string** as it is in this checkout,
- calls `Render::test_tokens` on that stored string and prints the token list **and the count**,
- calls `Render::test_render` on that stored string and prints whether it returns `Some(...)` or `None`,
- renders the full program through `crate::python_backend::shir_to_python` and prints whether the emit contains `__sh_bash(` for each of the three binary predicates,
- does the same for an equivalent double-bracket form `[[ -nt /a/b ]]` and for a spaced form `[ -nt /a /b ]` so the report can compare shapes,
- keeps the probe read-only and loud: it prints evidence, does not assert causation beyond what the printed values show.

Run the probe against this checkout with the existing `./target/debug/python_backend` harness path used earlier in this thread (the probe may be a `#[test]` that cargo runs, or a small harness script that drives `./target/debug/python_backend` if the Rust test path is blocked). Capture the real output. This output is the evidence the rewritten witness must match.

### 3. Rewrite the w7_tests fs-predicate witness wording

Edit `src/python_backend/w7_tests.rs`, function `fs_predicate_live_witness` (and only the comment/wording, not the assertions), so it:

- keeps the existing coverage: `-O/-G/-N` still assert native (`os.geteuid` / `os.getegid` / `st_mtime` / `s := os.stat`), and `-nt/-ot/-ef` still assert present + bash-matching stdout/exit,
- removes the specific causation claim that the parser concatenates operands into `\" -nt /a/b\"` and then the tokenizer sees 2 tokens and falls back,
- replaces it with wording that matches the evidence:
  - the native `test_render` 3-token `[a, op, b]` arm exists and calls `fs_predicate::parse` for `-nt/-ot/-ef`,
  - in this checkout the literal `[ -nt /a/b ]` / `[ -ot /a/b ]` / `[ -ef /a/b ]` body forms still render via `__sh_bash(`,
  - so the break is at the parser→renderer interface (the stored test string is not arriving in the shape `test_render`'s native arm matches), not purely a tokenizer token-count issue.

Do not weaken correctness. Only correct the causation attribution.

### 4. Re-run and verify

- Run the relevant tests/probe so the rewritten witness and the diagnostic output are both verified in this checkout.
- Capture the probe output in the turn summary.
- If any Rust test fails, read the failure, repair it within this turn, and re-run until the relevant check passes.

### 5. Deliverable and stop condition

Stop when:
- the probe prints the real stored `TestExpression.expression` string, the `test_tokens` output/count, and the `test_render` Some/None for `[ -nt /a/b ]` and the `-ot`/`-ef` mirrors (plus at least one comparative shape such as the spaced or `[[ ]]` form),
- the w7_tests fs-predicate witness wording no longer claims a 2-token concatenation cause and instead matches the evidence above,
- the relevant tests/probe have been re-run and the output captured,
- no commit/push/PR/merge was performed unless you found explicit evidence the approved plan text required it.

Report:
- what you changed (file + function + nature of the edit),
- the real probe output you captured,
- the final witness wording you used,
- how you verified it,
- and anything still open.

Do not invent the token count or the stored expression string. If the probe cannot run in this checkout for a reason you cannot clear yourself, say so explicitly and show what you inspected instead.
