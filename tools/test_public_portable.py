import io
import unittest
from zipfile import ZipFile

import public_portable as build


def zipped(items):
    out = io.BytesIO()
    with ZipFile(out, "w") as archive:
        for name, contents in items.items():
            archive.writestr(name, contents)
    return out.getvalue()


class PublicPortableTests(unittest.TestCase):
    def test_nested_extras_with_matching_outer_files(self):
        for name in ("fixtures/memory32.png", "replay.png", "settings.json", "settings.html", "target_names_tw.json"):
            with self.subTest(name=name):
                members = dict.fromkeys(build.RUNTIME_FILES, b"")
                members[name] = b"test"
                kit = {build.RUNTIME: zipped(members)}
                package = zipped({build.NAME + "/" + build.RUNTIME: kit[build.RUNTIME]})
                with self.assertRaisesRegex(ValueError, "未批准"):
                    build.verify(package, kit)

    def test_replaced_member_under_approved_name(self):
        with self.assertRaisesRegex(ValueError, "内容未经复核"):
            build.check_runtime(zipped(dict.fromkeys(build.RUNTIME_FILES, b"replaced")))

    def test_private_outer_file(self):
        with self.assertRaisesRegex(ValueError, "便携包"):
            build.verify(zipped({build.NAME + "/statistics.json": b""}), {})
