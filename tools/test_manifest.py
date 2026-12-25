import contextlib
import copy
import hashlib
import io
import json
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

import manifest as tool

HASH = "ab" * 64
PROPERTIES = "a=b\nminecraft_version=26.4\nloader_version=0.20.1\nfabric_api_version=1.0+26.4\nmod_version=0.1.0-BETA\n"
PROFILE = {"id": "fabric-loader-0.20.1-26.4", "inheritsFrom": "26.4", "libraries": []}
API = {
    "version_number": "1.0+26.4",
    "game_versions": ["26.4"],
    "files": [
        {"primary": False, "filename": "sources.jar", "url": "https://example.org/s.jar", "hashes": {"sha512": HASH}, "size": 1},
        {"primary": True, "filename": "fabric-api-1.0+26.4.jar", "url": "https://example.org/f.jar", "hashes": {"sha512": HASH}, "size": 7},
    ],
}


def answer(url):
    return [{**API, "version_number": "2.0+26.4"}, API] if "modrinth" in url else PROFILE


def generate(folder, name):
    key = folder / name
    subprocess.run([str(tool.TAURI) if tool.TAURI.exists() else "tauri", "signer", "generate", "--ci", "-p", "", "-w", str(key)], check=True, capture_output=True)
    return key


class ManifestTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.keys = Path(temp.name)
        cls.key, cls.other = generate(cls.keys, "a.key"), generate(cls.keys, "b.key")

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        self.out = self.folder / "out"
        client = self.folder / "gradle.properties"
        client.write_text(PROPERTIES)
        self.notes = self.folder / "notes.json"
        self.notes.write_text('{"de": ["Grüße"], "en": ["Hello"]}', "utf-8")
        self.jar = self.pack("0.1.0-BETA")
        for name, value in {
            "CLIENT": client,
            "PUBLIC": self.keys / "a.key.pub",
            "KEY": self.folder / "no.key",
            "fetch": answer,
        }.items():
            patch = mock.patch.object(tool, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def pack(self, version):
        jar = self.folder / f"paperclient-{version}.jar"
        with zipfile.ZipFile(jar, "w") as archive:
            archive.writestr("fabric.mod.json", json.dumps({"id": "paperclient", "version": version}))
        return jar

    def run_tool(self, *args):
        self.errors = io.StringIO()
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(self.errors):
            return tool.main([str(arg) for arg in args])

    def release(self, *more, jar=None, key=None, url="https://example.org/p.jar"):
        return self.run_tool(
            "release", "--jar", jar or self.jar, "--url", url, "--notes", self.notes, "--out", self.out, "--key", key or self.key, *more
        )

    def test_dev_never_opens_the_jar(self):
        self.assertEqual(self.run_tool("dev", "--jar", "/nowhere/p.jar", "--notes", self.notes, "--out", self.out), 0)
        made = json.loads((self.out / "manifest.json").read_bytes())
        self.assertEqual(made["files"][0], {"id": "paperclient", "file": "p.jar", "url": "file:///nowhere/p.jar", "sha512": "", "size": 0})
        self.assertEqual([file.name for file in self.out.iterdir()], ["manifest.json"])

    def test_release(self):
        self.assertEqual(self.release("--launcher-version", "0.1.1-BETA", "--launcher-page", "https://example.org"), 0, self.errors.getvalue())
        made = json.loads((self.out / "manifest.json").read_bytes())
        data = self.jar.read_bytes()
        self.assertEqual((self.out / self.jar.name).read_bytes(), data)
        self.assertEqual(made["files"][0]["sha512"], hashlib.sha512(data).hexdigest())
        self.assertEqual(made["files"][0]["size"], len(data))
        self.assertEqual(made["files"][1]["file"], "fabric-api-1.0+26.4.jar")
        self.assertEqual([f["id"] for f in made["files"]], ["paperclient", "fabric-api"])
        self.assertEqual((made["version"], made["minecraft"], made["profile"]), ("0.1.0-BETA", "26.4", PROFILE))
        self.assertEqual(made["launcher"], {"version": "0.1.1-BETA", "page": "https://example.org"})
        self.assertEqual(len(list(self.out.iterdir())), 3)

    def launcher(self, name, start=b"\x7fELF", version="0.2.0-BETA", more=b"--probe"):
        file = self.folder / name
        file.write_bytes(start + version.encode() + (self.keys / "a.key.pub").read_bytes() + more)
        return file

    def test_launcher_files(self):
        url = {"url": "https://paperclient.paperstream.dev/launcher/p.jar"}
        about = ["--launcher-version", "0.2.0-BETA", "--launcher-page", "https://example.org"]
        linux, windows = self.launcher("launcher-linux"), self.launcher("launcher.exe", b"MZ")
        self.assertEqual(self.release(*about, "--launcher-file", f"linux-x86_64={linux}", "--launcher-file", f"windows-x86_64={windows}", **url), 0, self.errors.getvalue())
        made = json.loads((self.out / "manifest.json").read_bytes())["launcher"]
        data = windows.read_bytes()
        self.assertEqual(made["builds"]["windows-x86_64"], {
            "url": "https://paperclient.paperstream.dev/launcher/launcher.exe", "sha512": hashlib.sha512(data).hexdigest(), "size": len(data)})
        self.assertEqual((self.out / "launcher-linux").read_bytes(), linux.read_bytes())
        bad = {
            "test build": f"linux-x86_64={self.launcher('dev', more=b'--probe PAPERCLIENT_MANIFEST')}",
            "is not version": f"linux-x86_64={self.launcher('old', version='0.1.0-BETA')}",
            "cannot update itself": f"linux-x86_64={self.launcher('first', more=b'')}",
            "no program": f"windows-x86_64={self.launcher('b.exe')}",
            "unknown platform": f"amiga={linux}",
            "no launcher at": "linux-x86_64=/nowhere/x",
        }
        for text, entry in bad.items():
            with self.subTest(text):
                self.assertEqual(self.release(*about, "--launcher-file", entry, **url), 1)
                self.assertIn(text, self.errors.getvalue())
        self.assertEqual(self.release(*about, "--launcher-file", f"linux-x86_64={linux}"), 1)
        self.assertIn("only load from", self.errors.getvalue())
        self.assertEqual(self.release("--launcher-file", f"linux-x86_64={linux}", **url), 1)

    def test_older_versions(self):
        old = self.folder / "old.json"
        entry = {"version": "0.0.9-BETA", "minecraft": "26.3", "profile": {"id": "fabric-loader-1-26.3"}, "files": [
            {"id": "paperclient", "file": "p.jar", "url": "https://example.org/p.jar", "sha512": HASH, "size": 1}]}
        old.write_text(json.dumps({"format": 1, "serial": 1, "notes": {}, **entry, "others": [{**entry, "minecraft": "26.4"}, {**entry, "minecraft": "26.2"}]}))
        self.assertEqual(self.release("--older", old), 0, self.errors.getvalue())
        made = json.loads((self.out / "manifest.json").read_bytes())
        self.assertEqual((made["minecraft"], made["others"]), ("26.4", [entry, {**entry, "minecraft": "26.2"}]))
        old.write_text("[]")
        self.assertEqual(self.release("--older", old), 1)

    def test_release_refuses(self):
        cases = {
            "does not belong": {"key": self.other},
            "no key": {"key": self.folder / "no.key"},
            "https": {"url": "http://example.org/p.jar"},
            "gradle.properties says": {"jar": self.pack("0.0.9-BETA")},
            "no Fabric mod": {"jar": self.notes},
        }
        for text, change in cases.items():
            with self.subTest(text):
                self.assertEqual(self.release(**change), 1)
                self.assertIn(text, self.errors.getvalue())
                self.assertFalse(self.out.exists() and list(self.out.iterdir()))
        self.assertEqual(self.release("--launcher-version", "0.1.1-BETA"), 1)

    def test_check_is_as_strict_as_the_launcher(self):
        own = {"id": "paperclient", "file": "p.jar", "url": "https://example.org/p.jar", "sha512": HASH, "size": 1}
        good = tool.collect(tool.properties(tool.CLIENT), own, {})
        tool.check(good)

        def bad(change):
            value = copy.deepcopy(good)
            change(value)
            with self.assertRaises(tool.Refused):
                tool.check(value)

        for name in ("../evil.jar", "a/b.jar", "a\\b.jar", "c:evil.jar", "evil.exe", ".jar", "a.jar\n", "", "a" * 196 + ".jar"):
            bad(lambda v: v["files"][0].update(file=name))
        for url in ("http://example.org/a.jar", "file:///a.jar", "https://", "https://example.org/a b.jar"):
            bad(lambda v: v["files"][0].update(url=url))
        for sha512 in ("", "ab", "zz" * 64):
            bad(lambda v: v["files"][0].update(sha512=sha512))
        for size in (0, -1, 256 << 20, 1.5, True):
            bad(lambda v: v["files"][0].update(size=size))
        bad(lambda v: v["files"][0].update(file=v["files"][1]["file"]))
        bad(lambda v: v["profile"].update(id="../x"))
        bad(lambda v: v.update(format=2))
        bad(lambda v: v.update(files=[]))
        bad(lambda v: v.update(launcher={"version": "0.2.0-BETA", "page": "http://example.org"}))
        bad(lambda v: v.update(notes={"en": ["x" * tool.LIMIT]}))

    def test_fabric(self):
        with self.assertRaises(tool.Refused):
            tool.fabric_api("3.0+26.4", "26.4")
        with self.assertRaises(tool.Refused):
            tool.fabric_api("1.0+26.4", "26.3")
        with self.assertRaises(tool.Refused):
            tool.profile("26.3", "0.20.1")

    def test_notes(self):
        for text in ("{", "[]", '{"de": ["a"]}', '{"de": [], "en": []}', '{"de": ["a"], "en": [1]}', '{"de": ["a", "b"], "en": ["a"]}'):
            self.notes.write_text(text)
            with self.assertRaises(tool.Refused):
                tool.read_notes(self.notes)
        for file in (tool.ROOT / "tools" / "notes").glob("*.json"):
            tool.read_notes(file)


if __name__ == "__main__":
    unittest.main()
