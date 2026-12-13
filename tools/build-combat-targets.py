"""Build private, offline scope and tactical hint indices from CN tables."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path


TARGETS = {
    "TARGET_SELECTED_MONSTER": "enemy",
    "TARGET_SELECTED_WITH_SPLASH": "splash",
    "TARGET_ALL_MONSTER": "all_enemies",
    # SELECTED_MONSTER_AUTO_RANDOM lacks evidence of manual targeting behavior.
    "TARGET_RANDOM_MONSTER": "auto_enemy",
    "TARGET_MOST_MAX_HP_MONSTER": "auto_enemy",
    "TARGET_NONE": "no_manual_target",
}


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def effects_hint(row, effects):
    """Use only immediate unconditional effects with positive amounts."""
    classes = set()
    for key in row["link_skill_eff_id"].strip("[]").split(","):
        effect = effects.get(key)
        if not effect or (
            effect["operation"] != "OPERATION_ACTIVE"
            or effect["run_pct"] != "100"
            or effect["run_check_opt"] != "none"
            or effect["eff_link_condition_id"] != "none"
            or effect["eff_value_type_1"] != "VALUE_COMMON"
            or effect["eff_value_math_sign"] not in {"MATHSIGN_NONE", "MATHSIGN_ADD"}
            or not effect["eff_value"].isdigit()
            or int(effect["eff_value"]) <= 0
        ):
            continue
        kind = effect["eff"]
        if kind == "SKILL_EFF_DMG" and row["target_for_ui"] == "TARGET_ALL_MONSTER":
            classes.add("area_attack")
        if kind in {"SKILL_EFF_CURE", "SKILL_EFF_SHIELD", "SKILL_EFF_ENERGY_CHANGE"} and (
            effect["target_unit_type"] in {"TARGET_UNIT_USER", "TARGET_UNIT_CASTER"}
        ):
            classes.add({
                "SKILL_EFF_CURE": "heal",
                "SKILL_EFF_SHIELD": "shield",
                "SKILL_EFF_ENERGY_CHANGE": "recover_ap",
            }[kind])
        if kind == "SKILL_EFF_CARD_DRAW" and effect["eff_card_place"] in {
            "CARD_PLACE_NONE",
            "CARD_PLACE_HAND",
        }:
            classes.add("draw")
    if {"heal", "recover_ap"} <= classes:
        return "heal_and_recover"
    return next((role for role in ("recover_ap", "heal", "shield", "area_attack", "draw")
                 if role in classes), None)


def build(root):
    texts = read(root / "text/zhs/text.json")
    db = root / "db"
    cards = {
        row["id"]: row
        for path in sorted(db.glob("card(*)@card.json"))
        for row in read(path)
    }
    # Unnamed flash variants inherit the visible title, but can change its target.
    parents = defaultdict(set)
    for path in sorted(db.glob("card(*)@card_r_spark.json")):
        for row in read(path):
            parents[row["change_link_card_id"]].add(row["link_card_id"])
    groups = defaultdict(set)
    tactic_groups = defaultdict(set)
    effects = {
        row["id"]: row
        for path in sorted(db.glob("card(*)@skill_eff.json"))
        for row in read(path)
    }
    for key, row in cards.items():
        sources = [key] if row["name"] != "none" else parents[key]
        for source in sources:
            name = texts.get(cards.get(source, {}).get("name"), "").strip()
            if name:
                digest = hashlib.sha256(name.encode("utf-8")).hexdigest()
                groups[digest].add(TARGETS.get(row["target_for_ui"]))
                category = row["card_category"]
                if category in {"CARD_ATK", "CARD_SKILL", "CARD_POWER"}:
                    key = f"{category}\0{name}".encode("utf-8")
                    tactic_groups[hashlib.sha256(key).hexdigest()].add(effects_hint(row, effects))
    hints = {
        digest: next(iter(values))
        for digest, values in groups.items()
        if len(values) == 1 and None not in values
    }
    if not hints:
        raise ValueError("No usable targets found. Check the input table directory.")
    tactics = {
        digest: next(iter(values))
        for digest, values in tactic_groups.items()
        if len(values) == 1 and None not in values
    }
    return hints, tactics, len(groups) - len(hints)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tables", type=Path, help="Root containing db and text/zhs")
    parser.add_argument(
        "output", type=Path, nargs="?",
        default=Path("artifacts/battle/private/resources/combat-targets.json"),
    )
    args = parser.parse_args()
    hints, tactics, excluded = build(args.tables)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(hints, sort_keys=True, indent=2) + "\n", encoding="utf-8")
    args.output.with_name("combat-tactics.json").write_text(
        json.dumps(tactics, sort_keys=True, indent=2) + "\n", encoding="utf-8"
    )
    print(f"kept={len(hints)} excluded={excluded} categories={dict(Counter(hints.values()))}")
    print(f"tactical={len(tactics)} categories={dict(Counter(tactics.values()))}")


if __name__ == "__main__":
    main()
