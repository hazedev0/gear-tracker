"""Build the gear tracker's bundled game data in gear-tracker/data/.

- data/wiki/{equipment,world,statistics}.json: a snapshot of the wiki's data
  (https://dungeonblitzr.theminesa.studio/wiki/data/). The app downloads fresh copies from
  this repo's data/wiki on GitHub (kept current by the wiki-sync workflow) and starts from these.
- data/ents.json: monster type names as the game sends them (e.g. "GoblinBoss2", "GoblinBoss2Hard")
  -> display name as the wiki writes it ("Tak-Ogg") and rank, for every Lieutenant, Mini Boss
  and Boss. Read from EntTypes.xml (unpacked from Login.swz, see the project README). Some bosses
  get their attacks only from their room's script (`this.am_Boss.SetMelee("SandWormMeleeL")`):
  those are read from the level scripts tools/extract_names.py exports (swf/levels_dec), when
  that folder is there.
- data/charms.json: charm id -> name, Gear Find ("ItemDrop"), Gold Find ("GoldDrop"),
  CharmSize and PrimaryType ("Undead;Trog" for a few), from 03_CharmTypes.xml.
- data/pets.json: pet id -> name, whether it gives Gear Find / Gold Find, and its ClassType (the
  "Lockbox01" and "SigilLegendary01" legendaries give an extra bonus in the active slot), from
  17_PetTypes.xml.
- data/potions.json: potion id -> name and the Gear / Gold Find it adds, from 02_ConsumableTypes.xml.
- data/levels.json: map name -> the name players see ("SwampRoadNorthHard" -> "Dread Black Rose
  Mire"), from 07_LevelTypes.xml.
- data/powers.json: power id -> name, from the Monster/PlayerPowerTypes files; with the powers
  listed per monster in ents.json, this tells which monster died from what it cast.

Usage:
    python tools/build_data.py                 # download the wiki data
    python tools/build_data.py --wiki-dir DIR  # use already downloaded JSON files instead
    python tools/build_data.py --wiki-only     # only refresh data/wiki (no game files needed;
                                               # the daily GitHub workflow runs this)
"""

import argparse
import json
import re
import shutil
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE.parent / "data"
ENT_TYPES = HERE.parent.parent / "swf" / "data" / "EntTypes.xml"
LEVEL_SCRIPTS = HERE.parent.parent / "swf" / "levels_dec"
WIKI = "https://dungeonblitzr.theminesa.studio/wiki/data/"
WIKI_FILES = ("equipment", "world", "statistics")
GEAR_RANKS = {"Lieutenant", "MiniBoss", "Boss"}


def tag(body, name):
    m = re.search(rf"<{name}>([^<]*)</{name}>", body)
    return m.group(1).strip() if m else None


def all_ent_types():
    """Every EntType: name -> {"n": display name, "rank": EntRank, "p": powers, "loot": whether it
    can drop anything}, parents resolved."""
    src = ENT_TYPES.read_text(encoding="utf-8")
    raw = {}
    for m in re.finditer(r'<EntType EntName="([^"]+)"([^>]*)>(.*?)</EntType>', src, re.S):
        name, attrs, body = m.groups()
        parent = re.search(r'parent="([^"]+)"', attrs)
        raw[name] = {
            "parent": parent.group(1) if parent else None,
            "n": tag(body, "DisplayName"),
            "rank": tag(body, "EntRank"),
            "RewardClass": tag(body, "RewardClass"),
            "MeleePower": tag(body, "MeleePower"),
            "RangedPower": tag(body, "RangedPower"),
            "Powers": tag(body, "Powers"),
        }

    def resolve(name, field, seen=()):
        e = raw.get(name)
        if not e or name in seen:
            return None
        return e[field] if e[field] else (resolve(e["parent"], field, seen + (name,)) if e["parent"] else None)

    out = {}
    for name in raw:
        # The powers it can cast: the tracker recognises which monster died by what it cast.
        powers = set()
        for field in ("MeleePower", "RangedPower", "Powers"):
            powers |= {p.strip() for p in (resolve(name, field) or "").split(",") if p.strip()}
        out[name] = {"n": resolve(name, "n") or name, "rank": resolve(name, "rank"), "p": sorted(powers),
                     "loot": resolve(name, "RewardClass") != "NoLoot"}
    for name, powers in script_powers(set(raw)).items():
        for t in (name, name + "Hard"):
            if t in out:
                out[t]["p"] = sorted(set(out[t]["p"]) | powers)
    return out


def script_powers(known_types, scripts=LEVEL_SCRIPTS):
    """Entity type -> powers its room scripts give it (SetMelee / SetRanged / SetPowers), from the
    level scripts exported with FFDec. The Sand Leviathan's EntType has no powers at all: the
    room hands them over when it comes up out of the sand."""
    out = {}
    if not scripts.is_dir():
        print(f"note: {scripts} not found, so powers given by room scripts are left out")
        return out
    for f in sorted(scripts.glob("*/scripts/**/a_Room_*.as")):
        src = f.read_text(encoding="utf-8", errors="replace")
        types = dict(re.findall(r"public var (\w+):ac_(\w+);", src))
        for var, ent in re.findall(r'this\.(\w+)\.characterName = "([^"]+)";', src):
            if ent in known_types:
                types[var] = ent
        for var, args in re.findall(r"this\.(\w+)\.Set(?:Melee|Ranged|Powers?)\(([^)]*)\)", src):
            names = {p.strip() for a in re.findall(r'"([^"]*)"', args) for p in a.split(",") if p.strip()}
            if var in types and names:
                out.setdefault(types[var], set()).update(names)
    return out


def build_ents():
    return {k: {f: v[f] for f in ("n", "rank", "p")} for k, v in all_ent_types().items() if v["rank"] in GEAR_RANKS}


def build_levels():
    """Map name the game uses -> the name players see, from 07_LevelTypes.xml."""
    src = (ENT_TYPES.parent / "07_LevelTypes.xml").read_text(encoding="utf-8")
    levels = {}
    for name, body in re.findall(r'<LevelType LevelName="([^"]+)"[^>]*>(.*?)</LevelType>', src, re.S):
        shown = tag(body, "DisplayName")
        if shown:
            levels[name] = shown
    return levels


def build_powers():
    """PowerID -> PowerName, monster and player powers (one id space)."""
    powers = {}
    for f in ("14_MonsterPowerTypes.xml", "19_PlayerPowerTypes.xml"):
        src = (ENT_TYPES.parent / f).read_text(encoding="utf-8")
        for name, body in re.findall(r'<Power PowerName="([^"]+)"[^>]*>(.*?)</Power>', src, re.S):
            pid = tag(body, "PowerID")
            if pid and pid != "0":
                powers[pid] = name
    return powers


def build_charms():
    """CharmID -> name, ItemDrop and GoldDrop (Gear / Gold Find as fractions, 0.02 = +2%)."""
    src = (ENT_TYPES.parent / "03_CharmTypes.xml").read_text(encoding="utf-8")
    charms = {}
    for body in re.findall(r"<CharmType[^>]*>(.*?)</CharmType>", src, re.S):
        cid = tag(body, "CharmID")
        if cid and cid != "0":
            charms[cid] = {
                "n": tag(body, "DisplayName"),
                "gf": float(tag(body, "ItemDrop") or 0),
                "gold": float(tag(body, "GoldDrop") or 0),
                "size": int(tag(body, "CharmSize") or 0),
                "t": tag(body, "PrimaryType") or "",
            }
    return charms


def build_pets():
    """PetID -> name, ItemFind / GoldFind flags and ClassType, from 17_PetTypes.xml."""
    src = (ENT_TYPES.parent / "17_PetTypes.xml").read_text(encoding="utf-8")
    pets = {}
    for body in re.findall(r"<PetType[^>]*>(.*?)</PetType>", src, re.S):
        pid = tag(body, "PetID")
        if pid and pid != "0":
            pets[pid] = {
                "n": tag(body, "DisplayName"),
                "gf": (tag(body, "ItemFind") or "").lower() == "true",
                "gold": (tag(body, "GoldFind") or "").lower() == "true",
                "cls": tag(body, "ClassType") or "",
            }
    return pets


def build_potions():
    """ConsumableID -> name and the Gear / Gold Find it adds, for potions that add either."""
    src = (ENT_TYPES.parent / "02_ConsumableTypes.xml").read_text(encoding="utf-8")
    potions = {}
    for body in re.findall(r"<ConsumableType[^>]*>(.*?)</ConsumableType>", src, re.S):
        cid = tag(body, "ConsumableID")
        gf, gold = float(tag(body, "GearFind") or 0), float(tag(body, "GoldFind") or 0)
        if cid and cid != "0" and (gf or gold):
            potions[cid] = {"n": tag(body, "DisplayName"), "gf": gf, "gold": gold}
    return potions


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--wiki-dir", type=Path, help="folder holding equipment.json, world.json, statistics.json")
    ap.add_argument("--wiki-only", action="store_true",
                    help="only refresh data/wiki, not the files made from the game's XML")
    args = ap.parse_args()

    (OUT / "wiki").mkdir(parents=True, exist_ok=True)
    for name in WIKI_FILES:
        dest = OUT / "wiki" / f"{name}.json"
        if args.wiki_dir:
            src = args.wiki_dir / f"{name}.json"
            if src.resolve() != dest.resolve():  # --wiki-dir data/wiki just rebuilds the rest
                shutil.copyfile(src, dest)
        else:
            req = urllib.request.Request(WIKI + f"{name}.json", headers={"User-Agent": "dbt-gear-tracker"})
            with urllib.request.urlopen(req, timeout=30) as r:
                dest.write_bytes(r.read())
        json.loads(dest.read_text(encoding="utf-8"))  # must be valid
        print(f"wrote {dest}")
    if args.wiki_only:
        return

    ents = build_ents()
    dest = OUT / "ents.json"
    dest.write_text(json.dumps(ents, indent=0, sort_keys=True, ensure_ascii=False), encoding="utf-8")
    print(f"wrote {dest} ({len(ents)} gear-dropping monster types)")

    charms = build_charms()
    dest = OUT / "charms.json"
    dest.write_text(json.dumps(charms, indent=0, sort_keys=True, ensure_ascii=False), encoding="utf-8")
    print(f"wrote {dest} ({len(charms)} charms, {sum(1 for c in charms.values() if c['gf'])} with Gear Find)")

    pets = build_pets()
    dest = OUT / "pets.json"
    dest.write_text(json.dumps(pets, indent=0, sort_keys=True, ensure_ascii=False), encoding="utf-8")
    print(f"wrote {dest} ({len(pets)} pets)")

    potions = build_potions()
    dest = OUT / "potions.json"
    dest.write_text(json.dumps(potions, indent=0, sort_keys=True, ensure_ascii=False), encoding="utf-8")
    print(f"wrote {dest} ({len(potions)} potions)")

    levels = build_levels()
    dest = OUT / "levels.json"
    dest.write_text(json.dumps(levels, indent=0, sort_keys=True, ensure_ascii=False), encoding="utf-8")
    print(f"wrote {dest} ({len(levels)} map names)")

    powers = build_powers()
    dest = OUT / "powers.json"
    dest.write_text(json.dumps(powers, indent=0, sort_keys=True, ensure_ascii=False), encoding="utf-8")
    print(f"wrote {dest} ({len(powers)} powers)")


if __name__ == "__main__":
    main()
