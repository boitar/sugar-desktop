import json
import tempfile
import unittest
from pathlib import Path

import cn_runtime as cn


class NationalCatalogTests(unittest.TestCase):
    def test_templates_by_locale_and_by_fingerprint(self):
        local = {"id": 2, "locales": ["zh-CN", "zh-TW"]}
        source = {"templates": [local, {"locale": "zh-TW"}],
                  "titleTW": {}, "TW": {}, "traditional": {},
                  "byId": {"a": {"locales": ["zh-TW"]}, "b": {"name": "共同"}}}
        self.assertEqual(cn.cn_only(source), {"templates": [{"id": 2, "locales": ["zh-CN"]}],
                                               "byId": {"b": {"name": "共同"}}})

    def test_same_label_on_different_stages(self):
        def stage(key):
            return {"id": key, "options": [{"id": key + "_1", "text": "让他回去"}]}

        data = {"events": [stage("a"), stage("b")], "bindings": {
            "ship|2": {"event": "b", "options": ["b_1"]}},
            "chains": [{"stages": [{"id": "a", "label": "让他回去"},
                                   {"id": "b", "label": "让他回去"}]}],
            "titleCalibration": {"aliases": {"舊名": "旧名"}}}
        benefit = {"title": "让他回去"}
        obj = {"events": [{"id": "ship", "policy": "2", "benefits": [benefit]}]}
        changed = cn.current_events(data, obj, {"encounter_option@simple_flavor_text@b_1": "让他们返回"})
        self.assertEqual(list(changed), ["b"])
        self.assertEqual([s["label"] for s in data["chains"][0]["stages"]], ["让他回去", "让他们返回"])
        self.assertEqual(benefit, {"title": "让他们返回", "aliases": ["让他们返回"]})

    def test_reject_invalid_snapshot(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / "表/text/zhs/text.json"
            path.parent.mkdir(parents=True)
            path.write_text('{"test":"国服"}', encoding="utf-8")
            proof = {"region": "zh-CN", "package": "com.tencent.czn", "manifestStable": True,
                     "tables": [{"status": "decoded", "path": "text/zhs/text.db", "written": 1}]}
            for change in ({"manifestStable": False}, {"region": "zh-TW"}, {"tables": []}, {}):
                (root / "来源和校验.json").write_text(json.dumps(proof | change), encoding="utf-8")
                if change:
                    with self.assertRaises(ValueError):
                        cn.load_snapshot(root)
                else:
                    self.assertEqual(cn.load_snapshot(root)[1], {"test": "国服"})
