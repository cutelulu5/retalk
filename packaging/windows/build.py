"""Build a self-contained x64 OCR payload, portable ZIP and per-user NSIS installer."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import urllib.request
import zipfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
ASSETS = ROOT / "assets/ppocrv6-small"
DIST = ROOT / "dist"
ORT = "onnxruntime-win-x64-1.24.2"
ORT_HASH = "8e3e9c826375352e29cb2614fe44f3d7a4b0ff7b8028ad7a456af9d949a7e8b0"
ORT_URL = f"https://github.com/microsoft/onnxruntime/releases/download/v1.24.2/{ORT}.zip"
MODELS = Path("ocr-models/ppocrv6-small")
WINDOWS = os.name == "nt"
GNU = "x86_64-pc-windows-gnu"
MSVC = "x86_64-pc-windows-msvc"


def sha(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def check_pe(path: Path) -> None:
    with path.open("rb") as file:
        file.seek(60)
        file.seek(struct.unpack("<I", file.read(4))[0])
        if file.read(6) != b"PE\0\0\x64\x86":
            raise SystemExit(f"Expected a Windows x64 executable or DLL: {path}")


def runtime(archive: Path | None, offline: bool, stage: Path) -> None:
    if not archive:
        archive = ROOT / "target" / f"{ORT}.zip"
        if not archive.exists() and not offline:
            with tempfile.NamedTemporaryFile(dir=archive.parent, delete=False) as download:
                part = Path(download.name)
                try:
                    with urllib.request.urlopen(ORT_URL, timeout=180) as response:
                        shutil.copyfileobj(response, download)
                    download.close()
                    if sha(part) != ORT_HASH:
                        raise SystemExit("ONNX Runtime download did not match the pinned digest")
                    part.replace(archive)
                finally:
                    download.close()
                    part.unlink(missing_ok=True)
    if not archive.is_file() or sha(archive) != ORT_HASH:
        raise SystemExit(f"Missing or invalid {ORT}.zip, expected SHA-256 {ORT_HASH}")
    notices = stage / "licenses"
    notices.mkdir()
    for name in ("README.md", "LICENSE-APACHE", "LICENSE-ORT"):
        shutil.copyfile(ASSETS / name, notices / name)
    with zipfile.ZipFile(archive) as release:
        for name in ("onnxruntime.dll", "onnxruntime_providers_shared.dll"):
            (stage / name).write_bytes(release.read(f"{ORT}/lib/{name}"))
            check_pe(stage / name)
        (notices / "LICENSE-ONNXRUNTIME").write_bytes(release.read(f"{ORT}/LICENSE"))
        (notices / "ThirdPartyNotices.txt").write_bytes(release.read(f"{ORT}/ThirdPartyNotices.txt"))


def models(path: Path | None, offline: bool, stage: Path) -> None:
    root = ASSETS / "README.md"
    pins = {name: digest for digest, name in re.findall(
        r"^([0-9a-f]{64})  ([a-z.]+)$", root.read_text(encoding="utf-8"), re.MULTILINE)}
    if set(pins) != {"det.onnx", "rec.onnx", "keys.txt"}:
        raise SystemExit("Missing OCR checksums")
    if not path:
        data = os.environ.get("LOCALAPPDATA" if WINDOWS else "XDG_DATA_HOME")
        path = (Path(data) if data else Path.home() / ".local/share") / MODELS
        if not offline and not all((path / file).is_file() for file in pins):
            if WINDOWS:
                # Let the application download pinned weights and derive keys.txt.
                subprocess.run([stage / "ReTalk.exe", "--check"],
                               env=dict(os.environ, APPDATA=str(stage.parent / "config")), check=True)
            else:
                subprocess.run(["cargo", "run", "--locked", "--release", "-p", "retalk-core",
                                "--example", "ocr_probe"], cwd=ROOT, check=True)
    (stage / MODELS).mkdir(parents=True)
    for name, digest in pins.items():
        src = path / name
        if not src.is_file() or src.is_symlink():
            raise SystemExit(f"Missing model file {src}, use --models-dir")
        dst = stage / MODELS / name
        shutil.copyfile(src, dst)
        if sha(dst) != digest:
            raise SystemExit(f"Invalid model {name}, expected SHA-256 {digest}")


def cargo_env() -> dict[str, str]:
    env = dict(os.environ, RETALK_REQUIRE_RESOURCES="1")
    if not env.get("RUSTFLAGS") and not env.get("CARGO_ENCODED_RUSTFLAGS"):
        cargo_home = Path(env.get("CARGO_HOME", Path.home() / ".cargo"))
        env["CARGO_ENCODED_RUSTFLAGS"] = (
            f"--remap-path-prefix={cargo_home}=cargo\x1f--remap-path-prefix={ROOT}=retalk"
        )
    return env


def build_exe(target: str, offline: bool, stage: Path) -> None:
    env = cargo_env()
    command = ["cargo", "build", "--release", "--locked", "-p", "retalk-app",
               "--bin", "retalk-app", "--target", target]
    if offline:
        command.append("--offline")
    subprocess.run(command, env=env, check=True, cwd=ROOT)
    cargo_dir = ROOT / env.get("CARGO_TARGET_DIR", "target")
    exe = stage / "ReTalk.exe"
    shutil.copyfile(cargo_dir / target / "release/retalk-app.exe", exe)
    if target == GNU:
        strip = shutil.which("x86_64-w64-mingw32-strip") or (WINDOWS and shutil.which("strip"))
        if strip:
            subprocess.run([strip, "--strip-unneeded", exe], check=True)
    check_pe(exe)


def test_windows(target: str, offline: bool, stage: Path, runner: str | None, version: str) -> None:
    """Run the actual Windows suites with the same pinned OCR files as the release."""
    command = ["cargo", "test", "--workspace", "--no-run", "--message-format=json-render-diagnostics",
               "--release", "--locked", "--target", target]
    if offline:
        command.append("--offline")
    output = subprocess.check_output(command, env=cargo_env(), cwd=ROOT)
    suites = [item for item in map(json.loads, output.splitlines())
              if item.get("executable") and item["profile"]["test"]]
    if not suites:
        raise SystemExit("Cargo did not build any Windows test suites")
    # Cargo can put each suite in a different directory. Stage separately
    # so we don't overwrite files in the developer's target tree or ship tests.
    tests = stage.parent / "tests"
    tests.mkdir()
    for dll in stage.glob("*.dll"):
        shutil.copyfile(dll, tests / dll.name)
    shutil.copytree(stage / MODELS, tests / MODELS)
    # The credential tests use Cargo's public package version as a dummy key.
    env = dict(os.environ, RETALK_OCR_OFFLINE="1", APPDATA=str(tests / "config"),
               CARGO_PKG_VERSION=version)
    for suite in suites:
        destination = tests / Path(suite["executable"]).name
        shutil.copyfile(suite["executable"], destination)
        print(f"Testing {suite['target']['name']}", flush=True)
        subprocess.run(([runner] if runner else []) + [destination],
                       cwd=Path(suite["manifest_path"]).parent, env=env, check=True)


def installer(makensis: str, stage: Path, output: Path, version: str) -> None:
    # Delete just the package manifest, even if a user adds files later.
    uninstall = stage.parent / "files.nsh"
    commands = []
    size = 0
    for file in sorted(stage.rglob("*"), reverse=True):
        relative = file.relative_to(stage).as_posix().replace("/", "\\")
        verb = "RMDir" if file.is_dir() else "Delete"
        commands.append(f'{verb} "$INSTDIR\\{relative}"')
        if file.is_file():
            size += file.stat().st_size
    uninstall.write_text("\n".join(commands) + "\n", encoding="utf-8-sig")
    prefix = "/" if WINDOWS else "-"
    settings = {"STAGE": stage, "OUTPUT": output, "VERSION": version,
                "UNINSTALL_FILES": uninstall, "SIZE_KB": (size + 1023) // 1024}
    subprocess.run([makensis, prefix + "V2", prefix + "INPUTCHARSET", "UTF8",
                    *(f"{prefix}D{k}={v}" for k, v in settings.items()), "installer.nsi"],
                   cwd=HERE, check=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=(GNU, MSVC), default=MSVC if WINDOWS else GNU)
    parser.add_argument("--runtime", type=Path, default=os.environ.get("RETALK_ORT_WINDOWS_ARCHIVE"))
    parser.add_argument("--models-dir", type=Path, default=os.environ.get("RETALK_OCR_MODELS_DIR"))
    parser.add_argument("--offline", action="store_true", help="use cached dependencies and models only")
    parser.add_argument("--zip-only", action="store_true", help="skip the NSIS installer")
    parser.add_argument("--test", action="store_true", help="run Windows tests before packaging")
    parser.add_argument("--test-runner", help="executable to run Windows test binaries, e.g. wine")
    parser.add_argument("--makensis", default="makensis")
    args = parser.parse_args()
    if not args.zip_only:
        nsis = shutil.which(args.makensis)
        if not nsis:
            parser.error("NSIS not found. Specify --makensis PATH or --zip-only")
        args.makensis = os.path.abspath(nsis)
    if args.test_runner:
        runner = shutil.which(args.test_runner)
        if not runner:
            parser.error("Windows test runner not found")
        args.test_runner = os.path.abspath(runner)
    elif args.test and not WINDOWS:
        parser.error("Testing on a non-Windows host requires --test-runner PATH")
    version = re.search(r'^version = "(\d+\.\d+\.\d+)"$', (ROOT / "Cargo.toml").read_text(
        encoding="utf-8"), re.MULTILINE).group(1)
    base = f"ReTalk-{version}-windows-x64"
    (ROOT / "target").mkdir(exist_ok=True)
    DIST.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="win-") as tmp:
        stage = Path(tmp) / base
        stage.mkdir()
        runtime(args.runtime, args.offline, stage)
        build_exe(args.target, args.offline, stage)
        models(args.models_dir, args.offline, stage)
        if args.test or args.test_runner:
            test_windows(args.target, args.offline, stage, args.test_runner, version)
        for src, dst, encoding in (("readme.txt", "使用说明.txt", "utf-8-sig"), ("check.cmd", "check.cmd", "ascii")):
            data = (HERE / src).read_text(encoding="utf-8").replace("\n", "\r\n")
            (stage / dst).write_bytes(data.encode(encoding))
        archive = Path(tmp) / f"{base}.zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as output:
            for file in sorted(stage.rglob("*")):
                if file.is_file():
                    output.write(file, file.relative_to(tmp))
        files = [archive]
        if not args.zip_only:
            setup = Path(tmp) / f"{base}-setup.exe"
            installer(args.makensis, stage, setup, version)
            files.append(setup)
        for file in files:
            dest = file.replace(DIST / file.name)
            (DIST / (dest.name + ".sha256")).write_bytes(f"{sha(dest)}  {dest.name}\n".encode("ascii"))
            print(f"{dest} ({dest.stat().st_size / 1048576:.1f} MiB)")


if __name__ == "__main__":
    main()
