"""Build local recognition samples for the small CN hand portrait markers.

Use the already-extracted archive's SCT decoder and installed local Python
dependencies. Neither portraits nor full-pixel derivatives are exported.
"""

import argparse
import json
from pathlib import Path
import runpy
import sys


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def samples(asset, decoder):
    cv2, np = decoder["cv2"], decoder["np"]
    png, _ = decoder["decode_sct"](asset)
    image = cv2.imdecode(np.frombuffer(png, dtype=np.uint8), cv2.IMREAD_UNCHANGED)

    # Crop the transparent padding. Keep the source aspect ratio so the face
    # geometry survives scaling to the observed marker size.
    yy, xx = np.where(image[:, :, 3] >= 176)
    if not len(xx):
        return []
    image = image[yy.min():yy.max() + 1, xx.min():xx.max() + 1]
    result = []
    # Archived frames support this span. Smaller faces compete with the
    # correct match without increasing the number of verified owners.
    for height in range(27, 49, 2):
        width = round(height * image.shape[1] / image.shape[0])
        if not 1 <= width <= 50:
            continue
        scaled = cv2.resize(image, (width, height), interpolation=cv2.INTER_AREA)
        points = []
        for y in range(1, height, 3):
            for x in range(1, width, 3):
                if ((x - (width - 1) / 2) / (width * 0.39)) ** 2 + (
                    (y - (height - 1) * 0.43) / (height * 0.37)
                ) ** 2 > 1 or scaled[y, x, 3] < 210:
                    continue
                b, g, r = scaled[y, x, :3].tolist()
                points.append([x, y, r, g, b])
        if len(points) >= 12:
            result.append({"width": width, "height": height, "points": points})
    return result


def build(tables, archive):
    # Import the existing offline decoder without executing its export command
    # or leaving bytecode in the read-only source tree.
    original = sys.dont_write_bytecode
    try:
        sys.dont_write_bytecode = True
        decoder = runpy.run_path(str(archive / "报告" / "导出装备图标.py"))
    finally:
        sys.dont_write_bytecode = original
    zstd = decoder["zstd"]
    texts = {
        item["id"]: item["text"]
        for item in read(archive / "解出内容" / "资源" / "text" / "zhs" / "text.json")
    }
    resources = {item["path"]: item for item in read(archive / "报告" / "资源定位清单.json")}
    roles = {
        item["group"]
        for item in read(tables / "db" / "chaos_assault@combatant_select.json")
    }
    chunks = archive / "原始副本" / "已下载资源" / "gameres" / "chunks"
    result = []
    for role in sorted(roles):
        name = texts.get(f"char_base@name@{role}", "").strip()
        ref = resources.get(f"face/character/face_character_map_{role}.sct")
        if not name or not ref or not ref["localChunkExists"]:
            continue
        with (chunks / ref["chunk"]).open("rb") as data:
            data.seek(ref["chunkOffset"])
            packed = data.read(ref["packedBytes"])
        if len(packed) != ref["packedBytes"]:
            raise ValueError(f"Incomplete local file for {role}")
        raw = zstd.decompress(packed) if ref["flags"] & 1 else packed
        if len(raw) != ref["bytes"]:
            raise ValueError(f"Unexpected SCT length for {role}")
        variants = samples(raw, decoder)
        if variants:
            result.append({"name": name, "variants": variants})
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tables", type=Path, help="Current CN table directory")
    parser.add_argument("archive", type=Path, help="Archive root containing 报告 and 解出内容")
    parser.add_argument(
        "output", type=Path, nargs="?",
        default=Path("artifacts/battle/private/resources/combat-portraits.json"),
    )
    args = parser.parse_args()
    index = build(args.tables, args.archive.resolve())
    if not index:
        raise ValueError("No portrait templates found in the local archive")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    output = json.dumps(index, ensure_ascii=False, sort_keys=True, separators=(",", ":")) + "\n"
    args.output.write_text(output, encoding="utf-8", newline="\n")
    print(f"characters={len(index)} variants={sum(len(row['variants']) for row in index)}")


if __name__ == "__main__":
    main()
