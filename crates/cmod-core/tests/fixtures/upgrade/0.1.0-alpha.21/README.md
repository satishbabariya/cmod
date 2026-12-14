Written by cmod 0.1.0-alpha.21, unedited: `cmod init --name upgraded`, then
`cmod add github.com/cmod-ecosystem/json --branch cmod-support`,
`cmod add github.com/cmod-ecosystem/fmt --branch cmod-support` and
`cmod resolve`. `tests/upgrade.rs` checks that every later cmod loads both
files and writes the lockfile back byte for byte (ADR 0010, B2).
