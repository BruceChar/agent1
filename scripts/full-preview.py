"""Assemble an opt-in, side-by-side preview from the pinned source or official desktop archive."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
ORCA = ROOT / "upstream" / "orca"
REVISION = "c8fecc7869c364120d9b0c0b45bdf128e4a5a538"
VERSION = "1.4.320"
ASSETS = {
    "windows-x64": ("orca-windows-setup.exe",
                    "69a4555a8378e3efa8a2e4c6afdf79b1e78ea5e1a501fffff5878a7d469a1575"),
    "macos-arm64": ("Orca-1.4.320-arm64-mac.zip",
                    "9859911ce74a8715786f244eaf7703bb294ff06f2159b66b2a26ae27c336e4b7"),
    "macos-x64": ("Orca-1.4.320-mac.zip",
                  "1de44368afb6cfd9616cb5382dada393691bd41e8921446c98ce527821581e5b"),
}


def run(*args):
    subprocess.run([str(arg) for arg in args], check=True, timeout=900)


def source_version():
    if not (ORCA / "package.json").is_file():
        raise SystemExit("Run git submodule update --init --depth 1 upstream/orca first.")
    revision = subprocess.check_output(["git", "-C", str(ORCA), "rev-parse", "HEAD"], text=True).strip()
    version = json.loads((ORCA / "package.json").read_text(encoding="utf-8"))["version"]
    if (revision, version) != (REVISION, VERSION):
        raise SystemExit("Unexpected Orca source revision or version.")
    for name in ["LICENSE", "src/main/index.ts", "src/cli/index.ts", "mobile/package.json",
                 "pnpm-lock.yaml", "cloud", "native", "tests", "resources", "src/renderer"]:
        if not (ORCA / name).exists():
            raise SystemExit(f"Missing upstream source: {name}")


def verify(path, expected):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    if digest.hexdigest() != expected:
        raise SystemExit(f"Archive checksum mismatch: {path.name}")


def acquire(platform, archive, work):
    name, checksum = ASSETS[platform]
    if not archive:
        archive = work / name
        url = f"https://github.com/stablyai/orca/releases/download/v{VERSION}/{name}"
        run("curl.exe" if sys.platform == "win32" else "curl",
            "--fail", "--silent", "--show-error", "--location", "--retry", "3",
            "--connect-timeout", "25", "--max-time", "600", "-o", archive, url)
    verify(archive, checksum)
    return archive


def extract(archive, work, package, mac, seven_zip):
    if mac:
        run("ditto", "-x", "-k", archive, package.parent)
        run("codesign", "--verify", "--deep", "--strict", package)
    else:
        # Read the NSIS payload as data. Never run an installer on the user's machine.
        unpack = work / "nsis"
        run(seven_zip, "x", "-y", str(archive), "-o" + str(unpack), "-ir!app-64.7z")
        payloads = list(unpack.rglob("app-64.7z"))
        if len(payloads) != 1:
            raise SystemExit("Expected a single x64 app payload in the Orca installer.")
        run(seven_zip, "x", "-y", payloads[0], "-o" + str(package))


def validate(package, mac):
    resources = package / ("Contents/Resources" if mac else "resources")
    app = package / ("Contents/MacOS/Orca" if mac else "Orca.exe")
    cli = resources / ("bin/orca" if mac else "bin/orca.exe")
    info = resources / "app.asar.unpacked/out/package.json"
    for item in [app, cli, info, resources / "app.asar", resources / "app.asar.unpacked/out/cli/index.js"]:
        if not item.is_file():
            raise SystemExit(f"Missing desktop component: {item}")
    if json.loads(info.read_text(encoding="utf-8"))["version"] != VERSION:
        raise SystemExit("Desktop runtime does not match pinned source.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=ASSETS)
    parser.add_argument("--native", required=True, type=Path, help="agent-one.exe or Agent One.app")
    parser.add_argument("--output", required=True, type=Path, help="New directory for this build")
    parser.add_argument("--seven-zip", default="7z")
    inputs = parser.add_mutually_exclusive_group()
    inputs.add_argument("--archive", type=Path, help="Previously downloaded official release archive")
    inputs.add_argument("--desktop", type=Path, help="Trusted unpacked desktop build from the pinned source")
    args = parser.parse_args()
    mac = args.platform.startswith("macos")
    if not ((mac and sys.platform == "darwin") or (not mac and sys.platform == "win32")):
        parser.error("Assemble the preview on the target operating system.")
    source_version()
    target = args.output.resolve()
    if target.exists():
        parser.error("Choose a new output directory to preserve the previous build.")
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target.parent) as build:
        work = Path(build)
        preview = work / "preview"
        preview.mkdir()
        package = preview / ("Orca.app" if mac else "Orca")
        if args.desktop:
            validate(args.desktop, mac)
            if mac:
                run("ditto", args.desktop, package)
            else:
                shutil.copytree(args.desktop, package, ignore=shutil.ignore_patterns("Uninstall *.exe"))
        else:
            extract(acquire(args.platform, args.archive, work), work, package, mac, args.seven_zip)
        validate(package, mac)
        if mac:
            run("lipo", package / "Contents/MacOS/Orca", "-verify_arch",
                "arm64" if args.platform.endswith("arm64") else "x86_64")
            run("ditto", args.native, preview / "Agent One.app")
        else:
            shutil.copy2(args.native, preview / "agent-one.exe")
        shutil.copy2(ROOT / "THIRD_PARTY_NOTICES.md", preview)
        shutil.copy2(ORCA / "LICENSE", preview / "LICENSE-Orca.txt")
        shutil.copy2(ROOT / "docs/full-workbench.md", preview / "README.md")
        preview.rename(target)
        print(f"Full preview {VERSION} ({REVISION}) ready in {target}")


if __name__ == "__main__":
    main()
