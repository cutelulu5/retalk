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
# Stage only installed files, leaving Cargo's release binary unmodified.
mkdir -p target dist
stage=$(mktemp -d target/retalk-deb.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
pkg="$stage/retalk"
ort=

# The upstream Linux CPU .so supports older glibc versions than the Rust
# crate's static archive. The path is optional for local, static builds.
if [[ -n "${RETALK_ORT_LINUX_ARCHIVE:-}" ]]; then
    case "$arch" in
        amd64) runtime=x64; sha=43725474ba5663642e17684717946693850e2005efbd724ac72da278fead25e6 ;;
        arm64) runtime=aarch64; sha=6715b3d19965a2a6981e78ed4ba24f17a8c30d2d26420dbed10aac7ceca0085e ;;
        *) echo "Unsupported CPU runtime for $arch" >&2; exit 2 ;;
    esac
    printf '%s  %s\n' "$sha" "$RETALK_ORT_LINUX_ARCHIVE" | sha256sum --check -
    ort="onnxruntime-linux-$runtime-1.24.2"
    tar -xzf "$RETALK_ORT_LINUX_ARCHIVE" -C "$stage" \
        "$ort/lib/libonnxruntime.so.1.24.2" "$ort/ThirdPartyNotices.txt" "$ort/LICENSE"
    export ORT_LIB_PATH="$PWD/$stage/$ort/lib" ORT_PREFER_DYNAMIC_LINK=1
    ln -s libonnxruntime.so.1.24.2 "$ORT_LIB_PATH/libonnxruntime.so"
    install -Dm644 "$ORT_LIB_PATH/libonnxruntime.so.1.24.2" "$pkg/usr/lib/retalk/libonnxruntime.so.1"
    if [[ -n "${RUSTFLAGS:-}" && -z "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
        export CARGO_ENCODED_RUSTFLAGS=${RUSTFLAGS// /$'\x1f'}
    fi
    export CARGO_ENCODED_RUSTFLAGS+=$'\x1f''-Clink-arg=-Wl,-rpath,$ORIGIN/../lib/retalk'
fi
cargo build --release -p retalk-app --offline --locked "${args[@]}"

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
elf_files=("$binary")
if [[ -n "$ort" ]]; then
    dynamic=$(LC_ALL=C readelf -d "$binary")
    if [[ "$dynamic" != *'[libonnxruntime.so.1]'* || "$dynamic" != *'[$ORIGIN/../lib/retalk]'* ]]; then
        echo "The installed program must load its bundled ONNX Runtime" >&2
        exit 1
    fi
    elf_files+=("$pkg/usr/lib/retalk/libonnxruntime.so.1")
fi
glibc=$(LC_ALL=C readelf -W --version-info "${elf_files[@]}" |
    sed -nE 's/.*Name: GLIBC_([0-9.]+).*/\1/p' | sort -V | tail -1)
: "${glibc:?no versioned glibc symbols found in package binary}"

# The bundled and statically linked OCR runtimes import different C++ symbols.
# Resolve both GLIBCXX and CXXABI with Debian's package metadata. Cross SDKs
# often have only a sysroot, so fall back to the native table for shared symbols.
LC_ALL=C readelf -W --dyn-syms "${elf_files[@]}" |
    awk '$7 == "UND" && $8 ~ /@(GLIBCXX|CXXABI)_/ { print $8 }' |
    sort -u > "$stage/cxx-imports"
cxx_dep=
if [[ -s "$stage/cxx-imports" ]]; then
    if ! dpkg-query --control-show "libstdc++6:$arch" symbols > "$stage/symbols" 2>/dev/null; then
        dpkg-query --control-show "libstdc++6:$host" symbols > "$stage/symbols"
    fi
    stdcpp=$(awk '
        NR == FNR { required[$1] = 1; next }
        $1 in required { print $2; delete required[$1] }
        END {
            for (s in required) {
                print "Unresolved libstdc++6 dependency: " s > "/dev/stderr"
                exit 1
            }
        }
    ' "$stage/cxx-imports" "$stage/symbols" | sort -V | tail -1)
    cxx_dep=", libstdc++6 (>= ${stdcpp:?missing libstdc++6 version})"
fi

install -Dm644 packaging/linux/retalk.desktop "$pkg/usr/share/applications/retalk.desktop"
install -Dm644 assets/icons/retalk.svg "$pkg/usr/share/icons/hicolor/scalable/apps/retalk.svg"

install -Dm644 -t "$pkg/usr/share/doc/retalk/ocr" \
    assets/ppocrv6-small/{README.md,LICENSE-*,ThirdPartyNotices.txt}

if [[ -n "${ort:-}" ]]; then
    install -m644 "$stage/$ort/ThirdPartyNotices.txt" "$pkg/usr/share/doc/retalk/ocr/"
    install -m644 "$stage/$ort/LICENSE" "$pkg/usr/share/doc/retalk/ocr/LICENSE-ONNXRUNTIME"
fi
if [[ -n "${RETALK_OCR_MODELS_DIR:-}" ]]; then
    dest="$pkg/usr/share/retalk/ocr-models/ppocrv6-small"
    install -Dm644 -t "$dest" "$RETALK_OCR_MODELS_DIR"/{det.onnx,rec.onnx,keys.txt}
    checksums=$(sed -nE '/^[a-f0-9]{64}  (det\.onnx|rec\.onnx|keys\.txt)$/p' assets/ppocrv6-small/README.md)
    if [[ "$(cut -c67- <<< "$checksums" | LC_ALL=C sort)" != $'det.onnx\nkeys.txt\nrec.onnx' ]]; then
        echo "Missing OCR checksums" >&2
        exit 1
    fi
    (cd "$dest" && sha256sum --check --strict - <<< "$checksums")
fi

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
Depends: libc6 (>= $glibc), libgcc-s1 | libgcc1$cxx_dep, libgl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon-x11-0
Recommends: at-spi2-core, libsecret-tools, fonts-noto-cjk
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
