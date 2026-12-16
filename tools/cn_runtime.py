"""Project an audited local desktop kit onto the installed CN game tables.

The input archives, localized tables, photographs and generated data stay outside Git.
Keep resource IDs stable: event preferences, DS1 and existing saves use them.
"""
import argparse
import hashlib
import json
import re
import unicodedata
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

from public_portable import check_runtime


def encode(data):
    return (json.dumps(data, ensure_ascii=False, separators=(",", ":")) + "\n").encode()


def read(path):
    return json.loads(path.read_bytes())


def cn_only(item):
    """Remove locale-specific templates, including maps indexed by frame digest."""
    if isinstance(item, list):
        return [cn_only(row) for row in item if not foreign(row)]
    if not isinstance(item, dict):
        return item
    local = {}
    for key, value in item.items():
        if key in ("TW", "zh-TW", "traditional", "maskCardTWNoPT") or key.endswith("TW"):
            continue
        if not foreign(value):
            local[key] = cn_only(value)
    return local


def foreign(row):
    if isinstance(row, dict):
        return row.get("locale") == "zh-TW" or row.get("locales") == ["zh-TW"]
    return row == "zh-TW"


def current_events(events, objects, texts):
    # The base kit's title aliases are translations. Use the CN option ID,
    # never replace equal labels globally. Two different stages can share a label.
    events["titleCalibration"]["aliases"] = {}
    labels = {}
    updates = {}
    for event in events["events"]:
        options = labels[event["id"]] = {}
        for option in event["options"]:
            key = "encounter_option@simple_flavor_text@" + option["id"]
            old = option["text"]
            name = texts.get(key, old)
            if not name or re.search(r"[<#{}>]", name):
                name = old
            options[option["id"]] = name
            if name != old:
                option["text"] = name
                updates.setdefault(event["id"], []).append((old, name))
    for chain in events["chains"]:
        for stage in chain["stages"]:
            for old, new in updates.get(stage["id"], []):
                stage["label"] = stage["label"].replace(old, new)
    for board in objects["events"]:
        binding = events["bindings"].get(board["id"] + "|" + board["policy"])
        if not binding:
            continue
        for row, key in zip(board["benefits"], binding["options"], strict=True):
            if row.get("title"):
                row["title"] = labels[binding["event"]][key]
                row["aliases"] = [row["title"]]
    return updates


def card_title(value):
    name = "".join(c for c in value if unicodedata.category(c) != "Cf").strip()
    if name and not re.search(r"[#<>{}]|^NA[:：]|^(?:dummy|test|placeholder|unused|undefined)$", name, re.I):
        return name


def prepare_catalogs(root, dest, text):
    dest.mkdir(parents=True, exist_ok=True)
    for name in ("settings-catalog", "event-text-orders", "item-ocr-text", "mask-ocr-patterns",
                 "patterns", "power_receipts", "s4-reflections", "treasury-prompt-v3-111"):
        filename = name + ".json"
        data = read(root / filename)
        if name == "item-ocr-text":
            data["cards"] = sorted({label for key, value in text.items()
                                    if key.startswith("card@name@") and (label := card_title(value))})
            for i, pair in enumerate(data["maskBodies"], 1):
                pair[1] = text[f"card@desc@card_ds03_eid_{i:05}"]
            # Keep additional full strings verified in real CN captures.
            marks = {(key.rsplit("@", 1)[1], value) for key, value in text.items()
                     if key.startswith(("relic@reinforce@description@rr_lux_",
                                        "relic@reinforce@description@rr_umbra_"))}
            data["gearEffects"] = sorted(marks.union(map(tuple, data["gearEffects"])))
        elif name == "settings-catalog":
            targets = data["seasonRegistry"]["3"]["catalog"]
            excluded = set(targets.pop("marksTWOnly", ()))
            targets["marks"] = [item for item in targets["marks"] if item[0] not in excluded]
            targets.pop("marksCNOnly", None)
            targets.pop("gearCNOnly", None)
            bosses = data["seasonRegistry"]["5"]["finalBosses"]
            data["seasonRegistry"]["5"]["finalBosses"] = {k: v[:1] for k, v in bosses.items()}
            data["codexAffixes"] = [item[:3] for item in data["codexAffixes"]]
        elif name == "patterns":
            data.pop("UPDATED_COPY_CHOICE_TW", None)
        (dest / filename).write_bytes(encode(cn_only(data)))


def load_snapshot(snapshot):
    proof = read(snapshot / "来源和校验.json")
    if proof["region"] != "zh-CN" or proof["package"] != "com.tencent.czn" or not proof["manifestStable"] or any(
            row["status"] not in ("decoded", "table-index") for row in proof["tables"]):
        raise ValueError("需要完整并已核实的国服快照")
    tables = {row["path"]: row for row in proof["tables"]}
    local = tables.get("text/zhs/text.db", {})
    data = snapshot / "表/text/zhs/text.json"
    texts = read(data)
    if not texts or local.get("status") != "decoded" or len(texts) != local.get("written"):
        raise ValueError("国服简体文本表缺失或不完整")
    return proof, texts, hashlib.sha256(data.read_bytes()).hexdigest()


def build(runtime, catalogs, snapshot, output):
    if catalogs.resolve() == (output / "catalogs").resolve() or runtime.resolve() == (output / "runtime-data.zip").resolve():
        raise ValueError("请使用独立的输出目录")
    proof, texts, text_hash = load_snapshot(snapshot)
    check_runtime(runtime.read_bytes(), legacy=True)
    with ZipFile(runtime) as archive:
        # Desktop settings are built into the executable. The exported web
        # settings page and the translation map are not used by the CN desktop.
        items = {name: archive.read(name) for name in archive.namelist()
                 if name not in ("settings.html", "target_names_tw.json")}
        translations = set(json.loads(archive.read("target_names_tw.json")).values())
    data = {key[:-5]: cn_only(json.loads(value)) for key, value in items.items() if key.endswith(".json")}
    obj = data["object_data"]
    updates = current_events(data["event_catalog"], obj, texts)
    for affix in data["entry_data"]["codexAffixes"]["labels"].values():
        affix["aliases"] = [affix["name"]]
    for group in data["model_data"]["groups"]:
        for item in group["models"]:
            if "regions" in item:
                item["file"] = item.pop("regions")["CN"]
    # Current player-facing names can differ from stable equipment IDs.
    cn = set(texts.values()) | {row["name"] for control in data["controls"]
                              for row in control.get("equipment", {}).get("items", [])}
    foreign_names = translations - cn
    coverage = obj["collectionCoverage"]
    coverage["equipmentNames"] = [n for n in coverage["equipmentNames"] if n not in foreign_names]
    obj["aliases"] = {k: v for k, v in obj["aliases"].items() if k not in foreign_names}
    coverage["eventExitFingerprints"] = {k: v for k, v in coverage["eventExitFingerprints"].items() if v}
    coverage["lifeAttackOptions"] = {k: v for k, v in coverage["lifeAttackOptions"].items() if v["bindings"]}
    for key, value in data.items():
        items[key + ".json"] = encode(value)
    output.mkdir(parents=True, exist_ok=True)
    prepare_catalogs(catalogs, output / "catalogs", texts)
    dest = output / "runtime-data.zip"
    with ZipFile(dest, "w") as archive:
        for key, value in sorted(items.items()):
            archive.writestr(ZipInfo(key), value, compress_type=ZIP_DEFLATED, compresslevel=6)
    manifest = {
        "build": proof["manifests"]["base"]["build"],
        "version": proof["appVersion"],
        "text_sha256": text_hash,
        "text_count": len(texts),
        "manifests": proof["manifests"],
        "source": hashlib.sha256(runtime.read_bytes()).hexdigest(),
        "changedStages": sorted(updates),
        "sha256": {str(f.relative_to(output).as_posix()): hashlib.sha256(f.read_bytes()).hexdigest()
                   for f in [dest, *sorted((output / "catalogs").glob("*.json"))]},
    }
    (output / "cn-inputs.json").write_bytes(encode(manifest))
    return manifest


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for part in ("runtime", "catalogs", "snapshot", "output"):
        parser.add_argument(part, type=Path)
    args = parser.parse_args()
    print(json.dumps(build(**vars(args)), ensure_ascii=False, indent=2))
