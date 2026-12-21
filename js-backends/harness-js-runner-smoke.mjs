// Smoke harness against js-runner.mjs using the JS backends slice/`!`
// transposition.
//
// This builds a tiny transpiled-style program that calls the same sh2.*
// paths the runtime exposes, then runs it under js-runner so the wiring
// path is exercised: js-runner.mjs default --ns loads the injected
// sh2-namespace.mjs from sh2perl/js-backends/.
//
// The program uses only the slice/`! forms in scope:
//   (a) slice/`!`  — sh2.param("slice", "!ref", "0", "2")
//   (b) ${!ref}    — sh2.getVar("ref")
//   (c) ${!a[@]}   — sh2.param("slice", "!a")
//   (d) ${!p*}/${!p@} — sh2.param("slice", "!p*") / sh2.param("slice", "!p@")
