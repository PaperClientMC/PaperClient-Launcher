#!/usr/bin/env python3
import argparse
import base64
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CLIENT = ROOT.parent / "PaperClient" / "gradle.properties"
PUBLIC = ROOT / "src-tauri" / "manifest.pub"
KEY = Path("~/.config/paperclient-launcher/manifest.key")
TAURI = ROOT.parents[1] / "toolchains" / "tauri-cli" / "node_modules" / ".bin" / "tauri"
AGENT = "PaperClient-Launcher-Tools (+https://paperstream.dev)"
FABRIC_API = "P7dR8mSH"
LIMIT = 256 * 1024
BIGGEST = 256 << 20
# Launcher holen Updates für sich selbst nur von hier, siehe HOST in net.rs
HOST = "paperclient.paperstream.dev"
PLATFORMS = {
    "windows-x86_64": (b"MZ", ".exe"),
    "linux-x86_64": (b"\x7fELF", ""),
    "linux-x86_64-appimage": (b"\x7fELF", ".AppImage"),
}


class Refused(Exception):
    pass


def need(good, text):
    if not good:
        raise Refused(text)


def fetch(url):
    request = urllib.request.Request(url, headers={"User-Agent": AGENT})
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            return json.load(answer)
    except (urllib.error.URLError, TimeoutError, ValueError) as error:
        raise Refused(f"{url}: {error}") from error


def properties(file):
    lines = (line.split("=", 1) for line in file.read_text("utf-8").splitlines() if "=" in line and not line.startswith("#"))
    found = {key.strip(): value.strip() for key, value in lines}
    for key in ("minecraft_version", "loader_version", "fabric_api_version", "mod_version"):
        need(found.get(key), f"{key} is missing in {file}")
    return found


def fabric_api(version, minecraft):
    query = urllib.parse.urlencode({"loaders": '["fabric"]', "include_changelog": "false"})
    found = [v for v in fetch(f"https://api.modrinth.com/v2/project/{FABRIC_API}/version?{query}") if v["version_number"] == version]
    need(len(found) == 1, f"Fabric API {version}: {len(found)} versions on Modrinth")
    need(minecraft in found[0]["game_versions"], f"Fabric API {version} is not for Minecraft {minecraft}")
    files = [f for f in found[0]["files"] if f["primary"]]
    need(len(files) == 1, f"Fabric API {version} has no primary file")
    file = files[0]
    return {"id": "fabric-api", "file": file["filename"], "url": file["url"], "sha512": file["hashes"]["sha512"], "size": file["size"]}


def profile(minecraft, loader):
    parts = (urllib.parse.quote(part, safe="") for part in (minecraft, loader))
    found = fetch("https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json".format(*parts))
    need(isinstance(found, dict), "profile is no object")
    need(found.get("id") == f"fabric-loader-{loader}-{minecraft}", f"unexpected profile {found.get('id')}")
    need(found.get("inheritsFrom") == minecraft, "profile belongs to another Minecraft version")
    return found


def read_notes(file):
    try:
        notes = json.loads(file.read_text("utf-8"))
    except ValueError as error:
        raise Refused(f"{file}: {error}") from error
    need(isinstance(notes, dict) and set(notes) == {"de", "en"}, "notes need de and en")
    for lines in notes.values():
        need(isinstance(lines, list) and lines, "notes need at least one line per language")
        need(all(isinstance(line, str) and line.strip() and len(line) <= 160 for line in lines), "notes are short lines of text")
    need(len(notes["de"]) == len(notes["en"]), "notes differ in length between de and en")
    return notes


# Etwas strenger als plain() im Launcher, der auch Buchstaben außerhalb von ASCII nimmt
def plain(name):
    return isinstance(name, str) and len(name) < 200 and re.fullmatch(r"(?!\.)[A-Za-z0-9 ._+\-()\[\]!',&@#~=]+(?<!\.)", name) is not None


def https(url):
    if not isinstance(url, str) or not re.fullmatch(r"https://[!-~]+", url):
        return False
    try:
        return bool(urllib.parse.urlsplit(url).hostname)
    except ValueError:
        return False


def whole(value):
    return type(value) is int and 0 <= value < 1 << 64


def check_release(release, dev=False):
    for key in ("version", "minecraft"):
        need(isinstance(release[key], str) and release[key], f"{key} is empty")
    need(plain(release["minecraft"]), "minecraft is not a plain name")
    need(plain(release["profile"].get("id")), "profile id is not a plain name")
    files = release["files"]
    need(files, "no files")
    for key in ("id", "file"):
        need(len({f[key].lower() for f in files}) == len(files), f"two files with the same {key}")
    for file in files:
        name = file["file"]
        need(plain(name) and name.endswith(".jar"), f"bad file name {name!r}")
        need(whole(file["size"]) and file["size"] < BIGGEST, f"{name}: bad size")
        if dev and file["url"].startswith("file:///"):
            continue
        need(https(file["url"]), f"{name}: url has to be https")
        need(file["size"] > 0, f"{name}: empty")
        need(re.fullmatch(r"[0-9a-fA-F]{128}", file["sha512"]), f"{name}: bad sha512")


def check_builds(builds):
    for platform, build in builds.items():
        need(platform in PLATFORMS, f"unknown platform {platform}")
        need(https(build["url"]) and build["url"].startswith(f"https://{HOST}/"), f"{platform}: launchers only load from https://{HOST}/")
        need(whole(build["size"]) and 0 < build["size"] < BIGGEST, f"{platform}: bad size")
        need(re.fullmatch(r"[0-9a-fA-F]{128}", build["sha512"]), f"{platform}: bad sha512")


# Dieselben Regeln wie Manifest::check in manifest.rs
def check(manifest, dev=False):
    need(manifest["format"] == 1, "format is not 1")
    need(whole(manifest["serial"]), "serial is no number")
    check_release(manifest, dev)
    others = manifest.get("others", [])
    need(len({r["minecraft"] for r in [manifest, *others]}) == len(others) + 1, "two releases for the same Minecraft")
    for other in others:
        check_release(other)
    launcher = manifest.get("launcher")
    if launcher:
        need(re.fullmatch(r"\d+\.\d+\.\d+(-(RELEASE|BETA|ALPHA))?", launcher["version"]), "launcher version has to look like 1.2.3-BETA")
        need(https(launcher["page"]), "launcher page has to be https")
        check_builds(launcher.get("builds", {}))
    data = json.dumps(manifest, ensure_ascii=False, indent=1).encode()
    need(len(data) <= LIMIT, f"manifest has {len(data)} bytes, the launcher reads {LIMIT}")
    return data


def collect(client, own, notes, launcher=None, others=()):
    minecraft = client["minecraft_version"]
    manifest = {
        "format": 1,
        "serial": int(time.time()),
        "version": client["mod_version"],
        "minecraft": minecraft,
        "profile": profile(minecraft, client["loader_version"]),
        "files": [own, fabric_api(client["fabric_api_version"], minecraft)],
        "notes": notes,
    }
    if launcher:
        manifest["launcher"] = launcher
    if others:
        manifest["others"] = list(others)
    return manifest


# Ältere Minecraft-Versionen aus früheren Listen, damit eigene Instanzen darauf bleiben können
def older(files, minecraft):
    found = {}
    for file in files:
        try:
            old = json.loads(file.read_text("utf-8"))
            releases = [old, *old.get("others", [])]
            for release in releases:
                entry = {key: release[key] for key in ("version", "minecraft", "profile", "files")}
                if entry["minecraft"] != minecraft:
                    found.setdefault(entry["minecraft"], entry)
        except (ValueError, KeyError, TypeError, AttributeError) as error:
            raise Refused(f"{file} is no manifest: {error}") from error
    return list(found.values())


# Eine Testversion würde jede unsignierte Liste annehmen, die darf nie raus
def program(file, platform, version):
    need(platform in PLATFORMS, f"unknown platform {platform}")
    need(file.is_file(), f"no launcher at {file}")
    data = file.read_bytes()
    start, ending = PLATFORMS[platform]
    need(plain(file.name) and " " not in file.name and (not ending or file.suffix == ending), f"{file.name}: odd name for {platform}")
    need(data.startswith(start), f"{file.name} is no program for {platform}")
    # Ein AppImage ist gepackt, darin lässt sich nicht suchen
    if not platform.endswith("appimage"):
        need(b"PAPERCLIENT_MANIFEST" not in data, f"{file.name} is a test build with the feature dev")
        need(PUBLIC.read_bytes().strip() in data, f"{file.name} does not know {PUBLIC.name}")
        need(version.encode() in data, f"{file.name} is not version {version}")
        need(b"--probe" in data, f"{file.name} cannot update itself")
    return data


def launchers(args, folder):
    need(bool(args.launcher_version) == bool(args.launcher_page), "launcher version and page belong together")
    need(args.launcher_version or not args.launcher_file, "launcher files need a version")
    if not args.launcher_version:
        return None, []
    builds, names = {}, []
    for entry in args.launcher_file:
        platform, _, path = entry.partition("=")
        file = Path(path)
        data = program(file, platform, args.launcher_version)
        need(platform not in builds and file.name not in names, f"{entry} is there twice")
        (folder / file.name).write_bytes(data)
        url = args.url.rsplit("/", 1)[0] + "/" + urllib.parse.quote(file.name)
        builds[platform] = {"url": url, "sha512": hashlib.sha512(data).hexdigest(), "size": len(data)}
        names.append(file.name)
    launcher = {"version": args.launcher_version, "page": args.launcher_page}
    return {**launcher, **({"builds": builds} if builds else {})}, names


def inspect(jar, version):
    try:
        with zipfile.ZipFile(jar) as archive:
            mod = json.loads(archive.read("fabric.mod.json"), strict=False)
    except (zipfile.BadZipFile, KeyError, ValueError) as error:
        raise Refused(f"{jar} is no Fabric mod: {error}") from error
    need(mod.get("id") == "paperclient", f"{jar} is {mod.get('id')}, not paperclient")
    need(mod.get("version") == version, f"{jar} has version {mod.get('version')}, gradle.properties says {version}")


def key_id(text, kind):
    try:
        lines = base64.b64decode(text.strip(), validate=True).decode().splitlines()
        raw = base64.b64decode(lines[1], validate=True)
    except (ValueError, IndexError) as error:
        raise Refused(f"{kind} cannot be read") from error
    need(len(raw) == {"public key": 42, "signature": 74}[kind] and raw[:2] in (b"Ed", b"ED"), f"{kind} cannot be read")
    # Der Launcher lehnt die alte Art ohne Vorab-Hash ab
    need(kind != "signature" or raw[:2] == b"ED", "signature is of the old kind")
    return raw[2:10]


def sign(file, key):
    tauri = TAURI if TAURI.exists() else shutil.which("tauri")
    need(tauri, "tauri cli not found")
    env = {name: value for name, value in os.environ.items() if not name.startswith("TAURI_")}
    done = subprocess.run(
        [str(tauri), "signer", "sign", "-f", str(key), "-p", "", str(file)],
        env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True,
    )
    result = file.with_name(file.name + ".sig")
    need(done.returncode == 0 and result.is_file(), f"signing failed: {done.stderr.strip()}")
    signature = result.read_bytes()
    need(key_id(signature, "signature") == key_id(PUBLIC.read_bytes(), "public key"), f"the key does not belong to {PUBLIC.name}")
    need(len(signature) <= 4096, "signature is too long")


def dev(args):
    client = properties(CLIENT)
    jar = Path(os.path.abspath(args.jar))
    notes = args.notes or ROOT / "tools" / "notes" / f"{client['mod_version']}.json"
    own = {"id": "paperclient", "file": jar.name, "url": f"file://{jar}", "sha512": "", "size": 0}
    data = check(collect(client, own, read_notes(notes)), dev=True)
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "manifest.json").write_bytes(data)
    print(args.out / "manifest.json")


def release(args):
    client = properties(CLIENT)
    need(https(args.url), "url has to be https")
    key = args.key.expanduser()
    need(key.is_file(), f"no key at {key}")
    need(args.jar.is_file(), f"no jar at {args.jar}")
    notes = read_notes(args.notes)
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".manifest-", dir=args.out) as folder:
        jar = Path(folder) / args.jar.name
        shutil.copyfile(args.jar, jar)
        inspect(jar, client["mod_version"])
        with jar.open("rb") as stream:
            sha512 = hashlib.file_digest(stream, "sha512").hexdigest()
        own = {"id": "paperclient", "file": jar.name, "url": args.url, "sha512": sha512, "size": jar.stat().st_size}
        manifest = Path(folder) / "manifest.json"
        launcher, names = launchers(args, Path(folder))
        others = older(args.older, client["minecraft_version"])
        manifest.write_bytes(check(collect(client, own, notes, launcher, others)))
        sign(manifest, key)
        for name in (jar.name, *names, "manifest.json", "manifest.json.sig"):
            os.replace(Path(folder) / name, args.out / name)
            print(args.out / name)


def main(argv=None):
    parser = argparse.ArgumentParser(description="Writes the list of files the launcher reads")
    modes = parser.add_subparsers(dest="mode", required=True)
    local = modes.add_parser("dev", help="unsigned, PaperClient from a local path, only for the feature dev")
    local.add_argument("--notes", type=Path)
    local.set_defaults(run=dev)
    public = modes.add_parser("release", help="signed, for the server")
    public.add_argument("--url", required=True, help="where the jar will be downloaded from")
    public.add_argument("--notes", type=Path, required=True)
    public.add_argument("--key", type=Path, default=KEY)
    public.add_argument("--launcher-version")
    public.add_argument("--launcher-page")
    public.add_argument("--launcher-file", action="append", default=[], metavar="PLATFORM=FILE", help=", ".join(PLATFORMS))
    public.add_argument("--older", type=Path, action="append", default=[], help="earlier manifest.json whose Minecraft version stays available")
    public.set_defaults(run=release)
    for mode in (local, public):
        mode.add_argument("--jar", type=Path, required=True)
        mode.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        args.run(args)
    except (Refused, OSError) as error:
        print(f"refused: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
