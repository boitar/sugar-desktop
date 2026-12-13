"""Build a private card-title to source-combatant index from local CN tables."""

import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path


HANDS = {"CARD_ATK", "CARD_SKILL", "CARD_POWER"}
NATIVE = {"SORT_START", "SORT_UNIQUE"}
DECK_KEYS = tuple(
    f"{group}_{slot}_link_card_id"
    for group in ("start", "spark_card")
    for slot in range(1, 5)
)


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def records(directory, pattern):
    for path in sorted(directory.glob(pattern)):
        yield from read(path)


def array(field):
    return [item.strip() for item in field.strip("[]").split(",") if item.strip()]


def owner_index(cards, sparks, references, texts):
    # A flash variant has the parent's visible title when its own name is absent.
    # Follow the table's explicit parent edges only. Child cards can be generated
    # during play while inheriting their parent's illustration.
    parents = defaultdict(set)
    for row in sparks:
        parents[row["change_link_card_id"]].add(row["link_card_id"])

    groups = defaultdict(set)
    for identity, card in cards.items():
        category = card["card_category"]
        if category not in HANDS:
            continue
        title_sources = {identity} if card["name"] != "none" else parents[identity]
        evidence = set(references.get(identity, ()))
        if parents[identity]:
            for parent in parents[identity]:
                evidence.update(references.get(parent) or {None})

        # This records the card's source character. An unrelated or ambiguous
        # entry sharing the title blocks assignment.
        if card["sort"] not in NATIVE or card["require_owner_flag"] != "YES":
            evidence = {None}
        elif not evidence:
            evidence = {None}
        for source in title_sources:
            parent = cards.get(source)
            title = texts.get(parent["name"], "").strip() if parent else ""
            if title:
                groups[(category, title)].update(evidence)

    return {
        hashlib.sha256(f"{category}\0{title}".encode("utf-8")).hexdigest(): next(iter(owners))
        for (category, title), owners in groups.items()
        if len(owners) == 1 and None not in owners
    }


def build(current, archive):
    db = current / "db"
    archive_db = archive / "卡牌配置" / "db"
    texts = read(current / "text" / "zhs" / "text.json")
    archived_texts = {
        row["id"]: row["text"]
        for row in read(archive / "资源" / "text" / "zhs" / "text.json")
    }
    characters = {
        row["id"]: row
        for row in read(archive_db / "char_base@char_base.json")
        if row["char_type"] == "CHAR_COMBATANT"
    }

    def character(role):
        known = characters.get(role)
        key = known["name"] if known else f"char_base@name@{role}"
        return archived_texts.get(key, "").strip() or None

    references = defaultdict(set)
    for row in read(archive_db / "char_base@char_combatant.json"):
        role = row["id"]
        if characters.get(role, {}).get("char_use_playable") != "YES":
            continue
        name = character(role)
        if name is not None:
            for key in DECK_KEYS:
                references[row[key]].add(name)
    for row in read(db / "chaos_assault@combatant_select.json"):
        role = row["group"]
        name = character(role)
        if name is not None:
            for key in ("fixed_link_card_id", "random_link_card_id"):
                for card in array(row[key]):
                    # The selectable reward pool can contain externally assigned
                    # cards. Require the explicit group link and matching role ID.
                    if card.startswith(f"c_{role}_"):
                        references[card].add(name)

    cards = {row["id"]: row for row in records(db, "card(*)@card.json")}
    return owner_index(cards, records(db, "card(*)@card_r_spark.json"), references, texts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tables", type=Path, help="Current CN table directory with db and text/zhs")
    parser.add_argument("archive", type=Path, help="Extracted archive containing 卡牌配置 and 资源")
    parser.add_argument(
        "output", type=Path, nargs="?",
        default=Path("artifacts/battle/private/resources/combat-owners.json"),
    )
    args = parser.parse_args()
    index = build(args.tables, args.archive)
    if not index:
        raise ValueError("No card owners matched. Check the two CN table directories.")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    output = json.dumps(index, ensure_ascii=False, sort_keys=True, indent=2) + "\n"
    args.output.write_text(output, encoding="utf-8", newline="\n")
    print(f"cards={len(index)} characters={len(set(index.values()))}")


if __name__ == "__main__":
    main()
