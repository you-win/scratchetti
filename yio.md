# Scratchetti tasks

> Run, test and check Scratchetti, the Luau scratchpad whose scripts extend its own interface

Scratchetti builds against the Wingine engine at ../wingine, which has to be checked out beside
this repository. Commands run in this repository's folder, wherever yio is started from.

## run [FOLDER]

> Open Scratchetti on a scratchpad folder; --fresh for a new one with the examples

Without a FOLDER, it opens $SCRATCHETTI_HOME, or ~/Scratchetti. A folder that doesn't exist yet
is made and seeded with the example scripts. A relative FOLDER is relative to this repository.

    yio run                   # your own scratchpad
    yio run --fresh           # a new scratchpad in target/scratchpad
    yio run --release ~/notes

**FLAGS**
- RELEASE
  - flags: `-r --release`
  - type: boolean
  - description: Build with optimizations
- FRESH
  - flags: `-f --fresh`
  - type: boolean
  - description: Start over in target/scratchpad, deleting what's there, with only the examples

```bash
set -e
build=()
if [ "$RELEASE" = true ]; then
  build+=(--release)
fi
if [ "$FRESH" = true ]; then
  if [ -n "$FOLDER" ]; then
    echo "yio run: give a FOLDER or --fresh, not both" >&2
    exit 2
  fi
  FOLDER=target/scratchpad
  rm -rf "$FOLDER"
fi
if [ -n "$FOLDER" ]; then
  cargo run "${build[@]}" -- "$FOLDER"
else
  cargo run "${build[@]}"
fi
```

## build

> Build Scratchetti

**FLAGS**
- RELEASE
  - flags: `-r --release`
  - type: boolean
  - description: Build with optimizations

```bash
if [ "$RELEASE" = true ]; then
  cargo build --release
else
  cargo build
fi
```

## test [...NAMES]

> Run the tests, or those whose names contain one of NAMES; --suite unit, app or types

The suites are the unit tests in src/, the headless tests of the whole app in tests/app.rs, which
need a wgpu adapter, and the luau-lsp type check in tests/types.rs. That last one is skipped
without luau-lsp, and this says so first.

    yio test
    yio test --suite app prompt scene

**FLAGS**
- SUITE
  - flags: `-s --suite`
  - description: Only the unit, app or types tests

```bash
set -e
case "$SUITE" in
  "") only=() ;;
  unit) only=(--lib) ;;
  app) only=(--test app) ;;
  types) only=(--test types) ;;
  *)
    echo "yio test: there's no suite \"$SUITE\": use unit, app or types" >&2
    exit 2
    ;;
esac
case "$SUITE" in
  "" | types)
    if ! command -v "${WINGINE_LUAU_LSP:-luau-lsp}" >/dev/null; then
      echo "note: luau-lsp isn't on PATH, so the type check will be skipped" >&2
    fi
    ;;
esac
cargo test "${only[@]}" -- "${NAMES[@]}"
```

## types

> Type-check the example scripts and the extension API's types with luau-lsp

Fails if luau-lsp isn't installed, where `yio test` would skip the check. It uses
$WINGINE_LUAU_LSP if that's set, or luau-lsp on PATH. Releases are at
https://github.com/JohnnyMorganz/luau-lsp/releases.

```bash
set -e
program="${WINGINE_LUAU_LSP:-luau-lsp}"
if ! command -v "$program" >/dev/null; then
  echo "yio types: $program isn't installed" >&2
  exit 1
fi
cargo test --test types
```

## lint

> Run clippy on everything, failing on any warning

```bash
cargo clippy --all-targets -- -D warnings
```

## fmt

> Format the code; --check to only check it

**FLAGS**
- CHECK
  - flags: `-c --check`
  - type: boolean
  - description: Fail if anything isn't formatted, changing nothing

```bash
if [ "$CHECK" = true ]; then
  cargo fmt --check
else
  cargo fmt
fi
```

## check

> Everything to run before finishing a change: formatting, clippy and the tests

Checks formatting without changing anything, so run `yio fmt` first if it fails there.

```bash
set -e
if ! command -v "${WINGINE_LUAU_LSP:-luau-lsp}" >/dev/null; then
  echo "note: luau-lsp isn't on PATH, so the type check will be skipped" >&2
fi
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
