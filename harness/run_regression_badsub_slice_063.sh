#!/bin/bash
# Entry point for the bad sliced `!` regression control.
#
# This runs the emitted-program refusal test for the simplest bad shape from
# sh2perl/examples/063_04_complex_parameter_expansion.sh line 6:
#   echo "${!prefix*[@]:0:3}"
#
# Run it as:
#   bash sh2perl/harness/run_regression_badsub_slice_063.sh

set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
bash "$ROOT/harness/regression_badsub_slice_063_test.sh"
