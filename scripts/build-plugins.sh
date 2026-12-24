#!/usr/bin/env bash
# Build plugins to Wasm, validate them with the app's own checks and install
# only plugin.toml and plugin.wasm.
#
#   scripts/build-plugins.sh [--out DIR] [NAME...]
#
# DIR defaults to $SLOPSSH_PLUGIN_DIR, else the plugins folder of the app's
# configuration directory. NAME is a directory under crates/slopssh-plugins.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
sources="${SLOPSSH_PLUGIN_SOURCES:-$repo/crates/slopssh-plugins}"
out="${SLOPSSH_PLUGIN_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/slopssh/plugins}"
target=wasm32-unknown-unknown
names=()

while (($#)); do
    case "$1" in
        --out)
            [[ $# -ge 2 && -n $2 ]] || { echo "--out needs a directory" >&2; exit 2; }
            out=$2
            shift 2
            ;;
        -h | --help)
            sed -n '2,9s/^# \{0,1\}//p' "${BASH_SOURCE[0]}"
            exit 0
            ;;
        -*)
            echo "unknown option $1" >&2
            exit 2
            ;;
        *)
            names+=("$1")
            shift
            ;;
    esac
done

if ((${#names[@]} == 0)); then
    for manifest in "$sources"/*/plugin.toml; do
        [[ -f $manifest ]] && names+=("$(basename "$(dirname "$manifest")")")
    done
fi
((${#names[@]})) || { echo "no plugins found in $sources" >&2; exit 1; }

staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT

# Build and validate everything before installing anything.
for name in "${names[@]}"; do
    source="$sources/$name"
    [[ $name != */* && -f $source/plugin.toml && -f $source/Cargo.toml ]] ||
        { echo "$name is not a plugin directory" >&2; exit 1; }
    echo "Building plugin: $name"
    CARGO_TARGET_DIR="$staging/target/$name" cargo build \
        --manifest-path "$source/Cargo.toml" --release --target "$target"
    modules=("$staging/target/$name/$target/release/"*.wasm)
    [[ ${#modules[@]} -eq 1 && -f ${modules[0]} ]] ||
        { echo "$name: expected exactly one .wasm artifact" >&2; exit 1; }
    mkdir -p "$staging/ready/$name"
    cp "$source/plugin.toml" "$staging/ready/$name/plugin.toml"
    cp "${modules[0]}" "$staging/ready/$name/plugin.wasm"
    cargo run --quiet --locked --manifest-path "$repo/Cargo.toml" -p slopssh-core \
        --features plugins --example validate-plugin -- "$staging/ready/$name"
done

for name in "${names[@]}"; do
    mkdir -p "$out/$name"
    cp "$staging/ready/$name/plugin.toml" "$staging/ready/$name/plugin.wasm" "$out/$name/"
    echo "Installed $out/$name"
done
