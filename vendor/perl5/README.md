# Vendored PPI runtime files

This directory is a minimal pure-Perl runtime copy of the Perl modules that
`purify.pl` loads when the system Perl does not have `PPI` installed (CI installs
Ubuntu's `libppi-perl` and `libperl-critic-perl` directly).

Included modules:

- `PPI` 1.284 (`PPI.pm`, `PPI/`)
- `YAML::PP` 0.39.0 (`YAML/`, required by `PPI::Document`)
- `Params::Util` 1.102 (`Params/`, loaded in pure-Perl mode with
  `PERL_PARAMS_UTIL_PP=1`)
- `Safe::Isa` 1.000010 (`Safe/`)

The system `Clone` module is also required by PPI; it is already installed here
and is pulled in by `libppi-perl` in CI.

Licenses and copyright notices are in `licenses/`. Do not edit the vendored
module sources; replace them from the matching distribution if an update is
needed.
