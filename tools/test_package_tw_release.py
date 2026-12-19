import hashlib
import io
import struct
import unittest
from zipfile import ZipFile

import package_tw_release as pkg


def make_zip(items: dict[str, bytes]) -> bytes:
    buf = io.BytesIO()
    with ZipFile(buf, "w") as archive:
        for name, data in items.items():
            archive.writestr(name, data)
    return buf.getvalue()


class PackageTwReleaseTests(unittest.TestCase):
    def test_verify_runtime_zip_accepts_complete_manifest(self):
        members = {name: b"{}" for name in pkg.REQUIRED_RUNTIME_FILES}
        members["target_names_tw.json"] = b'{"ok": true}'
        pkg.verify_runtime_zip(make_zip(members))

    def test_verify_runtime_zip_rejects_missing_file(self):
        members = {name: b"{}" for name in pkg.REQUIRED_RUNTIME_FILES}
        del members["target_names_tw.json"]
        with self.assertRaisesRegex(ValueError, "missing required files"):
            pkg.verify_runtime_zip(make_zip(members))

    def test_verify_pe_exe_checks_header_and_commit(self):
        pe = bytearray(128)
        struct.pack_into("<I", pe, 60, 0x40)
        pe[0x40:0x46] = b"PE\0\0\x64\x86"
        commit = "0123456789abcdef0123456789abcdef01234567"
        pe.extend(commit.encode("ascii"))
        pkg.verify_pe_exe(bytes(pe), commit)
        with self.assertRaisesRegex(ValueError, "git commit"):
            pkg.verify_pe_exe(bytes(pe), "deadbeef")

    def test_parse_character_dict_unescapes_single_quotes(self):
        yml = "PostProcess:\n  character_dict:\n  - a\n  - ''''\n  - b\nOther:\n  x: 1\n"
        expected = b"a\n'\nb\n"
        sha = hashlib.sha256(expected).hexdigest()
        self.assertEqual(pkg.parse_character_dict(yml, 3, sha), expected)

    def test_verify_package_zip_round_trip(self):
        members = {name: b"{}" for name in pkg.REQUIRED_RUNTIME_FILES}
        members["target_names_tw.json"] = b'{"ok": true}'
        runtime_bytes = make_zip(members)
        files = {
            pkg.EXE_NAME: b"exe-bytes",
            pkg.RUNTIME_REL: runtime_bytes,
        }
        package = make_zip({f"{pkg.PACKAGE_DIR}/{k}": v for k, v in files.items()})
        pkg.verify_package_zip(package, files)


if __name__ == "__main__":
    unittest.main()
