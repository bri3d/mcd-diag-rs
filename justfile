# mqb-diag-rs — build recipes
#
# On Windows, just invokes PowerShell instead of sh so that MSVC link.exe
# takes precedence over any GNU tools on PATH (avoids Git Bash linker conflict).
set windows-shell := ["powershell.exe", "-NoLogo", "-Command"]

x64 := "x86_64-pc-windows-msvc"
x86 := "i686-pc-windows-msvc"

# List available recipes
default:
    @just --list

# Install the tracked git hooks (one-off, per clone).  Points core.hooksPath at
# .githooks/, whose pre-commit runs `cargo fmt --all --check` — the same gate
# CI's lint job applies.  Bypass a single commit with `git commit --no-verify`.
install-hooks:
    git config core.hooksPath .githooks

# Reformat the whole workspace
fmt:
    cargo fmt --all

# Verify formatting without changing anything (what CI enforces)
fmt-check:
    cargo fmt --all --check

# Lint the workspace, warnings denied (what CI enforces).  All targets and all
# features, so the j2534 GUI paths and mcd-db's `tools` binaries are covered.
clippy:
    cargo clippy --workspace --all-targets --all-features --target {{x64}} -- -D warnings

# Everything CI checks, locally
lint: fmt-check clippy

# Compile-check the workspace
check:
    cargo check --workspace --target {{x64}}

# Run tests (x64 only — tests are hardware-free)
test:
    cargo test --workspace --target {{x64}}

# Run the diagnostics GUI in debug mode
run:
    cargo run --package mcd-diag-gui --features mcd-diag-gui/j2534 --target {{x64}}

# Run the MCD data packager GUI in debug mode
run-packager:
    cargo run --package mcd-pack-gui --target {{x64}}

# Build the MCD data packager GUI (64-bit release)
build-packager:
    cargo build --release --package mcd-pack-gui --target {{x64}}

# Build 64-bit release binary
build-x64:
    cargo build --release --package mcd-diag-gui --features mcd-diag-gui/j2534 --target {{x64}}

# Build 32-bit release binary
# First-time setup: rustup target add i686-pc-windows-msvc
build-x86:
    cargo build --release --package mcd-diag-gui --features mcd-diag-gui/j2534 --target {{x86}}

# Build both architectures
build: build-x64 build-x86

# Build both and stage to dist/
dist: build build-packager
    New-Item -ItemType Directory -Force -Path dist | Out-Null
    Copy-Item target/{{x64}}/release/mcd-diag-gui.exe dist/mcd-diag-gui-x64.exe -Force
    Copy-Item target/{{x86}}/release/mcd-diag-gui.exe dist/mcd-diag-gui-x86.exe -Force
    Copy-Item target/{{x64}}/release/mcd-pack-gui.exe dist/mcd-pack-gui-x64.exe -Force
    @Write-Host "dist/ is ready: mcd-diag-gui-{x64,x86}.exe, mcd-pack-gui-x64.exe"

# Package the GUI's runtime data set in one shot.  `input` is the raw MCD
# project root (the folder holding the AU37X / VW38X / ... pool directories);
# `translations` is the optional TRANSLATEDTEXT.csv for DTC long names — omit
# it and DTC descriptions fall back to their raw text.  The ZIP is staged in
# dist/ next to the GUI .exe, where the GUI auto-loads it (no Browse step).
#
# `input` is the FULL raw tree — ../MCD-Projects/VWMCD, the newer curated set
# the shipped dist/ ZIPs are built from (89 platforms with diagnosable base
# variants). ../VWMCD is an older 2023 snapshot with fewer ECU variants per BV;
# ../Input is a four-platform subset kept for quick iteration. Packing from
# either of the latter two silently overwrites the full data set in dist/.
#
#   just package-data ../MCD-Projects/VWMCD ../Input/TRANSLATEDTEXT.csv  # the real thing
#   just package-data ../Input                                           # quick subset
#
# `mcd-extract` writes a fresh JSON tree into a clean staging dir (wiped
# first, so a stale prior run cannot leak in — never reuse an existing
# MCD_Data_Output/).  `pack-data` then packs that one tree twice:
#   dist/MCD_Data_Output.zip       — compact postcard form (GUI auto-loads)
#   dist/MCD_Data_Output_json.zip  — readable verbatim JSON
# Both are valid runtime archives; the GUI reads either by extension dispatch.
package-data input translations="":
    New-Item -ItemType Directory -Force -Path dist | Out-Null
    if (Test-Path target/mcd-data-staging) { Remove-Item -Recurse -Force target/mcd-data-staging }
    cargo run --release --target {{x64}} --bin mcd-extract -- extract "{{input}}" --out target/mcd-data-staging {{ if translations != "" { '--translations "' + translations + '"' } else { "" } }}
    cargo run --release --package mcd-db --features tools --bin pack-data --target {{x64}} -- --mcd-root target/mcd-data-staging --out dist/MCD_Data_Output.zip --format postcard
    cargo run --release --package mcd-db --features tools --bin pack-data --target {{x64}} -- --mcd-root target/mcd-data-staging --out dist/MCD_Data_Output_json.zip --format json
    Remove-Item -Recurse -Force target/mcd-data-staging
    @Write-Host "dist/MCD_Data_Output.zip (postcard) + dist/MCD_Data_Output_json.zip (JSON) are ready"

# Pack an already-extracted loose MCD JSON tree into a ZIP.  `format` is
# `postcard` (compact binary, default) or `json` (verbatim readable JSON).
# `package-data` is the usual one-shot entry point that extracts first.
pack-data mcd_root="target/mcd-data-staging" out="dist/MCD_Data_Output.zip" format="postcard":
    cargo run --release --package mcd-db --features tools --bin pack-data --target {{x64}} -- --mcd-root {{mcd_root}} --out {{out}} --format {{format}}

# Generate an interactive offline fixture (.can) for one base variant from a
# real MCD data set.  Output lands in dist/Fixtures/ (git-ignored — fixtures are
# never committed).  `mcd_root` is a loose MCD_Data_Output dir or a packed .zip.
#
#   just gen-fixtures dist/MCD_Data_Output.zip VW37X BV_EnginContrModul1UDS
gen-fixtures mcd_root="dist/MCD_Data_Output.zip" platform="VW37X" bv="BV_EnginContrModul1UDS":
    New-Item -ItemType Directory -Force -Path dist/Fixtures | Out-Null
    cargo run --release --package mcd-db --features tools --bin gen-fixture --target {{x64}} -- --mcd-root {{mcd_root}} --platform {{platform}} --bv {{bv}} --out dist/Fixtures/{{platform}}_{{bv}}.can
