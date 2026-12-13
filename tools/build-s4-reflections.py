"""Build the private CN event index from the local text and reward tables. No pictures required."""
import argparse
import csv
import json
from pathlib import Path


def cn_rows(directory, filename):
    with (directory / filename).open(encoding="utf-8-sig") as source:
        yield from (r for r in csv.DictReader(source) if r["语言"] == "zh-CN")


def build(base):
    db = base / "分类数据库/01_事件与分支"
    text = json.loads((base / "zh-CN/表/text/zhs/text.json").read_text(encoding="utf-8-sig"))
    options = {}
    for row in cn_rows(db, "事件选项.csv"):
        if row["阶段ID"].startswith("uk_e03_s01_") and row["选项文字"]:
            options.setdefault(row["阶段ID"], []).append(row)
    rewards = {}
    for row in cn_rows(db, "奖励引用.csv"):
        rewards.setdefault(row["效果ID"], []).append(row["奖励引用"])
    kinds = {"explo": "探寻", "poss": "占有", "control": "控制", "survival": "生存"}
    result = {}
    for stage, rows in sorted(options.items()):
        rows.sort(key=lambda r: int(r["配置顺序"]))
        title = text["encounter@name@" + stage]
        if (title in result or [r["选项文字"] for r in rows] != ["接纳欲望", "被欲望裹挟", "打起精神"]
                or [r["选项ID"] for r in rows] != [f"{stage}_s{i}" for i in range(1, 4)]):
            raise ValueError(f"Check name or choice order for {stage}")
        first, second, third = [rewards.get(r["成功效果ID"], []) for r in rows]
        if len(first) != 1 or second != ["get_ran_des_card_all"] or third:
            raise ValueError(f"Check reward references for {stage}")
        result[title] = [stage, kinds[first[0].removeprefix("get_ran_des_card_")]]
    if len(result) < 15:
        raise ValueError("Incomplete S4 text tables")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tables", type=Path)
    parser.add_argument("catalog_dir", type=Path)
    args = parser.parse_args()
    data = build(args.tables)
    (args.catalog_dir / "s4-reflections.json").write_text(
        json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"{len(data)} S4 reflection events")
