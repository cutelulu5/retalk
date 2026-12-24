#!/usr/bin/env bash
set -euo pipefail
umask 022

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
: "${version:?missing workspace version}"
version="${version}-1"
host=$(dpkg --print-architecture)
arch=${1:-$host}
if (( $# > 1 )) || [[ "$arch" != "$host" && "$arch" != arm64 && "$arch" != amd64 ]]; then
    echo "Usage: $0 [arm64|amd64]" >&2
    exit 2
fi
deb="retalk_${version}_${arch}.deb"

case "$arch" in
    arm64) target=aarch64-unknown-linux-gnu; tools=aarch64-linux-gnu; machine=AArch64 ;;
    amd64) target=x86_64-unknown-linux-gnu; tools=x86_64-linux-gnu; machine='Advanced Micro Devices X86-64' ;;
    *)     target=; machine= ;;
esac

build_dir=${CARGO_TARGET_DIR:-target}
args=()
strip_tool=strip
if [[ -n "$target" && $# -gt 0 ]]; then
    args+=(--target "$target")
    build_dir="$build_dir/$target"
fi
if [[ "$arch" != "$host" ]]; then
    key="CARGO_TARGET_${target^^}_LINKER"
    key=${key//-/_}
    export "$key=${!key:-$tools-gcc}"
    strip_tool="$tools-strip"
fi
# Keep personal build paths out of binaries destined for public releases.
if [[ -z "${RUSTFLAGS:-}" && -z "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
    export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo"$'\x1f'"--remap-path-prefix=$PWD=retalk"
fi
cargo build --release -p retalk-app --offline --locked "${args[@]}"

# Stage only installed files, leaving Cargo's release binary unmodified.
mkdir -p target dist
stage=$(mktemp -d target/retalk-deb.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
pkg="$stage/retalk"
binary="$pkg/usr/bin/retalk"
install -Dm755 "$build_dir/release/retalk-app" "$binary"
if [[ -n "$machine" ]]; then
    actual=$(LC_ALL=C readelf -h "$binary" | sed -n 's/^ *Machine: *//p')
    if [[ "$actual" != "$machine" ]]; then
        echo "Expected $machine for $arch, got $actual" >&2
        exit 1
    fi
fi
if command -v "$strip_tool" >/dev/null; then
    "$strip_tool" --strip-unneeded "$binary"
fi
glibc=$(LC_ALL=C readelf -W --version-info "$binary" |
    sed -nE 's/.*Name: GLIBC_([0-9.]+).*/\1/p' | sort -V | tail -1)
: "${glibc:?no versioned glibc symbols found in package binary}"

install -Dm644 packaging/linux/retalk.desktop "$pkg/usr/share/applications/retalk.desktop"
install -Dm644 assets/icons/retalk.svg "$pkg/usr/share/icons/hicolor/scalable/apps/retalk.svg"

mkdir -p "$pkg/DEBIAN"
installed_size=$(du -sk "$pkg/usr" | cut -f1)
cat > "$pkg/DEBIAN/control" <<CONTROL
Package: retalk
Version: $version
Architecture: $arch
Section: utils
Priority: optional
Maintainer: ReTalk Maintainers <${DEBEMAIL:-retalk@localhost}>
Homepage: https://github.com/cutelulu5/retalk
Installed-Size: $installed_size
Depends: libc6 (>= $glibc), libgcc-s1 | libgcc1, libgl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon-x11-0
Recommends: at-spi2-core, tesseract-ocr, tesseract-ocr-chi-sim, tesseract-ocr-eng, libsecret-tools, fonts-noto-cjk
Description: Desktop assistant for drafting and polishing chat replies
 ReTalk uses local OCR and an OpenAI-compatible model service to suggest
 replies or revise drafts. Review the result before inserting it with Tab.
CONTROL

# Older dpkg releases on compatible X11 desktops cannot unpack zstd archives.
dpkg-deb -Zxz --build --root-owner-group "$pkg" "dist/$deb"
(
    cd dist
    sha256sum "$deb" > "$deb.sha256"
)
printf 'Generated dist/%s and dist/%s.sha256\n' "$deb" "$deb"
