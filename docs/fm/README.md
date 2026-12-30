# shIR formal semantics — the text-ops slice

`TextOps/` is a machine-checked denotational semantics for a first slice of
shIR. It is split into six theories that build as one session:

| Theory | Covers |
|---|---|
| `ShIR_TextOps_Base` | the three EXPRESSION nodes the text reductions emit (`StrLen`, `WordCount`, `RegCount`), their `wc` lowering entry (`try_lower_wc` in `src/transforms/text_ops.rs`), and the plain-ASCII guard that entry uses. |
| `ShIR_TextOps_Strip` | the newline strip of command substitution (`NewlineStrip`), on the reversed byte string. |
| `ShIR_TextOps_SortUniq` | the two ordering nodes `SortLines` / `UniqLines` (`try_lower_sort` / `try_lower_uniq`), modelled over the list of lines. |
| `ShIR_TextOps_Compose` | the composition nodes `Split` / `ArrayLen` / `FieldExtract`, the `ArrayLen(Split(...))` reading of `wc -w`, and `cut`'s delimiter split (which KEEPS empty fields). |
| `ShIR_TextOps_Space` | each engine's measured `\s` class (`measure-space.sh` is the pin), the word count over an ARBITRARY class (`nwords_by`), and where the emitted word split diverges from `wc -w` — with proved witnesses and an ASCII-soundness result per engine. |
| `ShIR_TextOps_Strings` | the string-algebra nodes `StringTrim` / `StringAffix` / `AffixStrip` over one generic run drop, and each renderer's measured TRIM class (`measure-trim.sh` is the pin) — the flag-blind arms, the four measured trim classes, and the Perl trailing-affix empty-pattern gap. Also the `RepeatStr` and `SubStrExtract` node obligations: `repeat_str_sound` (the loop definition is `concat (replicate n s)`, length `n * length s`, with the zero/one/empty-text identities) and `substr_extract_sound` (the C byte scan is `take len (drop off s)`, with clipping, the zero-length arm, and the past-the-end arm; negative offsets unmodelled). Also the `CaseTransform` and `CharTranslate` nodes: `case_transform_sound` (byte-table casing — length, idempotence, `uc`/`lc` composition, and every byte above 127 a fixed point; non-ASCII casing is explicitly OUT of model, with the U+00E9 witness) and `char_translate_sound` (the `tr` node: equal-length sets are the per-byte `zip` map, the short-target repeat rule lives in `tr_expand`, delete removes exactly SET1, squeeze collapses SET2 runs — `no_run`, subset, length bound; ranges/classes/escapes/`-c` are out of model). Also the `CharExtract` node: `char_extract_sound` — one contiguous byte window (`take len (drop start s)`), bounded by both `len` and the input, empty for a zero length or a past-the-end offset, contiguous in the input and invented from nothing; `cut -c` character counting, -d/comma/open-range syntax and negative offsets are out of model, with the bare-continuation-byte witness. Also the `PathName` node: `path_name_sound` — GNU basename/dirname semantics (trailing separators stripped, all-separator path is "/", basename is the suffix after the last separator, dirname the re-stripped prefix with "" → "/" and slashless → "."), giving identity-on-slashless, the root case, `set` inclusion for basename and dirname non-emptiness; Windows separators/drive letters, filesystem options and `std::path` normalisation are out of model. |
| `ShIR_TextOps_Cut` | the `CutAt` node: `find_first`/`rfind_last` as primitives (occurrence, no-match, leftmost/maximal), the four single-star cut forms with their no-match no-ops, the split identity, and `affix_strip_fold_sound`, which is general over every `s` and `n`: all four star shapes are the primitive's `take`/`drop` at the first/last occurrence with the text unchanged on `None`, and the plain branch at either end (`${v#lit*}` is AffixStrip's `strip_prefix`; `${v%*lit}` — the shape whose literal sits at the TAIL — is its `strip_suffix`, via `cut_head_last_at_trail`, whose non-empty-literal guard is exactly the empty body the fold special-cases). `cut_first_last_agree` is the general converse (the cuts coincide whenever the primitives do); the repeating-literal case lives in its own example lemma, `cut_star_first_is_not_last`. The glob engine itself is not modelled — that identification is stated, not proved. Also the `StringContains` node: `string_contains_sound` — the test is `find_first ≠ None`, equivalently "the pattern occurs as a slice of the text", with the empty pattern occurring everywhere and the empty text containing only the empty pattern. |
| `ShIR_TextOps_Field` | the field CURSOR family (`FieldStrip`, `FieldStripEnd`, `FieldGrab`): `field_grab_at_strip` (`drop off s = field_grab s off d @ d @ drop (field_strip s off d) s` — the grab and the advance are two readings of ONE cursor position), `field_strip_no_move_on_miss` and `field_strip_end_drains_on_miss` (the two advances' non-match laws, which are the whole difference between the nodes), the cursor bounds (`field_strip_le_length`, `field_strip_end_le_length`, `field_strip_gt_off_on_hit`, `field_strip_progress` — every hit consumes a byte, so the converted loop terminates), `field_strip_stuck_iff_miss` (the cursor holds exactly on a miss), the inverse reading (`field_strip_end_agrees_on_hit` / `field_strip_end_differs_on_miss`), the drained read (`field_grab_after_drain`), and the empty delimiter as the arms' non-empty guard (`field_grab_empty_delim_is_not_a_cut`). `off <= length s` is the transform's read law, stated as a hypothesis rather than assumed. |
| `ShIR_TextOps_Cutset` | the `CutsetTrim` node: the trim class as DATA, plus two modelled ALTERNATIVE readings so the divergences are comparisons, not prose. General obligations: `cutset_trim_is_trim_by` (inherits idempotence and run-only removal from Strings), `cutset_trim_removes_only_a_run`, `cutset_side_three_valued`; accurate byte-granularity facts `cutset_trim_lead_is_bytewise` / `cutset_trim_trail_is_bytewise`, and `cutset_trim_depends_only_on_members` (member-set invariance — true of both readings, which is why it is not called `needs_quotemeta`). Divergences as two-reading theorems: `perl_cutset_needs_quotemeta` (a bracket-body syntax with closing `]`, leading `^` negation, escapes and `a-b` ranges vs the literal set, on `]`, `^`, `\\` and `a-c`), `go_trim_cutset_is_codepoints` and `rust_trim_matches_is_chars` (a two-byte-UTF-8 decoder with a char-wise trim vs the byte model, on the NBSP pair). Witness lemmas keep the concrete bytes. |
| `ShIR_TextOps_Substitute` | the `Substitute` node: two fuel-bounded engines (`subst_all`, `subst_first`) over an abstract matcher — leftmost, non-overlapping, empty-match-advances-one-byte as the termination obligation, `&` as a function of the matched text. The regex syntax, the line split and `\N` are documented limitations. |
| `ShIR_TextOps_Device` | the two DEVICE-shaped nodes: the **retired** device-verb path and launch geometry (kept as the model of the deleted verb channel) (`path_join`, `groups`, `gid`, `block_ids`, `launch` — the block tiling, its coverage and its duplicate-freedom) and `CgoCall`'s argument layout (`layout`, `arg_offset`, `declared_width` — exact size, positional offsets, the split/drop/window laws), with the weaker models this refuses on each side. |
| `ShIR_TextOps_Glob` | the pattern-matching nodes: an in-theory shell-pattern fragment (`datatype pseg = PLit bytes | PAny | PStar`, matcher `pmatch`, recursion on the pattern, star as an existential split) and the laws that make the byte comparisons at `StringAffix` / `AffixStrip` / `StringContains` the pattern's special cases rather than names for it: the constructor laws (a literal matches exactly its bytes, one byte, everything), concatenation and `lit*` / `*lit` / `lit*lit` / `lit*lit*` decompositions, the BOUNDED law (a match only inspects a prefix), the shortest-match strips `strip_pre` / `strip_suf` over `Least` with their identity-on-miss, suffix/prefix decomposition, length bound and SHORTEST law, and then the LONGEST-match strips over the SAME match sets (`Max` of the prefix positions, `Least` of the suffix start positions): `strip_pre_long` for `lit*` / `*lit` / `*` with its identity on a miss, the removed bytes matching, the prefix/suffix decomposition and the length bound, `strip_suf_long` / `strip_suf_short` for the trailing pair with their own suffix laws, the occurrence bridge `occ_at` / `first_occ` / `last_occ` that makes `*lit` exactly "the first / last occurrence" (`pre_ok_star_lit_iff`, `suf_at_lit_star_iff`), each longest law at concrete bytes, the two extrema proved different (`shortest_is_not_the_longest`, `trailing_shortest_is_not_the_longest`) and the exact boundary `shell_strip_is_not_gnu_basename`, `pmatch`-shaped node bundles `glob_affix_sound`, `glob_strip_sound`, `glob_contains_sound` (so `${s#p}`, `${s%p}` and `*p*` are proved at the nodes' own byte tests), witnesses at concrete bytes, five refuted weaker models (whole-string match, greedy star, empty-matching star, `PAny` as a star, empty-on-miss strip) and the checked boundary: three constructors only, so classes, ranges, negation, extglob, brace alternation and quoting are outside the model. Already-proved parts stay untouched: the `Strings` affix bundle and the `Cut` find-primitive laws are cited, not re-derived. |
| `ShIR_TextOps_Splice` | the `StrSplice` node and the C backend's capacity-guarded fused store that consumes it. `str_splice_fold_sound`: over byte lists, with `int` offsets clamped exactly as the emission clamps them (`(_s < 0) ? bl + _s : _s`, then into `[0,bl]`), the Interpolate the fold replaces — `${b:0:$start}${repl}${b:$end}` — denotes `take (pe b start) b @ repl @ drop (sb b end) b`, the node's meaning. The in-place store is pinned by `fused_store_correct` / `sched_prefix`, the `strnlen(_slot,res)==res` guard by `guard_iff_fits` / `guard_implies_in_bounds`, a short slot by `short_slot_refused`, and the disjointness invariant is proved load-bearing by `aliasing_breaks_the_schedule` (a concrete refutation with an aliased repl). Not modelled: the rest of the eligibility routing (every refusal is the unchanged plain path) and the array length bookkeeping.
| `ShIR_TextOps_Param` | the PARAMETER-EXPANSION shapes and `cut`'s field selection. `presence = Unset \| Present bytes` keeps "unset" and "set but empty" apart, and the colon shapes are exactly the ones that test nullness: `${v:-w}` / `${v:=w}` (`def_colon`, with `def_colon_empty_word` — `${v:-}` IS `${v}` — and `def_colon_idempotent`), `${v-w}` / `${v=w}` (`def_plain`), `${v:+w}` / `${v+w}` (`alt_colon` / `alt_plain`), each with its non-null/null case law (`colon_pair_on_value`, `colon_pair_on_null`), `${#v}` on the same distinction (`plen_zero_iff_null`) and the conflation REFUTED (`colon_minus_is_not_plain`, `plus_plain_is_not_plus_colon`). bash's negative slices are modelled with the clamping bash does: `start_of` / `stop_of` / `slice_from` / `slice`, with `slice_nonneg` recovering the proven `take len (drop off)` meaning, `slice_from_last_n` (`${v: -n}`), `slice_negative_length` (`${v:0:-n}`), both past-the-end clamps, and three refutations (`negative_offset_is_not_zero`, `negative_length_is_not_ignored`, `negative_length_is_not_a_prefix`). `cut`'s `-fN`, `-fN-M`, `-fN-`, `-f1,3`, `--complement` and `-o` are selectors over the field list: `select` filters the field INDICES (`select_subset`, `select_length_le`, `select_all_range`), `select_not` is the complement (`complement_lengths`), `intercalate` is the output delimiter (`splice_single`, `splice_three`), and the plausible-but-wrong readings are refuted (`order_is_input_not_argument`, `range_is_neither_first_nor_prefix`, `output_delimiter_is_not_appended`). `intercalate_split_on` is the per-field byte identity of `Split` and `cut_keeps_trailing_empty_field` the trailing-delimiter case. Witnesses at concrete bytes throughout; one delimiter byte, not an IFS character set, and quoting/locale stay outside. |

```
isabelle build -D sh2perl/docs/fm/TextOps      # HOL only, no AFP, ~30 s
```

## The `TextSemantics`, `FsSemantics` and `FsCommands` sessions

Three sessions back node specs whose subject is NOT a pure function of a byte
string: a filter pipeline, three stat/identity predicates, and the file-mutating
commands.  They are separate directories (and separate `isabelle build`
invocations) because each imports only HOL, so none of them needs the `TextOps`
heap; `harness/transform-proofs.sh` builds all four.

| Session | Node `spec:` line it backs | The obligation |
|---|---|---|
| `TextSemantics/` (`ShIR_TextSemantics`) | `TextSemantics#filter_chain` (`text_filter.node`) | a `;`-separated `ops` list is FUNCTION COMPOSITION: `apply_chain (xs @ ys) t = apply_chain ys (apply_chain xs t)`, plus `uniq` idempotence (through `idem_aux`) that the `sort | uniq` fold relies on.  Each op's edge case is an executable `by eval` pin: `head`/`tail` over lines (a final partial line is a line), `uniq` collapsing ADJACENT lines only, `cut` printing a delimiter-free line unchanged and a past-the-end field as empty, `wc -l` counting NEWLINES (`'a\nb'` is 1), `wc -c` bytes.  `wc -w` is the six POSIX isspace bytes — with the MEASURED DIVERGENCE recorded in the theory: this box's `wc` is uutils 0.10.0, which splits at a UTF-8 NBSP (measured 2) where the documented model and GNU give 1. |
| `FsSemantics/` (`ShIR_FsSemantics`) | `FsSemantics#same_file`, `#newer_than`, `#modified_since_read` | one abstract `stat(2)` state (`dev`, `ino`, `mtime`, `atime`) and the three predicates the nodes model: `-ef` is symmetric over present paths and FALSE for two missing ones; `-nt`/`-ot` are never both true, both false when both are missing, and compare FULL timestamps (a one-unit-newer file is `-nt`; equal timestamps are not); `-N` takes mtime and atime from ONE stat and is false on a missing path.  Pins are executable states, so the documented missing-operand rules are checked, not asserted. |
| `FsCommands/` (`ShIR_FsCommands`) | `FsCommands#command_sound` (`fs_command.node`) | `snd (run c s ps) = 0 ↔ list_all (\<lambda>e. snd e = 0) (steps c s ps)` — a command exits 0 exactly when every operand's step did, so one failing operand fails the command even though the others took effect.  The per-command rules are pinned against the measured answers: `rm -f` on a missing path (0, no change), `rm` without `-f` (1), `mkdir` on an existing target (1), `mkdir` with a missing parent (1), `mkdir -p` creating every ancestor (0), `touch` creating and idempotent.  A state is a path LIST (insertion-ordered, duplicate-free), because `Set` has no code equations and a set-valued `by eval` pin would be an obligation nobody could discharge. |

Nothing here models shell state, streams or command execution. `wc` is a
function on the byte string it is handed, which is the level at which the
node contract — "this node means this value, in every renderer" — lives.

## What is proved

| Obligation | Lemma | Why it matters |
|---|---|---|
| The lowering agrees with the meaning | `lowered_wc_sound` | For every mode and source, the node `lowered_wc` emits denotes exactly `wc_count`. This is the per-node soundness statement the marketplace contract needs. |
| `wc -l` is the newline count of the text it is GIVEN | `echo_a_b_line_count`, `echo_n_x_line_count` | `echo a b \| wc -l` is 1, `echo -n x \| wc -l` is 0. |
| …and `length + 1` is not it | `strlen_plus_one_is_not_line_count`, `line_count_is_not_length_plus_one` | The pre-2026-10-22 emission, refuted. It shipped 2 for `echo a b \| wc -l` on every backend because the node said "line count" and the emission meant "length plus one". |
| The ASCII guard is neither vacuous nor a loss | `ascii_bytes_is_strlen`, `non_ascii_bytes_refused`, `utf8_e_acute_refused` | `wc -c` counts bytes, `StrLen` renderers count codepoints; the reduction fires exactly where they agree. |
| The word count matches the shell at its edges | `words_*` (8 lemmas) | empty, single word, leading/trailing/doubled whitespace, newline as separator, all-whitespace. |
| The strip keeps no leading newline | `rev_drop_last_nl_keep`, `rev_drop_last_nl_all_nl` | command substitution removes the trailing run; a surviving strip never starts with one, and a strip of nothing but newlines is empty. |
| …and strips the WHOLE run, not one newline | `rev_drop_last_nl_idem` (via `arg_cong_nl`) | chomp-one vs strip-all: a second strip changes nothing. |
| `sort` loses no line | `insert_length`, `isort_length` | the ordering step is a permutation of its input. |
| `uniq -c` counts every line exactly once | `run_count_total` | the printed run lengths sum to the number of input lines. |
| Composition: `ArrayLen(Split(t))` IS the word count | `array_len_split_is_word_count`, `lowered_wc_w_via_split` | The as-built `wc -w` reading. `split_ws` drops the empty fields a plain `split` would produce, `array_len` counts the rest, and `ws_scan` counts word starts — the three agree on every byte string, so obligation 4 above is a corollary rather than an independent model. |
| …and the filtered split is the one that has to be filtered | `unfiltered_split_overcounts_leading`, `unfiltered_split_overcounts_trailing`, `filtered_split_counts_*` | Two negative controls: an unfiltered split of `" a"` returns two fields for one word, and the filtered idiom returns one. The drop-empty step is load-bearing, not cosmetic. |
| A field is never empty and never contains whitespace | `split_ws_fields_clean`, `field_scan_no_empty`, `field_scan_ws_free` | Composition needs the shape, not just the count: `StrLen(FieldExtract(...))` downstream of a `Split` measures a word, not a run of whitespace. |
| `cut -dD -fN` keeps the empty fields | `length_split_on`, `cut_keeps_empty_field`, `cut_empty_field_is_empty`, `cut_field_two` | `a,,b` with `-d, -f2` is the empty string, and it is NOT what the whitespace split would return (`ws_split_would_lose_empty_field`) — the two splits are deliberately different nodes' business. |
| Every engine's class CONTAINS POSIX space, and each divergence is an equation | `posix_subset_all`, `js_extra_locus`, `py_extra_locus`, `perl_extra_locus`, `go_extra_locus`, `perl_bytes_extra_locus` | "Where the emit is wrong" is a proved predicate over every byte, not a paragraph. Every class is a SUPERSET of `is_ws`, so no renderer splits LESS than the shell: divergences are always over-counts. |
| …and the differences are exactly the documented ones | `posix_is_the_ascii_part_of_unicode`, `perl_bytes_is_unicode_minus`, `js_is_unicode_plus_bom_minus_nel`, `py_is_unicode_plus_ascii_separators`, `go_measured_is_unicode`, `perl_unicode_measured_is_unicode` | JS carries U+FEFF and loses U+0085; Python adds 0x1C..0x1F BELOW 128; Perl's own class depends on whether the string is upgraded (a runtime property, not a codegen one) — the byte model loses NBSP and NEL. |
| The emitted expression is NOT the node's value — proved, twice | `js_nbsp_rendering_is_not_the_model`, `python_separator_rendering_is_not_the_model` | NBSP in UTF-8 (0xC2 0xA0) is one word to `wc -w` and two to `\s`-splitting JS; 0x1C is one word to `wc -w` and two to Python's `str.split()`, and it is ASCII. |
| An ASCII source is sufficient for three renderers and INSUFFICIENT for Python | `js_ascii_rendering_is_sound`, `go_ascii_rendering_is_sound`, `perl_unicode_ascii_rendering_is_sound`, `python_has_no_ascii_guard`, `rendering_is_sound_exactly_for_the_posix_classes` | The guard `lowered_wc` already applies to `StrLen` would fix JS/Go/Perl and cannot fix Python: `python_has_no_ascii_guard` refutes the guarded statement with an ASCII string. |
| A trim is a run drop, and it is a projection | `trim_by_idem_both`, `trim_by_idem_pre`, `trim_by_idem_suf`, `string_trim_idem`, `lead_drop_untouched`, `trail_drop_untouched`, `string_trim_interior_kept` | all four flag pairs are idempotent, and a trim removes a RUN from each end and nothing else — the interior survives byte for byte. |
| The affix TEST is an existential, on both sides | `affix_pre_is_the_existential`, `affix_suf_is_the_existential`, `has_affix_too_long` | `take (length p) t = p` and `drop (length t - length p) t = p` are the existentials `startsWith`/`endsWith`/`strip_prefix` compute, with the empty pattern an affix of everything and a longer pattern never one. |
| `AffixStrip` is that test plus a slice, ONCE | `affix_strip_shape_pre`, `affix_strip_shape_suf`, `affix_strip_strips_one_occurrence`, `affix_strip_is_not_idempotent`, `affix_strip_pre_length` | The emitted `if affix then slice else t` IS the node, so the Rust `strip_prefix(..).unwrap_or(t)` and ESTree `startsWith ? slice : t` shapes coincide; and one occurrence means it is not `trim_start_matches`. |
| The Perl trailing-affix arm is right EXACTLY on non-empty patterns | `perl_suffix_test_is_the_model_for_nonempty_patterns`, `perl_suffix_test_differs_exactly_at_the_empty_pattern` | `substr($t, -length($p)) eq $p` equals the node for `p ≠ []` and is FALSE for `p = []`, where `endsWith("")` and the shell are true; the leading arm (`index($t,$p)==0`) has no such hole. |
| The trim classes are measured, and one renderer's comment is wrong | `js_trim_measured_is_js_ws`, `py_trim_measured_is_py_ws`, `trim_measured_is_unicode`, `python_trim_class_is_not_its_source_comment` | JS `trim()` = `js_ws`; Python `strip()` = `py_ws` (`str.isspace()`, so 0x1C..0x1F and NBSP too); Rust and Go = Unicode White_Space. The source comment claiming a fixed six-byte ASCII set describes a different function from the one the line calls. |
| Java and Zig are two more classes, neither with a guard | `java_is_unicode_minus_nonbreaking_plus_separators`, `zig_is_the_renderer_literal`, `java_trim_has_no_ascii_guard`, `zig_trim_is_not_sound_on_ascii` | Java's `strip()` adds 0x1C..0x1F (ASCII) and drops the non-breaking code points; Zig trims the literal `" \t\n"`, three of six POSIX bytes, so it misses a carriage return on plain ASCII. |
| ASCII soundness per trim renderer | `estree_trim_ascii_is_sound`, `go_trim_ascii_is_sound`, `rust_trim_ascii_is_sound`, `perl_trim_ascii_is_sound`, `python_trim_has_no_ascii_guard` | The guard buys soundness for the four renderers at the flags they honour (Perl at EVERY flag pair, since it is the only arm that selects the primitive from the flags), and for none of Python, Java or Zig. |
| Four arms ignore `leading`/`trailing` — a latent contract gap | `flag_blind_renderers_are_wrong_for_one_sided_trims`, `flag_blind_renderers_are_right_at_both_ends` | ESTree/Go/Rust/Zig call a both-ends primitive, so a one-sided `StringTrim` is mis-rendered by them; the only emitter today passes `(true, true)` (`src/transforms/text_ops.rs`), which is why the corpus is green. |

## Deliberate modelling choices

- **Byte strings, not character strings.** `type_synonym bytes = "nat list"`.
  This is what makes the ASCII guard meaningful: in an unencoded model
  `-c` and `-m` are both `length`, so the guard's role lives in the
  renderer's codepoint `StrLen`, and the model states it as the condition
  (`ascii`) under which the two agree.
- **Counts as folds, no token lists.** `nl_count` is a filtered length;
  `word_count` counts word STARTS (`ws_starts`). An earlier draft defined
  `wc -w` as "split into maximal whitespace-free runs and drop the empties";
  the run-list function needs a nested `if`/`let` whose reduction behaviour
  under `simp` is hostile, and none of the obligations need the list — only
  the count. The fold form is the one an implementation would write anyway.
- **No trailing-newline flag in the model.** The lowering is a function of
  `(mode, source text)`. The bug was a second newline invented inside the
  line arm; a shape that cannot be written that way is the shape the model
  rules out.
- **Two splits, on purpose.** `split_ws` (whitespace, drops empties) and
  `split_on` (literal delimiter, keeps them) are separate functions because
  they are separate nodes' business: `wc -w` counts words, `cut -f2` picks a
  column, and `cut` on `a,,b` must yield the empty field. Collapsing them
  into one "split" would make the model disagree with `cut`.
- **The classes are MEASURED, and the measurement is committed.**
  `TextOps/measure-space.sh` prints each engine's whitespace class over
  U+0000..U+10FFFF with the version strings it ran against, so the
  `*_ws_list` tables can be re-derived rather than trusted as a doc quote.
  The lists are defined independently (not as "Unicode plus these"), which
  makes every relation between them a proof (`*_extra_locus`,
  `perl_bytes_is_unicode_minus`) instead of a re-definition.
- **The trim classes are measured by a SECOND script.**
  `TextOps/measure-trim.sh` walks every code point through Perl's `s/^\s+//`
  and `s/\s+$//`, JS `trim()`, Python `strip()`, Rust `trim()`, Go
  `TrimSpace`, Java `strip()` and (as a set, since it is a literal in the
  renderer) Zig's `" \t\n"`, and prints the version strings. The
  `*_trim_list` tables are its transcription, defined independently of the
  Space theory's `*_ws_list`, so the four coincidences are proved
  (`js_trim_measured_is_js_ws`, `py_trim_measured_is_py_ws`,
  `trim_measured_is_unicode`) rather than assumed — which is how the
  renderer's own comment was caught claiming `is_ws` for Python's `strip()`
  when the measurement is `py_ws`.
- **`FieldExtract` is modelled as "the N-th field, or nothing"**
  (`field_or_empty`), 1-based like `cut`, with the past-the-end case
  printing an empty line rather than erroring. The node's `fields` field is
  a `vec_field_range` and its `output_delimiter` is not modelled yet (see
  open targets).

## Open targets (stated, not yet proved)

This list is EMPTY for the text-ops slice as of 2026-11-13: the last entry —
`FieldExtract`'s `-fN-M` / `-f1,3` / `--complement` / `--output-delimiter` —
is now theory (`ShIR_TextOps_Param`). Nothing here is faked with a
`quick_and_dirty` escape hatch; the session builds with `quick_and_dirty =
false` and any new gap goes back on this list as a stated target rather than
into the theory as an unproved step.

What is deliberately NOT on this list, because it is outside the fragment and
is proved to be outside (rather than merely unmentioned): character classes,
ranges, negation, extglob, brace alternation and backslash quoting
(`fragment_is_three_constructors` and the one-byte tests in
`ShIR_TextOps_Glob`); locale whitespace (`ShIR_TextOps_Space`); IFS as a SET
of characters, and quoting inside an expansion word (`ShIR_TextOps_Param`) —
this session models one delimiter byte and the whitespace class.

### Closed: the strip, sort and collapse targets (2026-11-13)

The three targets this list used to carry are proved, and neither needed the
cons/append rewrite the entries blamed:

- **`rev_drop_last_nl_prefix`** (`ShIR_TextOps_Strip`) — stated in the take/drop
  shape instead. `rev_drop_last_nl_is_a_drop` says the strip is exactly
  `drop (lead_nl_count u) u` (so the old "associativity under a hypothesis"
  step never had to be done), and the node-level equation
  `rev_drop_last_nl_prefix` is `newline_strip s = take (length s - lead_nl_count
  (rev s)) s`, the first conjunct of `newline_strip_sound`.
- **`sorted_insert` / `isort_sorted`** (`ShIR_TextOps_SortUniq`) — now say what
  the node promises: sorted, every line's OCCURRENCE COUNT unchanged (nothing
  lost, nothing duplicated — the statement this session can make without
  HOL-Library's `perm`), and the length unchanged. The sorted-only halves live
  on as `sorted_insert_sorted` / `isort_sorted_sorted`.
  ADJACENT-FREE is deliberately NOT among these conjuncts, because for plain
  sort it is false: duplicates stay adjacent (`[a,b,a]` sorts to `[a,a,b]`).
  Adjacent-free belongs to the `sort -u` value, and is proved there as
  `drop_runs_no_adjacent_eq` / `drop_runs_adj_free`.
- **`drop_runs_idem`, `drop_runs_no_adjacent_eq`, `sort -u = uniq . sort`** —
  `drop_runs_idem` was already proved; the no-equal-neighbours fact is now
  stated in index form (`drop_runs_no_adjacent_eq`: no `i` with
  `drop_runs ls ! i = drop_runs ls ! Suc i`) as well as via `adj_free`, and the
  composition is `sort_u_composition`: collapsing twice is collapsing once, the
  collapse is already sorted so re-sorting it is the identity, and it is
  sorted and adjacent-free. (The head-only form
  `\<nexists>x y zs. xs = x # y # zs \<and> x = y` is NOT equivalent to
  adjacent-free — it tests a single pair — which is why the index form is the
  statement used.)

### Closed: `\s` is not POSIX space (2026-11-11)

This was the first open target this list carried. `ShIR_TextOps_Space` closed it the
way the entry said it had to be closed — by putting the engines' class in the
model — and the answer is narrower and less comfortable than the prose was:

- every measured class is a SUPERSET of POSIX space, so the divergence is
  always an over-count, and the extra bytes are listed by `*_extra_locus`
  as equations over all `c`;
- the emit is refuted by two evaluated witnesses (NBSP over UTF-8 for JS,
  0x1C for Python), and the ASCII-soundness result holds for JS, Go and Perl
  (Unicode model) but not Python, where the counterexample is itself ASCII;
- Perl's DEFAULT (byte) `\s` is a different set from its Unicode one, so the
  class is a property of the run-time string, not of the emitted code —
  `perl_bytes_is_unicode_minus`;
- Java, C and Sh render `wc -w` through `shWcWords` / `_sh_wc_words`, not
  through a regex split, so this gap is a property of the Perl/Estree/Go/
  Rust/Python renderers only.

What is deliberately NOT decided: whether the fix is to refuse `-w` on
non-ASCII sources, to narrow each renderer to `[\t\n\v\f\r ]`, or to count
bytes. Each needs the locus lists and none is a proof obligation.

### Closed: trim and affix (2026-11-12)

Target 2 of the list below, discharged in `ShIR_TextOps_Strings`. The answers
that were prose before:

- `StringTrim`'s `leading`/`trailing` are part of the node, and FOUR of six
  renderers do not implement them (ESTree, Go, Rust, Zig call a both-ends
  primitive). The transform only ever emits `(true, true)` today, so the gap
  is latent — and both halves are proved: those arms are wrong for one-sided
  flags and right at the pair that is actually emitted.
- The trim classes are a MEASURED property: JS = `js_ws`, Python = `py_ws`,
  Rust = Go = Unicode White_Space, Java a fourth class (0x1C..0x1F in,
  non-breaking points out), Zig a three-byte SUBSET of POSIX space. Python's
  renderer comment is refuted by its own measurement, and every counterexample
  (0x1C, CR) is ASCII, so an ASCII guard cannot rescue Python, Java or Zig.
- The affix test is an existential and both the `startsWith`-style condition
  and the `strip_prefix`-style option compute it, empty pattern included.
- The one wrong arm is Perl's trailing `StringAffix`: `substr($t,
  -length($p)) eq $p` is false for `p = []` where `endsWith("")` and the
  shell are true. It is proved equal to the node exactly on non-empty
  patterns, which is the premise a transform rule needs.

What is deliberately NOT decided: whether to refuse `StringTrim` outside its
measured class, to narrow each renderer to the target's byte set, or to add a
byte-set node the lowering spells out per backend. Also unmodelled here:
`StringAffix`/`AffixStrip` inside a loop (`${s#p}` under `read`), which needs
the state tier.

### Closed: the node-spec promises (2026-11-13)

Every `spec:` line in `src/shir_nodes/*.node` now resolves to a theorem. The
three that did not — `newline_strip_sound`, `uniq_lines_sound`,
`substitute_sound` — are proved, and so is a fourth the new checker found
(`sort_lines_sound`). `harness/check-node-specs.pl` (workspace `harness/`) makes
"no dangling spec" a machine check: it collects every `theorem`/`lemma`/
`definition`/`fun` under `docs/fm` and fails on a `spec:` naming one that does
not exist. It reports 75 resolved, 0 unstated, 0 pending, 0 dangling.

- `newline_strip_sound` (`ShIR_TextOps_Strip`): the node is the trailing-run
  removal, with the run length and the prefix equation.
- `uniq_lines_sound` (`ShIR_TextOps_SortUniq`): the collapse equals the
  streaming "keep unless equal to the previous line" filter.
- `sort_lines_sound`, and with it the open-target items
  `rev_drop_last_nl_prefix` (as `newline_strip_sound`'s take/drop equation),
  `sorted_insert` / `isort_sorted` / `drop_runs_idem` / `drop_runs_adj_free`:
  `sort -u` is the run collapse of the sorted list, so it is sorted,
  adjacent-free, idempotent under re-sorting, and invents nothing.
- `substitute_sound` (`ShIR_TextOps_Substitute`) and `cutset_trim_sound`
  (`ShIR_TextOps_Cutset`) — the two new theories.

### Closed: the last two specs, `cgo_call` and `gpu_op` (2026-11-13)

Both nodes had the same shape of residue: their names promised an "effect" no model of
bytes could carry, so the obligation was unstated. Each is now resolved on the part that
IS provable without device memory or a C ABI, and the rest is named.

`gpu_op` — `TextOps#gpu_op_sound` (`ShIR_TextOps_Device`) proves the DEVICE PATH (the
kernel argument list is `path_join segs verb`, whose last segment is the verb and whose
prefix is the directory) and the LAUNCH GEOMETRY: `groups n b` is the ceil block count,
`launch n b` is the list of global thread ids, it has exactly `groups n b * b` entries
(`launch_length`), none of them past the group's bound (`launch_bounds`), all distinct
(`distinct_launch_of`) and together exactly the ids below `groups n b * b`
(`launch_tiles`, `launch_covers_exactly_once`) — so every work item is dispatched once and
none twice, which is what a `n / b` (floor) or a `b + 1` stride block does not do
(`floor_rounding_is_not_a_launch`, `stride_hole_is_not_a_launch`, and
`covering_alone_is_not_enough` for coverage without duplicate-freedom).

`cgo_call` — `TextOps#cgo_call_sound` proves the ARGUMENT LAYOUT: the buffer is
`layout args = concat (map snd args)` so its length is the sum of the blob lengths
(`layout_length`); `arg_offset args k` is the sum of the earlier blobs and adds exactly one
blob per step (`arg_offset_cons`); the buffer splits at that offset (`layout_take_split`),
dropping it leaves exactly the later arguments in order (`layout_drop_offset`), and taking
the blob's length there returns that argument's blob (`layout_arg_window`). Refuted: per
argument padding (`padding_breaks_the_size_law`), laying arguments out by size
(`reordered_layout_differs`), dropping the last one (`dropping_an_argument_loses_its_bytes`)
and treating the buffer alone as the argument list (`layout_alone_is_not_the_argument_list`).

### Referee pass: two resolved specs were renames (2026-11-13)

`check-node-specs.pl` proves that a `spec:` RESOLVES; it cannot tell a law from a
definition unfolded. Two of the resolved specs were the node's own definition restated, so
they would have proved nothing about behaviour:

- `string_trim_sound` was `string_trim pre suf s = trim_by is_ws pre suf s` — `refl`. It
  now carries the trim algebra at the node's name: the four flag cases, idempotence for the
  three flag pairs that can be idempotent, `set ⊆ set`, `length ≤ length`, and the RUN law —
  `∃a b. s = a @ string_trim True True s @ b` with every removed byte in the class, i.e. the
  interior untouched. Two general laws were added for it (`lead_drop_length_le` /
  `trail_drop_length_le` and the run laws `lead_drop_prefix_all` / `trail_drop_suffix_all`),
  and the node refutes a one-byte strip (`trim_one_is_not_the_node`) and trim-as-filter
  (`filtering_is_not_trimming`).
- `string_affix_sound` was the two `take`/`drop` equations — the definition again. Its
  promise is the `[[ $x == P* ]]` reading, so it carries `has_affix t p True ⟷
  (∃r. t = p @ r)` and its suffix mirror, the empty-pattern / empty-text / too-long /
  bounded laws, and it refutes MATCHING ANYWHERE (`anywhere_is_not_the_affix` — Perl
  `index() != -1` where the prefix arm needs `== 0`) and a length-only test
  (`length_alone_is_not_the_affix`).

`type_assert_sound` is the one spec still definitional on purpose: its promise IS that the
type tag is ignored (`ta_val k v = v`), so there is no behaviour left to state. The other
44 keep their shape — each states a law about its node's value.

### The node map, and what `check-node-specs.pl` will and will not accept

`harness/check-node-specs.pl` (workspace `harness/`) reads every `spec:` in
`src/shir_nodes/*.node` and resolves it against the theories that a `ROOT`
actually builds. Four verdicts, and only `proved` is silent success:

- `proved` — a `theorem`/`lemma`/`corollary` of that name, in a theory belonging
  to the session the spec names, and that theory is listed in a `ROOT`;
- `NOT A THEOREM` — the name is a `definition`/`fun`; a definition cannot be an
  obligation (this closed the "looks resolved" hole);
- `OUTSIDE THE BUILD` — the name exists only in a theory no `ROOT` lists, e.g. an
  untracked WIP file. It is deliberately NOT counted as proved;
- `DANGLING` — no such name at all.

`spec: pending TextOps#name` names an open obligation without letting it look
proved: it is counted as pending, and if the name ever starts resolving the check
fails and asks for the line to be promoted. `spec: none (<reason>)` is the
deliberate no-obligation form. `--map` prints the node→theorem table below and
`--selftest` runs the five negative controls (real theorem, definition, dangling
name, wrong session prefix, unbuilt theory).

Current inventory: **75 resolved, 0 unstated, 0 pending, 0 errors**.

The 75 resolved specs (72 distinct theorems; `lowered_wc_sound` covers three
nodes, `strip_pre_long_star_lit` two (`cut_at`, `path_name`), and
`field_extract`, `split`, `substr_extract`, `substitute`, `uniq_lines`,
`cutset_trim` and `cut_at` cite several each):

| node | theorem |
| --- | --- |
| `affix_strip` | `affix_strip_sound`, `glob_strip_sound`, `strip_pre_is_the_node`, `strip_suf_is_the_node` |
| `array_len` | `array_len_split_is_word_count` |
| `case_transform` | `case_transform_sound` |
| `char_extract` | `char_extract_sound` |
| `char_translate` | `char_translate_sound` |
| `cut_at` | `cut_at_sound`, `strip_pre_long_star_lit`, `strip_pre_long_lit_star`, `strip_suf_long_star_lit`, `strip_suf_short_lit_star` |
| `field_grab` | `field_grab_at_strip` |
| `field_strip` | `field_strip_no_move_on_miss` |
| `field_strip_end` | `field_strip_end_drains_on_miss` |
| `cutset_trim` | `cutset_trim_is_trim_by`, `cutset_trim_sound` |
| `field_extract` | `cut_keeps_empty_field`, `field_or_empty_out_of_range`, `select_subset`, `complement_lengths`, `splice_single`, `splice_three`, `order_is_input_not_argument`, `range_is_neither_first_nor_prefix`, `output_delimiter_is_not_appended`, `select_all_keeps_every_field` |
| `address_of` | `address_of_sound` |
| `clone_deep` | `clone_deep_sound` |
| `counted_for` | `counted_for_sound` |
| `deref` | `deref_sound` |
| `spread` | `spread_sound` |
| `element_read` | `element_read_sound` |
| `field_read` | `field_read_sound` |
| `map_literal` | `map_literal_sound` |
| `path_name` | `path_name_sound`, `strip_pre_long_star_lit`, `shell_strip_is_not_gnu_basename` |
| `newline_strip` | `newline_strip_sound` |
| `reg_count` | `lowered_wc_sound` |
| `reg_sub` | `reg_sub_sound` |
| `regexp_find` | `regexp_find_sound` |
| `repeat_str` | `repeat_str_sound` |
| `sort_lines` | `sort_lines_sound` |
| `split` | `split_ws_len`, `split_ws_fields_clean`, `intercalate_split_on`, `cut_keeps_trailing_empty_field` |
| `str_len` | `lowered_wc_sound` |
| `str_splice` | `str_splice_fold_sound` |
| `read_line` | `read_line_sound` |
| `take_lines` | `take_lines_sound` |
| `type_assert` | `type_assert_sound` |
| `walk_dir` | `walk_dir_sound` |
| `cgo_call` | `cgo_call_sound` |
| `foreach_line` | `foreach_line_sound` |
| `gpu_op` | `gpu_op_sound` |
| `string_affix` | `string_affix_sound`, `glob_affix_sound` |
| `string_contains` | `string_contains_sound`, `glob_contains_sound` |
| `string_trim` | `string_trim_sound` |
| `substitute` | `substitute_sound`, `substitute_line_domain_sound` |
| `substr_extract` | `substr_extract_sound`, `slice_nonneg`, `slice_from_last_n`, `slice_negative_length`, `negative_offset_is_not_zero`, `negative_length_is_not_ignored`, `negative_length_is_not_a_prefix` |
| `uniq_lines` | `uniq_lines_sound`, `uniq_lines_skip_sound` |
| `word_count` | `lowered_wc_sound` |

`str_splice.node` is the case the checker was extended for, and it is now closed
the right way. A theorem named `str_splice_fold_sound` existed, but only in
`ShIR_TextOps_Splice.thy`, which was untracked WIP that no `ROOT` listed — citing
it then would have been reported as `OUTSIDE THE BUILD`, not as proved. That
theory is now tracked and listed in `ROOT` (it builds with zero errors), and the
node cites `TextOps#str_splice_fold_sound`.

### `take_lines` closed by fixing the binding, not the model (2026-11-13)

`take_lines` (the `head -n` / `tail -n` node) is stated at the BYTE level, which is
why it needs no line-splitter inverse: `count_lf` counts LF bytes, `nlines s` is
that plus one, and `cut n s` is "cut at the Nth LF and drop that LF" — the split on
LF keeping empty fields, take, rejoin-with-LF, no-trailing-terminator reading the
renderers implement, expressed without ever building a list of lines. The theorem
`take_lines_sound` gives the truncation law (`s = cut n s` when the text has at most
`n` lines, else `s = cut n s @ LF # r`), the prefix and length facts, the terminator
count (`min (n - 1) (count_lf s)`, hence `nlines (cut n s) = min n (nlines s)` for
`0 < n`), the one-line and two-line edge cases, the from-end count law
(`count_lf (drop_lf k s) = count_lf s - k`) and the byte-mode slice, with three
`eval` witnesses (an everyday three-line take, the empty/`N = 0`/missing-terminator
edges, and CR/UTF-8/NUL pass-through).

The earlier attempts failed on proof engineering and the diagnosis matters: the
recursion's non-terminator branch recurses on the TEXT, so induction has to run on
the text with the count abstract and split by `case_tac`, not the other way round;
and `cases` will not substitute a ⋀-bound or schematic argument, which is why every
attempt left `cut (Suc n) []` unreduced. The multi-pattern `fun` equations were the
second half of the trap (`cut (Suc n) []` matches neither `cut (Suc 0) []` nor
`cut (Suc (Suc k)) []` symbolically), so the definition uses a single `Suc` equation
with nested `if`s. Two witness expectations were also wrong at first and the
definitions caught them: `cut 2 [97, LF]` is `"a" LF`, not `"a"`, and the last line
of `"a" LF "b" LF` is the empty one.

### `map_literal` gets its assoc-list model (2026-11-13)

`map_literal` was stuck behind "the char-map laws do not apply to it", which was
true but not an obligation. The renderer settles what it means: with
`length keys = length values` it emits an ObjectExpression of the zipped pairs in
order with `computed` keys (runtime stringification by the host object model), and
otherwise it refuses into the `sh2.*` fallback. So the obligation is about an
association list plus one ABSTRACT stringifier `st`: `map_lookup st q` is "the last
value whose stringified key equals the stringified query". `map_literal_sound` proves
the entries are `zip keys values` (hence `min` of the lengths), the structural law
`map_lookup st q (ps @ [(k, v)]) = (if st k = st q then Some v else map_lookup st q ps)`
— which makes a DUPLICATE key last-wins, as a JS object literal is — the all-miss
case, and both corollaries on `zip (ks @ [k]) (vs @ [v])`, with witnesses for a hit, a
duplicate and a miss, plus a stringifier that collides two distinct keys. Explicitly
not promised: the stringification rule itself, property ORDER/iteration (JS reorders
integer-like names, so the laws are about lookup), expression evaluation order, the
length-mismatch refusal, and anything beyond bytes.

### `regexp_find` over an abstract matcher (2026-11-13)

`regexp_find` is the leftmost regex match as a string, `""` when nothing matches, and
every backend renders it by extracting the match from what its engine reports — so the
obligation is over an abstract matcher that reports a DECOMPOSITION
`(prefix, matched, suffix)` or `None`, not over one dialect's answers.
`regexp_find_sound` proves the four things a renderer relies on: no match gives `""`;
a reported match gives exactly the reported bytes (no re-derivation, re-encoding or
normalisation); `""` means no match OR an empty match, so `""` is not evidence of a
miss; and a matcher reporting a genuine decomposition returns bytes that occur in the
subject (`s = p @ result @ q`), which is what makes a `take`/`drop` rendering sound.
Leftmost-ness itself is the abstraction's premise, stated as scope rather than
re-proved, along with the dialect, capture groups and evaluation order.

### `reg_sub`: the substitution engine, non-global and global (2026-11-13)

Two facts in the tree decide the shape of this spec. The lowering builds the node only
for a provably SINGLE-LINE literal (`single_line_literal` in `transforms/text_ops.rs`),
because a whole-string application would otherwise match across newlines — a different
function; and `line_mode` is declared on the node and set by the proposed lowering in
the backend worktrees, but no renderer in this tree reads it. So the statement is:
an ABSTRACT matcher reporting a leftmost match as `(prefix, matched, suffix)` (or
`None`), an ABSTRACT replacement `R` of the matched text (where sed's `&`/`\N`
language lives), `rs_first` for the non-global arm, `rs_all` for the fuel-indexed
global fold, and `per_line`/`lines_of`/`join_lf` for the line arm.

`reg_sub_sound` proves: non-global is the one-step fold and `rs_all … 1` is exactly it;
global folds over consecutive decompositions of the successive suffixes, fuel 0 being
the identity; an unmatched subject is returned byte-identical at any fuel in both arms;
a genuine matcher with the identity replacement makes the whole fold the identity; and
on a subject with no LF the per-line fold equals the whole-subject substitution, so the
two arms cannot disagree on the input class the lowering admits. Witnesses: a global
substitution over three matches, the non-global single substitution, a no-match subject,
a deletion (empty replacement) and a per-line case. Scope notes in the theory and the
node: greediness/alternation/search order, the regex dialect, the replacement syntax
(abstracted as `R`; `expand` is the concrete one), the engine-owned empty-match advance,
the source trailing newline, and argument evaluation.

### Four "effect" nodes that had a real contract (2026-11-13)

The remaining `spec: none` reasons were mostly `effect: …`, but four of them carry a
denotational contract worth pinning. `read_line` is the LF model's first feature — the
value is the text cut at its first LF with that LF dropped — so
`read_line_sound` proves the chomp law (the value has no LF at all), that an
unterminated subject is read whole (the EOF case), and that a terminated one splits into
value, terminator and remainder; the stream/device is scope. `element_read` and
`field_read` read one entry out of a composite value, which lands on the MapLiteral
association list: `element_read_sound` proves the read IS `map_lookup` over the zipped
entries, that a key occurring LAST reads back its own value (so duplicates are last-wins,
matching the literal), and the all-miss case; `field_read_sound` proves a field read is
an element read with the name's bytes as the query, plus the same last-wins readback.
`type_assert` is a checked passthrough, so `type_assert_sound` proves the value is its
operand for every kind and that two kinds agree — no coercion; whether the check fires
is the frontend's/backend's business. Witnesses cover the chomp (`"a\nb"` reads `"a"`,
`"ab"` reads whole), a duplicate-key readback, a field read and its last-wins variant, all
at byte level.

### Five more value-level laws, and four named gaps (2026-11-13)

Re-triaging the parked `effect: …` notes (rather than trusting them) found five nodes with
a value-level contract the model here supports. `counted_for`: the loop variable's
sequence has length = the budget, n-th value `init + n * step`, so first value and
successive differences are pinned — an off-by-one or a dropped increment fails it.
`spread`: flattening is the identity on one-element groups, its length is the sum of the
parts, appending groups concatenates (order preserved where the spread sits), and
duplicates survive. `address_of`/`deref`: over a minimal heap (address → bytes), a write
then a read of the same address returns the stored bytes, writing back what was read is a
no-op, and another cell's write does not disturb this one — the pair composes to identity
on values, which is exactly what a backend rendering `&x`/`*p` as the value itself would
break. `clone_deep`: the copy's value equals the source's (`hread b (clone_cell a b h) =
hread a h`) and mutating the copy through a different address leaves the source unchanged
— the independence law a shallow copy breaks. Witnesses at byte level for each, including
`counted_vals 5 (-2) 3` (a descending step) and a clone-then-mutate.

Nothing is unstated any more; what a model this size cannot reach is named in the node
that stops at it rather than left as the bare word "effect". `cgo_call` fixes the ARGUMENT
LAYOUT (exact size, position, order) and says so: the C ABI type mapping beyond width,
ownership and lifetime of returned pointers, the errno channel and the call's effect on
process state are the foreign function's contract, not the node's. `gpu_op` fixes the
DEVICE PATH and the LAUNCH GEOMETRY — the write's target path, the ceil block count, the
grid's block ids, and the proof that the launch tiles its work exactly once — and says so:
device memory (allocation, transfers, synchronisation, async completion ordering) and the
kernel's own effect are outside it. `foreach_line` now carries a position/cost contract
(`lines_of_cost`, `lines_of_position`) with the stream residue named; `walk_dir` carries
its tree and traversal laws with the symlink/cycle policy named. `clone_deep`'s "shares no
path" for a NESTED structure likewise needs an alias/heap-identity model with per-cell
provenance, which is stated in its node.

### The two obligations that were thinner than their names (2026-11-13)

A referee pass over the two nodes the previous slice reported as "proved" found
both theorems narrower than the promises their node files make. Both are now
brought up to the node, and the residue is named rather than implied.

**`substitute_sound`** (`ShIR_TextOps_Substitute`) was, and still is, the engine
theorem: (1) a zero-length match copies one byte and advances, (2) a match of
length `Suc k` emits the replacement of the matched text and continues at
`drop (Suc k) s` (leftmost, non-overlapping, never retried at the same
position), (3) no match anywhere leaves the text unchanged. Termination is not
assumed: `subst_all_extra`/`subst_first_extra` prove extra fuel never changes
the answer, `substitute_*_fuel_suffices` turn that into "the text's length is
enough fuel", and `substitute_empty_match_advances` states the advance rule on
its own. What was missing was the REPLACEMENT LANGUAGE: `&` was only proved for
the single replacement `[38]` and `\N` was not modelled at all. `expand` now
parses sed's replacement string — `&` the matched text, `\N` capture `N` of the
matcher's report, `\&` and `\\` the literals, an out-of-range escape copied
through so the function stays total — and `substitute_expand_leftmost` /
`substitute_expand_empty_match_advances` state the engine's two rules for it,
for every matcher. What remains abstract is the matcher's REPORT (which captures
a compiled regex produces). The node's LINE domain is closed as well:
`substitute_line_domain_sound` is proved and the node's second `spec:` cites it,
so no obligation there is pending.

**`uniq_lines_sound`** (`ShIR_TextOps_SortUniq`) was `drop_runs ls =
collapse_prev ls None` — a real collapse statement, but silent about the `-c`
counts, so a model with correctly chosen survivors and wrongly split counts
would have satisfied it. It is now six conjuncts: the streaming filter, the
reconstruction `ls = concat (map (λ(n,x). replicate n x) (run_count ls))`, the
printed lines being the collapse, every count at least one, the counts summing
to the input length, and no equal neighbours surviving. The reconstruction is
the conjunct with teeth: `[a,a,b]` with counts `(1,2)` reconstructs `[a,b,b]`,
so the counts cannot be re-split. `uniq -s N` is closed too: `uniq_lines_skip_sound` proves the suffix-comparing
collapse — it compares after dropping `skip` characters and keeps the FIRST line
of the run, while `drop_runs` keeps the last, so it is a partition under that
relation rather than a corollary — and the node's second `spec:` cites it.

### Closed: CutsetTrim (2026-11-13)

`cutset_trim.node`'s `spec:` is `TextOps#cutset_trim_is_trim_by` (the node IS
`trim_by` at the cutset's membership test) together with
`TextOps#cutset_trim_sound` (the same identity with the side field unfolded, for
all three sides), over arbitrary text and cutset. The other obligations are
general theorems too — `cutset_trim_is_trim_by`, `cutset_trim_removes_only_a_run`
(suffix/prefix/non-member head, inherited from the Strings library),
`cutset_side_three_valued` (three values, three `(lead, trail)` pairs,
`(False, False)` unreachable) — and the granularity facts are named for what they
say: `cutset_trim_lead_is_bytewise`, `cutset_trim_trail_is_bytewise`,
`cutset_trim_depends_only_on_members`.

The three divergences are now theorems that compare TWO READINGS, so dropping
the quoting or collapsing code points to bytes would make each of them false:

- `perl_cutset_needs_quotemeta` — a toy but honest syntax for a bracket body
  read WITHOUT `\Q..\E` (`uq_body`/`uq_scan`/`uq_class`: `]` closes the class, a
  leading `^` negates, a backslash escapes, `a-b` is a range) against the literal
  member set. Four rows, each naming the byte and the trim where they part: `]`
  closes immediately so the unquoted class is empty; `^` negates; `\]` escapes
  the bracket so the backslash itself is lost; `a-c` is a range so `b` joins.
- `go_trim_cutset_is_codepoints` and `rust_trim_matches_is_chars` — a two-byte
  subset of UTF-8 (`decode2`/`encode2`, a character integer removed only when all
  its bytes are in the cutset) against the byte model. On U+00A0 the byte model
  removes the lead byte `0xC2` and answers `[0xA0, 0x61]`, which does not decode
  at all, while the char-wise reading cannot split the character; at the trailing
  end the byte model removes the continuation byte `0xA0` and leaves a lead byte
  with no continuation.

Modelled: the bracket syntax above and two-byte UTF-8 with a char-wise trim.
NOT modelled: Perl's real regex compiler, three- and four-byte sequences, and the
renderers' own behaviour on undecodable input (the toy returns the argument
unchanged; the real arms substitute replacement characters). No regex engine and
no real decoder exist in this session, so these are propositions about the two
models, stated as such.

### Closed: CutAt (2026-11-13)

`cut_at.node` no longer says `spec: none (unstated)`. `ShIR_TextOps_Cut` proves
the two primitives (`find_first`, `rfind_last`: a returned index is a real
occurrence, `None` means no occurrence at any index, and the index is
leftmost/maximal), the four cut forms `${v%%lit*}`, `${v%lit*}`, `${v#*lit}`,
`${v##*lit}` as functions of those primitives with their no-match no-ops
(`cut_at_sound`), the split identity (a successful cut divides the text into
prefix, literal, remainder), and `affix_strip_fold_sound`: at a head literal
the star branch IS the `AffixStrip` node, and on a repeating literal `first`
must be carried (`cut_tail_first [a,b,a,b] [a,b] = [a,b]` while
`cut_tail_last` gives `[]`) — so the flag is load-bearing, not decorative.

Two of the node's own comments are now theorems, and one is a limitation. "Each
identity follows from glob semantics" is NOT proved: shortest-vs-longest match
of `lit*` is taken as "first / last occurrence of the literal", and the fold's
magic-free refusal is tracked as `is_magic_free` (no `*`, `?`, `[`, `\`)
rather than as a glob semantics. `is_magic_free` rejects `a*` and accepts `ab`
by `eval`. The fold lemma is a general statement about arbitrary `s` and `n`, not a
conjunction of `eval`'d constants and not conditional on the two primitives
coinciding: each of the four shapes (`#`, `##`, `%`, `%%`) is the primitive's
`take`/`drop` at its own occurrence, with the no-match arm inside the same
`case`. The plain branch is the `#` shape when the literal sits at the head AND
the `%` shape when it sits at the tail: `cut_head_last_at_trail` proves
`cut_head_last (r @ n) n = affix_strip_node (r @ n) n False` for `n ≠ []`, on
top of the two tail primitives `rfind_last_self` (a text that is its own needle
has its occurrence at 0) and `rfind_last_append_suf_end` (the last occurrence in
`r @ n` is at `length r`). The `n ≠ []` guard is load-bearing, not decoration:
with an empty literal the cut is `take 0 s = []` while AffixStrip leaves the
text alone, which is why the fold special-cases the empty body.
Where the two primitives do coincide, `cut_first_last_agree` says the cuts
agree; where they do not, the separate example `cut_star_first_is_not_last`
shows `first` is load-bearing, and `cut_at_sound` — the node's `spec:` — carries
all four forms with both a match arm (`take`/`drop` at the index) and a
no-match arm (the text unchanged). The empty literal is the case the fold special-cases, and not because both
primitives answer 0 — they do not: `find_first s [] = Some 0` while
`rfind_last s [] = Some (length s)`. `cut_at_empty_pattern` states the
consequence, that the four arms split (`[]` / `s` / `s` / `[]`), which is why
no single node describes the empty body.

### The longest match is proved, not assumed (2026-11-13)

`cut_at` and `path_name` used to carry a boundary note: the fragments' strips were the
SHORTEST match over `pseg`, the shells' `${v##lit*}` and `${p##*lit}` are the LONGEST, and
the theory said so rather than modelling it. That gap is closed by widening the model,
not by adding a primitive: the longest strip is the other extremum of the SAME match set.

- Prefix: `pre_ok ps t k` is "`ps` matches `take k t`"; `strip_pre_long` is the `Max` of
  those `k` (`strip_pre_long_some` / `_none`), with the removed bytes matching
  (`strip_pre_long_removed_matches`), the decomposition `take k t = drop … @ matched`
  (`strip_pre_long_suffix`), the length bound and the LONGEST law `strip_pre_long_longest`
  — every member of the set is below it.
- Suffix: the matched suffixes are indexed by where they START, so `suf_at ps t j` is
  "`ps` matches `drop j t`" and the longest match needs the `Least` start while the
  shortest needs the `Max` (`strip_suf_long` / `strip_suf_short`, each with `_some`,
  `_none`, its suffix law, removed-bytes match and extremum law).
- Closed forms: `occ_at p t j` (`j + length p ≤ length t` and `take (length p) (drop j t)
  = p`), `first_occ` (`Least`) and `last_occ` (`Max`). `pre_ok_star_lit_iff` and
  `suf_at_lit_star_iff` turn the match sets into occurrence sets, so
  `strip_pre_long_star_lit` is "drop after the LAST occurrence of the literal" and
  `strip_pre_lit_star` "drop after the first", with the trailing pair
  `strip_suf_long_lit_star` / `strip_suf_short_lit_star` and `strip_suf_long_star_lit`
  the same way; `star_lit_mono` and `strip_suf_long_star_lit` cover the `*lit` suffix.
- Non-vacuity: `long_strip_witness`, `last_occurrence_witness` (a single-byte text, where
  `last_occ` / `first_occ` are forced and proved — no `Max` over a concrete set is ever
  unfolded) and `trailing_whole_string_witness`.
- Refuted weaker models, by evaluation: `shortest_is_not_the_longest` (the shortest strip
  over the same bytes is not the longest — so the shortest law does not imply this one),
  `trailing_shortest_is_not_the_longest`, and
  `greedy_star_is_not_the_last_separator_strip` ("a star strips everything" disagrees
  wherever the text does not match, where the node is the identity).
- Boundary, exact: `shell_strip_is_not_gnu_basename`. `${p##*/}` on a path ending in a
  separator is the empty string (the star absorbs the separator), while GNU `basename`
  returns the last component; `strip_pre_long_star_lit_whole` proves the whole-string match that makes
  the strip empty. So `path_name` keeps promising GNU command semantics, and a `##`-based
  lowering has to promise the glob law instead — the two are proved different functions,
  and neither reading is smuggled in as the other.
- Still out of model, and checked so: classes, ranges, negation, extglob, brace
  alternation, quoting and locale whitespace (`fragment_is_three_constructors` and the
  one-byte tests). Both strips are total and agree on a miss (identity).

### The parameter shapes, the negative slices and `cut`'s ranges (2026-11-13)

The prose-only areas were: `${v:-w}`-style shapes, bash's negative slices, and
`FieldExtract`'s ranges / `--output-delimiter`. All three are now
`ShIR_TextOps_Param`, and the open-target list is empty.

**Presence, not "empty".** `presence = Unset | Present bytes` makes "unset" a
different value from "set to the empty string", and the colon shapes are
exactly the ones that test nullness while the plain shapes test presence.
`def_colon_empty_word` is the law the `default-empty-fold` transform argues
from — `${v:-}` with an empty word IS `${v}` — `def_colon_idempotent` is what
makes `${v:=w}` a fixed point once it has fired, and `colon_pair_on_value` /
`colon_pair_on_null` are the partition that says a `:-`/`:+` pair covers both
cases with no overlap. `colon_minus_is_not_plain` and
`plus_plain_is_not_plus_colon` REFUTE the conflation at a set-but-empty value,
which is the bug that would make a renderer skip a default. These laws belong
to the transforms (`default_empty_fold`, `copy_propagation`) rather than to a
node, because `${v:-w}` lowers to control flow and has no node of its own;
`param_witness` is their non-vacuity check at concrete bytes.

**Negative slices.** `start_of` / `stop_of` encode bash's clamping, and
`slice_nonneg` recovers `take len (drop off)` — the meaning `substr_extract_sound`
already proved — so the negative forms EXTEND that model. `slice_from_last_n`
is `${v: -n}`, `slice_negative_length` is `${v:0:-n}`,
`slice_from_neg_clamps` / `slice_neg_len_clamps` are the past-the-end clamps,
and `negative_offset_is_not_zero` / `negative_length_is_not_ignored` /
`negative_length_is_not_a_prefix` refute the three readings that treat a
negative argument as zero, as the whole string, or as a prefix length.

**`cut`'s fields.** `cut_keeps_empty_field` already said empty fields stay;
what a selector MEANS was prose. `select` filters the field INDICES in
increasing order (`select_subset`: only input fields, `select_length_le`,
`select_all_range`: `FRange 0 None` keeps everything), which is why
`order_is_input_not_argument` is a theorem — `-f3,1` prints field 1 first — and
`range_is_neither_first_nor_prefix` refutes reading a range as a prefix.
`select_not` is `--complement` and `complement_lengths` says the two arms add
up to exactly the field count. `-o` is `intercalate`: `splice_single` is the
one-field case (no delimiter at all) and `output_delimiter_is_not_appended`
refutes the trailing separator a naive join emits. `intercalate_split_on` is
the per-field byte identity `split.node` listed as missing — joining the
fields recovers the text — and `cut_keeps_trailing_empty_field` is the case
that tells a `cut` split from a whitespace split.

**Every theorem cited.** The presence laws and the slice laws are cited in
the node notes and here; everything the nodes claim is a `spec:` line the
harness resolves (`75 resolved, 0 unstated, 0 pending, 0 errors`). No theorem
in the new theory is left as decoration: the field and slice ones are node
specs, the presence ones are the transform obligations named above, and the
witnesses are named in this section.

### Closed: the field cursor (2026-11-13)

`field_strip.node`, `field_strip_end.node` and `field_grab.node` no longer say
`spec: none (unstated)`. `ShIR_TextOps_Field` (tenth theory) models the cursor
exactly as the C arms render it and proves the three nodes' obligations over
arbitrary byte strings, offsets and delimiters:

- `field_grab_at_strip` — `field_hit s off d = Some k` gives
  `drop off s = field_grab s off d @ d @ drop (field_strip s off d) s`. Both
  nodes are read at the same `off`, and the advance lands exactly where the
  delimiter that stopped the grab ends, so the pair composes: the next field is
  the grab at the offset the previous strip reported.
- `field_strip_no_move_on_miss` — `field_hit s off d = None` gives
  `field_strip s off d = off` (bash's `${s#*D}` is a no-op on a non-match).
- `field_strip_end_drains_on_miss` — the same miss gives
  `field_strip_end s off d = length s`, the dropped `s=""` fallback arm; and
  `field_grab_after_drain` says a grab from the drained offset reads `[]`, which
  is what makes dropping the guard sound.

Cursor arithmetic, all with `off <= length s`: `field_strip_le_length`,
`field_strip_end_le_length`, `field_strip_ge_off`,
`field_strip_gt_off_on_hit`, `field_strip_le_strip_end`,
`field_strip_stuck_iff_miss` (holds exactly on a miss — the case a converted
loop must not run on), `field_strip_progress` (the unconsumed tail strictly
shrinks, the loop measure) and `field_strip_end_agrees_on_hit` /
`field_strip_end_differs_on_miss` (the two advances agree exactly on a hit, so
neither is derivable from the other — that is why there are three nodes).

Position facts come from the `Cut` primitives rather than new inductions:
`field_hit_occ` (a hit is a real occurrence), `field_hit_min` (it is the
leftmost at or after the cursor) and `field_hit_none` (a miss is no occurrence
anywhere after it), plus `field_grab_is_tail_prefix` (the grab invents nothing),
`field_grab_at_end` (no more fields reads `""`) and `field_init_is_zero` (the
first grab is the head field of the whole text).

Two honest limits, both stated in the theory:

- The arms do not clamp the offset (`strstr(text + off, d)`), so
  `off <= length s` is a precondition of the transform's read law, not a
  property of the node; it appears as an explicit hypothesis on the arithmetic
  facts.
- An empty delimiter is NOT the empty-literal cut. The arms guard the search
  with a non-empty check, so an empty delimiter never matches —
  `field_grab_empty_delim_is_not_a_cut` records that
  `cut_head_first (drop off s) []` is `[]` while the node returns the tail.

### The pattern fragment, and what it does not cover (2026-11-13)

Every pattern-matching node used to carry the same open note: "the pattern is a literal,
not a glob". `ShIR_TextOps_Glob` makes that note checkable instead of prose.

**The fragment.** `datatype pseg = PLit bytes | PAny | PStar`, matched by
`pmatch :: pseg list => bytes => bool`, recursion on the PATTERN, a star splitting the
subject existentially. `PAny` is exactly one byte and `PStar` any run — no classes, no
ranges, no negation, no extglob, no braces, no quoting, and that omission is stated as a
theorem, not a caveat: `fragment_is_three_constructors`, `literal_test_cannot_be_a_class`,
`any_test_is_every_byte`, `star_test_is_every_string`. So the fragment's tests are "this
byte" or "every byte"; a class is not expressible in it.

**The laws.** The three constructor laws (`pmatch_lit_only`, `pmatch_any_only`,
`pmatch_star_only`), the concatenation and `lit*` / `*lit` / `lit*lit` / `lit*lit*`
decompositions, and `pmatch_bounded` (a match never looks past a bound computed from the
pattern and the matched prefix — so matching cannot read past the end).

**The strips.** `${s#p}` and `${s%p}` are modelled as the SHORTEST-match strips
`strip_pre` / `strip_suf`, defined by `Least` over `pre_ok` / `suf_ok`, and each gets the
full bundle: removed bytes are a match, the result is a suffix/prefix of the input, a
shorter result is not possible (`strip_pre_shortest`, `strip_suf_shortest`), the length is
bounded, and the miss arm is the identity (`strip_pre_none`, `strip_suf_none`). The
literal forms the nodes actually emit are then equalities rather than readings:
`strip_pre [PLit p, PStar] t = affix_strip_node t p True` and
`strip_suf [PStar, PLit p] t = affix_strip_node t p False`.

**At the nodes.** Three new bundles, each stated over the node model already proved in
`ShIR_TextOps_Strings`: `glob_affix_sound` (`has_affix t p pre` = the `p*` / `*p` match),
`glob_strip_sound` (`affix_strip_node` = the shortest strip), `glob_contains_sound`
(`contains_anywhere t p` = `*p*`, both directions, via the offset-to-split bridge
`contains_drop_split`). `AffixStrip` now cites all four of its laws, `StringAffix` and
`StringContains` two each; the other pattern-carrying nodes (`CutAt`, `FieldStrip`,
`FieldStripEnd`, `FieldGrab`, `PathName`, `CutsetTrim`) carry a precise boundary line —
what their glob spelling would need and which part of it this fragment does not supply.

**Refuted, not assumed away.** `whole_match_is_not_the_node` (match the pattern against the
whole text), `greedy_star_is_not_the_node` (`#*` as "drop everything"),
`optional_star_is_not_the_node` (a star that can only match the empty string),
`any_is_not_a_star` (`PAny` read as a star), `miss_is_not_the_node` (an empty string on a
miss instead of the identity) — each at concrete bytes.

**What is deliberately still open.** The LONGEST-match forms (`${s##p}`, `${s%%p}`,
`${p##*/}`) are not modelled: `strip_pre` is the shortest-match strip by construction, and
`greedy_star_is_not_the_node` records that the two cannot be equated. `CutAt`'s
last-occurrence arms therefore rest on the `rfind_last` primitive laws in
`ShIR_TextOps_Cut`, and `PathName` on GNU basename/dirname semantics, not on a glob
theorem. A longest-match strip over the same fragment is the natural next theorem.

## Box-health note (why the proofs look odd in places)

Narrowing the failure took a while; the reproducible rule is:

**a lemma whose conclusion rewrites a non-variable `a # (x @ y)`, while a
hypothesis `a = 10` is in scope, does not close** — `simp`, `rule refl`,
`rule append_Cons` and `metis` all fail. The same lemma without the
hypothesis closes immediately, and with the hypothesis it does not even
typecheck as a standalone statement (`Clash of types "nat" and "_ list"`).
`simp+` on one such step ran for 233 s before being killed. This is the
one step left in `rev_drop_last_nl_prefix`.

What works, and is used throughout:

- state the helper as an equation in the induction variables and close it
  by an explicit `cases` on the list, never by `simp` on a cons/append shape;
- prove the congruence you need once (see `arg_cong_nl`) rather than
  rewriting under the function inside each induction step;
- fetch an induction hypothesis with `by assumption` (or `Cons(1)` plus
  `..`) — `using Cons(1) by simp` frequently fails here;
- never state a CONJUNCTION over a recursive function's output and induct on
  both halves at once: `∀w ∈ set (field_scan …). w ≠ [] ∧ ws-free w` ran
  >240 s without finishing (with `simp_all`, `auto` and the `fun` induction
  rule alike), while the two halves as separate inductions close in ~6 s
  (`field_scan_no_empty` + `field_scan_ws_free`, recombined in
  `field_scan_fields_clean`). Carry a named predicate (`ws_free`) instead of
  an inline `∀`, and pass the *unfolded* hypothesis to `simp`, not both the
  hypothesis and its definition at once — `simp add: h ws_free_def` rewrites
  the goal past the point where `h` can match, which reads as a 60 s hang.

One parser trap, not a prover one: do not name a parameter `done`.
`proof (induction cs arbitrary: cur done)` is an *outer syntax* error
("keyword `)` expected, but end-of-input") because `done` terminates the
method argument; the failure points at the following `case`, which is
misleading. The accumulator here is called `acc`.

`rev_drop_last_nl_idem` was blocked for hours until those three rules were
applied; it now goes through with no `simp` on a cons/append shape at all.
This is a tooling defect, not a modelling one: worth reporting upstream
with the `a = 10` repro, and worth remembering before blaming a definition.

## Where this should go next (not done here)

The natural next slices, in order of payoff per line of proof:

1. ~~**`Split`/`ArrayLen`/`FieldExtract`**~~ — done in `ShIR_TextOps_Compose`
   (2026-11-11). `wc -w`'s as-built lowering is `ArrayLen(Split(...))`, and
   `array_len_split_is_word_count` makes it a corollary of the word-count
   obligation. What is left of this slice is the `-fN-M` range and the
   output-delimiter splicing noted under open targets.
2. ~~**`StringTrim`/`StringAffix`/`AffixStrip`**~~ — done in
   `ShIR_TextOps_Strings` (2026-11-12). The nodes, their algebra, the six
   measured trim classes and the divergences are proved there; what is left
   of this slice is the design decision recorded under the closed target,
   not an obligation.
3. **`CaseTransform`/`CharTranslate`** — total functions on bytes given a
   mapping table; the interesting part is the `tr` SET semantics, which is
   the one place a shell's own definition (ranges, `[a-z]` vs locale) has to
   be written down before it can be implemented consistently.
4. **`IrStmt` control flow** — `Block`/`If`/`While`/`Assign` with a variable
   store. This is where a formal reading stops being a per-node lemma and
   starts being a semantics: `Subshell` copy semantics, `Pipeline` capture
   (the transform that must NOT fire inside `$( )`), and the `x=$(...)`
   strip-trailing-newlines rule are all stateful and currently specified
   only by tests. It needs an effect model (store + stdout + exit code) —
   weeks, not hours, and only worth starting once the leaf nodes above are
   settled.

The transform marketplace (`PLAN.md` §11) is the consumer: every
analysis-only transform already argues its soundness in prose, and
`core-requests/transforms/done/div-mod-pow2.rs/proof/` is the existing
precedent for carrying an Isabelle session next to a request. This directory
generalises that from "one arithmetic invariant" to "the meaning of a node",
which is the thing the node contract actually promises.
