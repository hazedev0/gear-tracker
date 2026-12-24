"""Monster names as the game shows them, per dungeon, from the level SWFs.

EntTypes.xml names a boss type ("DragonSea" -> "Sea Dragon"), but each dungeon's room script
renames the monsters it places (`this.am_Boss.displayName = "Meylour's Sacrifice"`), and that's
the name above the monster's head in game. This reads every Levels*.swf:

- SWF tags: which rooms each level (a_Level_*) places, through nested sprites.
- Room scripts (exported with FFDec): the cues' entity type (class ac_<EntName>, or a
  `characterName` set in the script) and their `displayName`.
- DevSettings.as: map name -> level class ("SRN_Mission3" -> LevelsSRN.swf/a_Level_SRNMission3Svar).

Writes:
- data/names.json: {dungeon map name: {wiki monster name: name shown in game}}, for the monsters
  in data/ents.json (Lieutenants, Mini Bosses and Bosses). A name the wiki uses for monsters of
  several ranks gets the rank added: "Priest of Krassnil (Boss)".
- data/dungeon_powers.json: {dungeon map name: {"normal"|"dread": {"boss": [...], "ranked": [...]}}}:
  "boss", the powers only that dungeon's boss(es) cast (no other monster placed in the level,
  minions included, and no player has them): the first one cast means the boss fight started.
  "ranked", the powers only its Lieutenants, Mini Bosses and Bosses cast: a monster that cast
  one and then disappears (ENT_DESTROY) was a kill worth counting, even when another player's
  game ran it.

The level SWFs are in the game's download cache (%LOCALAPPDATA%\\Microsoft\\Windows\\INetCache\\IE,
"Levels*[1].swf") once you've been to the zone, and on the game's site:
http://dungeonblitzr.theminesa.studio/p/<Version>/<Name>, with Version from
/p/cbp/masterFileList.xml.

    python tools/extract_names.py [--levels ../swf/levels] [--ffdec C:/Programming/Tera/FFDec/ffdec.jar]
"""

import argparse
import json
import re
import struct
import subprocess
import sys
import zlib
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import build_data  # noqa: E402
ROOT = HERE.parent.parent
DATA = HERE.parent / "data"


def swf_tags(data):
    """Yields (code, body) for the top-level tags of an uncompressed SWF body."""
    pos = 0
    while pos + 2 <= len(data):
        head = struct.unpack_from("<H", data, pos)[0]
        pos += 2
        code, length = head >> 6, head & 0x3F
        if length == 0x3F:
            length = struct.unpack_from("<I", data, pos)[0]
            pos += 4
        yield code, data[pos:pos + length]
        pos += length
        if code == 0:
            return


def read_swf(path):
    raw = path.read_bytes()
    sig = raw[:3]
    if sig == b"CWS":
        body = zlib.decompress(raw[8:])
    elif sig == b"FWS":
        body = raw[8:]
    else:
        raise ValueError(f"{path}: not an uncompressed or zlib SWF ({sig!r})")
    # skip the header: RECT (variable bits), frame rate, frame count
    nbits = body[0] >> 3
    rect_bytes = (5 + 4 * nbits + 7) // 8
    return body[rect_bytes + 4:]


def placed_ids(tags):
    """Character ids placed by PlaceObject2/3 in a tag list, once per placement."""
    out = []
    for code, b in tags:
        if code in (26, 70) and b:
            flags = b[0]
            if code == 26:
                pos = 3  # flags, depth
                if flags & 0x02:
                    out.append(struct.unpack_from("<H", b, pos)[0])
            else:
                flags2 = b[1]
                pos = 4  # flags, flags2, depth
                if flags & 0x08 or flags2 & 0x08:  # class name
                    if flags2 & 0x08 or (flags2 & 0x10 and flags & 0x02):
                        end = b.index(0, pos)
                        pos = end + 1
                if flags & 0x02:
                    out.append(struct.unpack_from("<H", b, pos)[0])
    return out


def level_rooms(path):
    """Level class name -> {a_Room_* class: Counter(monster cue type -> placements)}, through
    nested sprites. Cues are the ac_<EntName> symbols the rooms place."""
    children, symbols = {}, {}
    for code, b in swf_tags(read_swf(path)):
        if code == 39:  # DefineSprite: id, frame count, nested tags
            sid = struct.unpack_from("<H", b, 0)[0]
            children[sid] = placed_ids(swf_tags(b[4:]))
        elif code == 76:  # SymbolClass
            n = struct.unpack_from("<H", b, 0)[0]
            pos = 2
            for _ in range(n):
                cid = struct.unpack_from("<H", b, pos)[0]
                end = b.index(0, pos + 2)
                symbols[cid] = b[pos + 2:end].decode("utf-8", "replace")
                pos = end + 1
    by_name = {v: k for k, v in symbols.items()}
    out = {}
    for name, cid in by_name.items():
        if not name.startswith("a_Level_"):
            continue
        rooms = {}

        def walk(c, room, path=()):
            s = symbols.get(c, "")
            if s.startswith("ac_"):
                if room:
                    rooms[room][s[3:]] += 1
                return
            if c in path:
                return
            if s.startswith("a_Room_"):
                if s in rooms:
                    return  # a room placed twice is still one room
                room = s
                rooms[room] = Counter()
            for child in children.get(c, ()):
                walk(child, room, path + (c,))

        walk(cid, None)
        out[name] = rooms
    return out


STR = r'"((?:[^"\\]|\\.)*)"'


def unescape(s):
    return re.sub(r"\\(.)", r"\1", s)


def room_cues(script, known_types):
    """(entity types placed, [(entity type, shown name)] for the ones renamed, [(placed type,
    real type)] for cues a `characterName` turns into another type). A `characterName` that
    isn't a real entity type (some rooms have stale ones) leaves the placed type."""
    placed = dict(re.findall(r"public var (\w+):ac_(\w+);", script))
    types = dict(placed)
    for var, ent in re.findall(rf"this\.(\w+)\.characterName = {STR};", script):
        if unescape(ent) in known_types:
            types[var] = unescape(ent)
    out = []
    for var, shown in re.findall(rf"this\.(\w+)\.displayName = {STR};", script):
        if shown and var in types:
            out.append((types[var], unescape(shown)))
    swaps = [(placed[v], types[v]) for v in placed if types[v] != placed[v]]
    return set(types.values()), out, swaps


def level_classes(dev_settings):
    """Map name -> (swf name, level class), from DevSettings.as."""
    out = {}
    for key, value in re.findall(r'var_5\["\d+([^"]+)"\] = "([^"]+)";', dev_settings):
        swf, _, rest = value.partition("/")
        out[key] = (swf, rest.split()[0])
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--levels", type=Path, default=ROOT / "swf" / "levels", help="folder of Levels*.swf")
    ap.add_argument("--scripts", type=Path, default=ROOT / "swf" / "levels_dec", help="FFDec export cache")
    ap.add_argument("--dev-settings", type=Path, default=ROOT / "swf" / "decompiled" / "scripts" / "DevSettings.as")
    ap.add_argument("--ffdec", type=Path, default=Path("C:/Programming/Tera/FFDec/ffdec.jar"))
    args = ap.parse_args()

    ents = json.loads((DATA / "ents.json").read_text(encoding="utf-8"))
    classes = level_classes(args.dev_settings.read_text(encoding="utf-8"))
    all_types = build_data.all_ent_types()
    known_types = set(all_types)
    player_xml = build_data.ENT_TYPES.parent / "19_PlayerPowerTypes.xml"
    player_powers = set(re.findall(r'PowerName="([^"]+)"', player_xml.read_text(encoding="utf-8")))
    world = json.loads((DATA / "wiki" / "world.json").read_text(encoding="utf-8"))

    # The wiki has monsters of several ranks under some names ("Priest of Krassnil" is a boss, a
    # Lieutenant and a Mini Boss): those get the rank added, as the app does (data.rs monster_key).
    ranks = defaultdict(set)
    for m in world["monsters"]:
        if m["rank"] in build_data.GEAR_RANKS:
            ranks[m["n"]].add(m["rank"])
    shared = {n for n, r in ranks.items() if len(r) > 1}

    def monster_key(info):
        if info["n"] not in shared:
            return info["n"]
        return f'{info["n"]} ({"Mini Boss" if info["rank"] == "MiniBoss" else info["rank"]})'

    # (swf, level class) -> {wiki name: [shown names]}
    by_level = {}
    # (swf, level class) -> entity types placed
    placed_types = {}
    # (swf, level class) -> Counter(entity type -> how many the level places)
    counts = {}
    for swf in sorted(args.levels.glob("Levels*.swf")):
        zone = swf.stem[len("Levels"):]
        scripts = args.scripts / zone / "scripts"
        if not scripts.is_dir():
            print(f"exporting scripts from {swf.name}...")
            subprocess.run(["java", "-jar", str(args.ffdec), "-export", "script", str(args.scripts / zone), str(swf)],
                           check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        rooms = {}
        for f in scripts.glob("a_Room_*.as"):
            rooms[f.stem] = room_cues(f.read_text(encoding="utf-8", errors="replace"), known_types)
        for level, placed in level_rooms(swf).items():
            names = defaultdict(list)
            count = Counter()
            for room, cues in placed.items():
                cues = Counter(cues)
                for was, now in rooms.get(room, (set(), (), ()))[2]:
                    if cues[was] > 0:
                        cues[was] -= 1
                        cues[now] += 1
                count += cues
            counts[(swf.name, level)] = count
            placed_types[(swf.name, level)] = set(count) | set().union(*[rooms[r][0] for r in placed if r in rooms])
            for room in sorted(placed):
                for ent, shown in rooms.get(room, (set(), (), ()))[1]:
                    info = ents.get(ent)
                    if info and shown != info["n"] and shown not in names[monster_key(info)]:
                        names[monster_key(info)].append(shown)
            by_level[(swf.name, level)] = names

    out = {}
    for key, level in sorted(classes.items()):
        if key.endswith("Hard"):
            continue  # same level and names as the normal version
        names = by_level.get(level)
        if names:
            out[key] = {wiki: " & ".join(shown) for wiki, shown in sorted(names.items())}
    (DATA / "names.json").write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"names.json: {sum(map(len, out.values()))} names in {len(out)} maps")

    def powers(t):
        return set(all_types.get(t, {}).get("p", ()))

    # Which monsters are in a dungeon: the wiki's list (every rank, minions included) plus the
    # types the level's rooms place by name. The wiki names monsters by display name, which
    # several entity types can share: all of them count.
    types_named = defaultdict(set)
    for t, info in all_types.items():
        types_named[info["n"]].add(t)

    def wiki_types(name, dread):
        ts = types_named.get(name, set())
        return {t for t in ts if t.endswith("Hard") == dread} or ts

    def union(types):
        return set().union(*[powers(t) for t in types])

    dungeon_powers = {}
    for d in world["dungeons"]:
        here = [m for m in world["monsters"] if d["n"] in m["at"]]
        level = classes.get(d["key"])
        entry = {}
        for mode, dread in (("normal", False), ("dread", True)):
            by_rank = defaultdict(set)
            for m in here:
                by_rank[m["rank"]] |= wiki_types(m["n"], dread)
            for t in placed_types.get(level, ()):
                t = t + "Hard" if dread and t + "Hard" in all_types else t
                by_rank[all_types[t]["rank"] or "Minion"].add(t)
            bosses = by_rank["Boss"]
            ranked = bosses | by_rank["Lieutenant"] | by_rank["MiniBoss"]
            others = set().union(*[v for k, v in by_rank.items() if k not in build_data.GEAR_RANKS])
            entry[mode] = {
                "boss": sorted(union(bosses) - union(ranked - bosses) - union(others) - player_powers),
                "ranked": sorted(union(ranked) - union(others) - player_powers),
            }
        dungeon_powers[d["key"]] = entry
    (DATA / "dungeon_powers.json").write_text(json.dumps(dungeon_powers, indent=1) + "\n", encoding="utf-8")
    print(f"dungeon_powers.json: {len(dungeon_powers)} maps")

    # How many of each Lieutenant, Mini Boss and Boss a dungeon places, by wiki name (types that
    # share a name add up). The Dread version places the same. A boss's helpers can have its name
    # and rank but never drop anything (the Nightmare Dragon's 35 attack markers): they don't count
    # next to one that does.
    monster_counts = {}
    for key, level in sorted(classes.items()):
        if key.endswith("Hard") or level not in counts:
            continue
        by_name, looted = Counter(), Counter()
        for t, n in counts[level].items():
            info = all_types.get(t)
            if info and info["rank"] in build_data.GEAR_RANKS:
                by_name[monster_key(info)] += n
                if info["loot"]:
                    looted[monster_key(info)] += n
        by_name.update({name: n - by_name[name] for name, n in looted.items()})
        if by_name:
            monster_counts[key] = dict(sorted(by_name.items()))
    (DATA / "monster_counts.json").write_text(json.dumps(monster_counts, indent=1) + "\n", encoding="utf-8")
    print(f"monster_counts.json: {len(monster_counts)} maps")
    missing = sorted({s for s, _ in classes.values()} - {p.name for p in args.levels.glob("Levels*.swf")})
    if missing:
        print("level files not found (names there stay as EntTypes has them):", ", ".join(missing))


if __name__ == "__main__":
    main()
