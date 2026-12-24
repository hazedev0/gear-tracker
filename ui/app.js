// Main window: now / builds / farm planner / luck & stats / settings.

const S = {
  tab: "now",
  ov: null, // overview
  drawnEvent: undefined, // whether a gear event was on when the tab was last drawn
  char: null, // selected character name
  buildId: null,
  buildsClass: undefined, // class the Builds list was last drawn for
  openClasses: new Set(), // other classes unfolded in the Builds list
  playing: undefined, // character the game was last seen playing
  plan: { zone: "", q: "" }, // Farm planner filters
  importMsg: null, // what the last build import said
  planData: null,
  gear: {}, // class -> rows (refetched on change)
  filter: null, // set from FILTER_DEFAULTS below
};

const FILTER_DEFAULTS = { q: "", slot: "", rarity: "", stat: "", ability: "", bonus: "", effect: "", dungeon: "", mob: "", hideOwned: false, onlyDrops: true };
S.filter = { ...FILTER_DEFAULTS };

const $ = (sel) => document.querySelector(sel);
const CLASSES = ["Paladin", "Rogue", "Mage"];

function gfSource(c) {
  if (c.gear_find_source === "game") return "As the game reported it on your last kill.";
  return "Estimated from worn charms, runes, pets and potions. Kill a Lieutenant or boss for the real value.";
}

/** A "?" that shows `text` on hover. */
function helpHtml(text) {
  return `<span class="help" title="${esc(text)}">?</span>`;
}

function selectedChar() {
  if (!S.ov) return null;
  return S.ov.characters.find((c) => c.name === S.char) || null;
}

// ------------------------------------------------------------------ shared rendering

function dungeonViewHtml(v) {
  if (!v) return "";
  const head = `<div class="toolbar"><h3 style="margin:0">${esc(v.name)}</h3>
    ${v.dread ? '<span class="badge dread">Dread</span>' : ""}
    <span class="badge">Lv ${v.level}</span>
    <span class="badge">${v.clears} clear${v.clears === 1 ? "" : "s"}</span>
    <span class="badge">Gear Find ${gf(v.gear_find)}</span>
    ${oddsToggleHtml(S.ov.settings.odds_per_run)}
    ${showToggleHtml(v.show)}
    </div>`;
  const mons = v.monsters.filter((m) => m.pieces.length);
  if (!mons.length) return head + `<div class="empty">${emptyText(v.show)}</div>`;
  return head + mons.map((m) => `
    <div class="panel dungeon">
      <header><h3>${esc(m.name)}</h3><span class="badge">${esc(RANK[m.rank] || m.rank)}</span>
        <span class="muted small">${countText(m)}${m.kills} killed</span></header>
      <table><thead><tr><th>Piece</th><th>Slot</th><th class="num">${S.ov.settings.odds_per_run ? "Per run" : "Per kill"}</th><th>Builds</th><th>Expected vs got</th></tr></thead><tbody>
      ${m.pieces.map((p) => `<tr class="${p.owned ? "is-owned" : ""}">
        <td>${gearName(p.name, p.rarity)}${p.owned ? ' <span class="badge owned">owned</span>' : ""}</td><td class="muted">${esc(p.slot)}</td>
        <td class="num" title="${oneIn(chanceOf(p, S.ov.settings.odds_per_run))}">${oddsHtml(chanceOf(p, S.ov.settings.odds_per_run))}</td>
        <td>${p.wanted_by.map((b) => `<span class="badge want">${esc(b)}</span>`).join(" ")}</td>
        <td class="small">${luckText(p.dropped, p.expected, p.luck)}</td></tr>`).join("")}
      </tbody></table>
    </div>`).join("");
}

function noticeHtml(n) {
  if (n.kind === "Drop") {
    const builds = n.wanted_by.length ? ` for <b>${n.wanted_by.map(esc).join(", ")}</b>` : "";
    return `<div class="alert ${n.wanted_by.length ? "warn" : ""}">Dropped: ${gearName(n.name, n.rarity)}${builds}${n.owned ? ' <span class="badge owned">already owned</span>' : ""}</div>`;
  }
  if (n.kind === "Kill") {
    const what = (RANK[n.rank] || n.rank || "monster").toLowerCase();
    return `<div class="alert">The tracker didn't recognise a ${esc(what)} you killed. <button class="link" data-report title="Opens the logs folder and the Report a problem page: attach today's log to the report.">Report it</button></div>`;
  }
  return "";
}

// Build pieces a game data update changed, until "Got it".
function gearChangesHtml() {
  const list = S.ov.gear_changes || [];
  if (!list.length) return "";
  return `<div class="alert warn changes"><b>The game data changed ${list.length} piece${list.length === 1 ? "" : "s"} in your builds.</b>
    Check whether you still want ${list.length === 1 ? "it" : "them"}. <button class="link" data-dismiss-changes>Got it</button>
    <ul>${list.map((c) => `<li>${gearName(c.name, c.rarity)} <span class="muted small">in ${esc(c.builds.join(", "))}</span>
      <ul>${c.changes.map((x) => `<li class="small">${esc(x)}</li>`).join("")}</ul></li>`).join("")}</ul></div>`;
}

function bindGearChanges(root) {
  root.querySelector("[data-dismiss-changes]")?.addEventListener("click", () => invoke("dismiss_gear_changes"));
}

// ------------------------------------------------------------------ tabs

function renderNow() {
  const o = S.ov;
  const c = selectedChar();
  const st = o.status;
  let html = gearChangesHtml();
  if (!st.npcap_installed) {
    html += `<div class="alert warn">Npcap isn't installed. The tracker needs it to read the game's traffic: get it from <b>npcap.com</b>, then restart.</div>`;
  } else if (st.error) {
    html += `<div class="alert warn" title="${esc(st.error_detail || "")}">${esc(st.error)} <button class="link" id="retry">Retry</button></div>`;
  }
  if (st.data_error) html += `<div class="alert warn" title="${esc(st.data_error_detail || "")}">${esc(st.data_error)}</div>`;
  if (!c) {
    html += `<div class="panel"><h2>Waiting for the game</h2>
      <p>Log in, or change map if you're already playing. The tracker reads your character, inventory and gear when a map loads.</p>
      <p class="muted small">It only listens to the game's own traffic. It never sends anything to the game or changes it.</p></div>`;
    $("#tab-now").innerHTML = html;
    $("#retry")?.addEventListener("click", () => invoke("restart_capture"));
    bindGearChanges($("#tab-now"));
    return;
  }
  const playing = o.character === c.name;
  if (!c.inventory_synced) {
    html += `<div class="alert warn" title="The game only sends the full inventory at login.">Inventory not read: relog to sync.</div>`;
  }
  html += `<div class="cards" style="margin-bottom:16px">
    <div class="card"><div class="muted small">Character</div><div class="big">${esc(c.name)}</div><div class="muted">${esc(c.class)} · level ${c.level} · ${playing ? '<span class="good">online</span>' : '<span class="bad">offline</span>'}</div></div>
    <div class="card"><div class="muted small">Legendary gear owned ${helpHtml(`${esc(c.class)} Legendaries owned, of every one in the game. ` + (c.inventory_synced ? `Inventory read ${timeText(c.inventory_synced)}.` : "Relog to read the whole inventory."))}</div>
      <div class="big">${c.legendary_owned}<span class="muted" style="font-size:15px">/${c.legendary_total}</span> <span class="r-L" style="font-size:15px">${(c.legendary_total ? (c.legendary_owned / c.legendary_total) * 100 : 0).toFixed(2)}%</span></div></div>
    <div class="card"><div class="muted small">Gear Find ${helpHtml(gfSource(c))}</div><div class="big">${gf(c.gear_find)}</div></div>
    <div class="card"><div class="muted small">Gold Find ${helpHtml("From worn charms, runes, pets and potions.")}</div><div class="big">${gf(c.gold_find)}</div></div>
    <div class="card"><div class="muted small">Where</div><div class="big">${esc(o.dungeon ? o.dungeon.name : o.map_name || "—")}</div><div class="muted">${o.dungeon ? (o.dungeon.dread ? "Dread dungeon" : "Dungeon") : "not in a dungeon"}</div></div>
  </div>`;
  if (o.dungeon && playing) html += `<h2>In this dungeon</h2>` + riftNoteHtml(o.dungeon) + eventNoteHtml(c) + adviceHtml(o.advice) + dungeonViewHtml(o.dungeon);
  if (o.recent.length) html += `<h2 style="margin-top:16px">Recent</h2>` + o.recent.slice().reverse().map(noticeHtml).join("");
  $("#tab-now").innerHTML = html;
  $("#retry")?.addEventListener("click", () => invoke("restart_capture"));
  document.querySelectorAll("#tab-now [data-report]").forEach((b) => b.addEventListener("click", () => {
    invoke("open_logs");
    invoke("open_page", { page: "issues" });
  }));
  bindGearChanges($("#tab-now"));
}

async function gearRows(cls) {
  if (!S.gear[cls]) S.gear[cls] = await invoke("gear_list", { class: cls, character: S.char });
  return S.gear[cls];
}

function bestSource(row) {
  let best = null;
  for (const s of row.sources) for (const m of s.monsters) if (m.drops && (!best || m.chance > best.m.chance)) best = { s, m };
  if (best) return `<b>${esc(best.s.dungeon)}</b>${best.s.dread ? " (Dread)" : ""} · ${esc(best.m.name)}${best.m.chance > 0 ? ` · ${oddsHtml(best.m.chance)}/kill` : ""}`;
  if (row.sources.length) return esc(row.sources.map((s) => s.dungeon + (s.dread ? " (Dread)" : "")).join(", "));
  return "not from monsters (trove, vendor, crafting…)";
}

/** A build's discipline icon in the build list (none when it has no discipline). */
function buildDisc(b) {
  const d = (S.ov.disciplines || []).find((x) => x.key === b.discipline);
  return d ? disciplineIcon(d, "dicon small") : "";
}

// ------------------------------------------------------------------ build share codes

// "DBGT1." then the build as compact JSON in URL-safe base64: name, class, discipline, pieces
// and "any piece like this" wishes. No character: that's the sharer's own.
// (Wishes go as arrays in WISH_KEYS order: changing that order needs a new prefix.)
const SHARE_PREFIX = "DBGT1.";

function shareCode(b) {
  const o = { n: b.name, c: b.class };
  if (b.discipline) o.d = b.discipline;
  if (b.items.length) o.i = b.items;
  if ((b.wishes || []).length) o.w = b.wishes.map((w) => WISH_KEYS.map((k) => w[k] || ""));
  let bin = "";
  new TextEncoder().encode(JSON.stringify(o)).forEach((x) => { bin += String.fromCharCode(x); });
  return SHARE_PREFIX + btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/** The build in a share code, as the import_build command takes it; throws when it isn't one. */
function readShareCode(code) {
  code = (code || "").replace(/\s+/g, "");
  if (!code.startsWith(SHARE_PREFIX) || code.length > 8000) throw new Error("not a build code");
  let s = code.slice(SHARE_PREFIX.length).replace(/-/g, "+").replace(/_/g, "/");
  while (s.length % 4) s += "=";
  const bin = atob(s);
  const o = JSON.parse(new TextDecoder().decode(Uint8Array.from(bin, (ch) => ch.charCodeAt(0))));
  if (!o || typeof o.c !== "string" || (o.i && !Array.isArray(o.i)) || (o.w && !Array.isArray(o.w))) throw new Error("not a build code");
  return {
    name: String(o.n || ""),
    class: o.c,
    discipline: o.d || null,
    items: (o.i || []).map(String),
    wishes: (o.w || []).filter(Array.isArray).map((a) => Object.fromEntries(WISH_KEYS.map((k, i) => [k, String(a[i] || "")]))),
  };
}

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
  } catch (e) {
    const t = document.createElement("textarea");
    t.value = text;
    document.body.appendChild(t);
    t.select();
    document.execCommand("copy");
    t.remove();
  }
}

async function renderBuilds() {
  const o = S.ov;
  const c = selectedChar();
  const builds = o.builds;
  const cur = c ? c.class : null;
  // A switch to a character of another class opens that class's first build.
  if (cur !== S.buildsClass) {
    S.buildsClass = cur;
    if (cur && builds.some((b) => b.class === cur)) S.buildId = null;
  }
  if (S.buildId && !builds.find((b) => b.id === S.buildId)) S.buildId = null;
  if (!S.buildId && builds.length) S.buildId = (builds.find((b) => !c || b.class === c.class) || builds[0]).id;
  const build = builds.find((b) => b.id === S.buildId);

  // The class being played first, open; the other classes after it, folded until clicked.
  const order = cur ? [cur, ...CLASSES.filter((x) => x !== cur)] : CLASSES;
  const list = order.map((cls) => {
    const bs = builds.filter((b) => b.class === cls);
    if (!bs.length) return "";
    const rows = bs.map((b) =>
      `<button data-build="${b.id}" class="${b.id === S.buildId ? "active" : ""}"><span>${buildDisc(b)}${esc(b.name)}</span><span class="muted small">${b.items.length + (b.wishes || []).length}</span></button>`).join("");
    if (!cur || cls === cur) return `<div class="muted small" style="margin:8px 0 2px">${cls}</div>` + rows;
    const open = S.openClasses.has(cls);
    return `<button class="cls-head" data-open-class="${cls}">${open ? "▾" : "▸"} ${cls} (${bs.length})</button>` + (open ? rows : "");
  }).join("");

  let right = `<div class="panel empty">Make a build on the left, then add the gear it needs.</div>`;
  if (build) {
    const rows = await gearRows(build.class);
    const byRef = new Map(rows.map((r) => [r.gear, r]));
    const items = build.items.map((g) => byRef.get(g)).filter(Boolean);
    const owned = items.filter((r) => r.owned).length;
    const chars = o.characters.filter((x) => x.class === build.class);
    right = `<div class="panel stack">
      <div class="toolbar" style="margin:0">
        <input id="bName" maxlength="40" value="${esc(build.name)}" style="font-weight:600;min-width:200px" />
        <span class="badge">${esc(build.class)}</span>
        <select id="bChar"><option value="">Any ${esc(build.class)}</option>${chars.map((x) => `<option ${build.character === x.name ? "selected" : ""}>${esc(x.name)}</option>`).join("")}</select>
        <select id="bDisc" title="The discipline this build is for: its switch at the top shows or hides its pieces. Builds with none always show."><option value="">Any discipline</option>${disciplinesOf(o, build.class).map((d) => `<option value="${esc(d.key)}" ${build.discipline === d.key ? "selected" : ""}>${esc(d.name)}</option>`).join("")}</select>
        <span class="grow"></span>
        <button id="bShare" title="Copies a code for this build to the clipboard. Anyone can paste it into Import build to get the same build.">Share</button>
        <button class="danger" id="bDelete">Delete</button>
      </div>
      <div class="muted small">${owned} of ${items.length} pieces owned${chars.length ? "" : ` · no ${esc(build.class)} seen yet, so nothing shows as owned`}</div>
      ${items.length ? `<table><thead><tr><th>Piece</th><th>Slot</th><th>Main stat</th><th>Ability rune</th><th>Bonus · Effect</th><th>Best place to farm</th><th></th></tr></thead><tbody>
        ${items.map((r) => `<tr><td>${gearName(r.name, r.rarity)} ${r.owned ? '<span class="badge owned">owned</span>' : ""}</td><td class="muted">${esc(r.slot)}</td>
        <td class="small">${esc(r.stat)}</td><td class="small">${abilityHtml(r)}</td><td class="small">${runesHtml(r.bonus)}${r.effects.length ? "<br>" + runesHtml(r.effects) : ""}</td>
        <td class="sources">${bestSource(r)}</td><td><button class="link" data-remove="${r.gear}">Remove</button></td></tr>`).join("")}
      </tbody></table>` : build.wishes.length ? "" : `<div class="muted">No gear yet: add some below.</div>`}
      ${wishesHtml(build, rows)}
    </div>
    <div class="panel stack" style="margin-top:14px">
      <h3>Add gear</h3>
      ${filterBar(rows)}
      <div id="browser"></div>
    </div>`;
  }

  $("#tab-builds").innerHTML = gearChangesHtml() + (build && c && c.class === build.class ? eventNoteHtml(c) : "") + `<div class="grid2">
    <div class="panel stack">
      <h3>Builds</h3>
      <div class="buildlist">${list || '<div class="muted small">None yet.</div>'}</div>
      <div class="stack" style="gap:6px;border-top:1px solid var(--line);padding-top:12px">
        <input id="nbName" maxlength="40" placeholder="New build name" />
        <select id="nbClass">${CLASSES.map((x) => `<option ${c && c.class === x ? "selected" : ""}>${x}</option>`).join("")}</select>
        <button class="primary" id="nbCreate">Create build</button>
      </div>
      <div class="stack keepform" style="gap:6px;border-top:1px solid var(--line);padding-top:12px">
        <input id="ibCode" maxlength="8000" placeholder="Paste a build code" />
        <button id="ibImport" title="Adds the build someone shared with you">Import build</button>
        ${S.importMsg ? `<div class="small ${S.importMsg.bad ? "bad" : "muted"}">${esc(S.importMsg.text)}</div>` : ""}
      </div>
    </div>
    <div>${right}</div>
  </div>`;
  bindGearChanges($("#tab-builds"));

  document.querySelectorAll("[data-build]").forEach((b) => b.addEventListener("click", () => { S.buildId = Number(b.dataset.build); renderBuilds(); }));
  document.querySelectorAll("[data-open-class]").forEach((b) => b.addEventListener("click", () => {
    const cls = b.dataset.openClass;
    if (S.openClasses.has(cls)) S.openClasses.delete(cls);
    else S.openClasses.add(cls);
    renderBuilds();
  }));
  $("#nbCreate").addEventListener("click", async () => {
    const name = $("#nbName").value.trim();
    if (!name) return $("#nbName").focus();
    S.openClasses.add($("#nbClass").value);
    S.buildId = await invoke("create_build", { name, class: $("#nbClass").value, character: null });
  });
  $("#ibImport").addEventListener("click", async () => {
    let shared;
    try {
      shared = readShareCode($("#ibCode").value);
    } catch (e) {
      S.importMsg = { bad: true, text: "That isn't a build code." };
      return renderBuilds();
    }
    try {
      const [id, skipped] = await invoke("import_build", { build: shared });
      S.importMsg = { bad: false, text: `Imported "${shared.name}" (${shared.class}).` + (skipped ? ` ${skipped} piece${skipped === 1 ? " was" : "s were"} left out: not gear for that class in your game data.` : "") };
      S.openClasses.add(shared.class);
      S.buildId = id;
    } catch (e) {
      S.importMsg = { bad: true, text: "Couldn't import it: " + e };
    }
    renderBuilds();
  });
  if (!build) return;
  $("#bShare").addEventListener("click", async (e) => {
    const btn = e.currentTarget;
    await copyText(shareCode(build));
    btn.textContent = "Copied!";
    setTimeout(() => { btn.textContent = "Share"; }, 2000);
  });
  const save = () => invoke("update_build", { id: build.id, name: $("#bName").value.trim() || build.name, character: $("#bChar").value || null, discipline: $("#bDisc").value || null });
  $("#bName").addEventListener("change", save);
  $("#bChar").addEventListener("change", save);
  $("#bDisc").addEventListener("change", save);
  $("#bDelete").addEventListener("click", async () => {
    if (await ask(`Delete the build "${build.name}"?`, "Delete")) invoke("delete_build", { id: build.id });
  });
  document.querySelectorAll("[data-remove]").forEach((b) => b.addEventListener("click", () =>
    invoke("set_build_item", { id: build.id, gear: b.dataset.remove, wanted: false })));
  document.querySelectorAll("[data-remove-wish]").forEach((b) => b.addEventListener("click", () =>
    invoke("remove_wish", { id: build.id, wish: build.wishes[Number(b.dataset.removeWish)] })));
  document.querySelectorAll("[data-show-wish]").forEach((b) => b.addEventListener("click", () => {
    S.filter = { ...FILTER_DEFAULTS, ...build.wishes[Number(b.dataset.showWish)], onlyDrops: false };
    renderBuilds();
  }));
  $("#fWish").addEventListener("click", () => invoke("add_wish", { id: build.id, wish: currentWish() }));
  bindFilters(() => renderBrowser(build));
  renderBrowser(build);
}

function runesHtml(list) {
  return list.map((x) => `<span class="rune" title="${esc(x.desc)}">${esc(x.name)}</span>`).join(", ");
}

function abilityHtml(r) {
  if (!r.ability) return '<span class="muted">—</span>';
  return `<span class="rune" title="${esc(r.ability.desc)}">${esc(r.ability.name)}</span>${r.ability2 ? " + " + esc(r.ability2) : ""}`;
}

const uniq = (xs) => [...new Set(xs.filter(Boolean))].sort((a, b) => a.localeCompare(b));

/** The dropdown filters: what each one picks out of a gear row. */
const FACETS = {
  slot: { id: "fSlot", label: "Slot", values: (r) => [r.slot] },
  rarity: { id: "fRarity", label: "Rarity", values: (r) => [r.rarity], names: RARITY },
  stat: { id: "fStat", label: "Main stat", values: (r) => [r.stat] },
  ability: { id: "fAbility", label: "Ability rune", values: (r) => (r.ability ? [r.ability.name, r.ability2] : []) },
  bonus: { id: "fBonus", label: "Bonus", values: (r) => r.bonus.map((x) => x.name) },
  effect: { id: "fEffect", label: "Effect rune", values: (r) => r.effects.map((x) => x.name) },
  dungeon: { id: "fDungeon", label: "Dungeon", values: (r) => r.sources.map((s) => s.dungeon) },
};
/** The filters a wish keeps ("any piece like this"). */
const WISH_KEYS = ["slot", "rarity", "stat", "ability", "bonus", "effect"];

/**
 * A dropdown's options. Values some piece has under the other filters come first, with how many;
 * the rest are greyed out underneath, still pickable.
 */
function facetOptions(rows, key) {
  const facet = FACETS[key];
  const current = S.filter[key];
  const all = key === "rarity" ? Object.keys(RARITY) : uniq(rows.flatMap(facet.values));
  const counts = new Map();
  for (const r of rows) {
    if (!matches(r, key)) continue;
    for (const v of new Set(facet.values(r))) if (v) counts.set(v, (counts.get(v) || 0) + 1);
  }
  const name = (v) => (facet.names ? facet.names[v] : v);
  const opt = (v, text, cls) => `<option value="${esc(v)}" ${cls ? `class="${cls}"` : ""} ${current === v ? "selected" : ""}>${esc(text)}</option>`;
  const live = all.filter((v) => counts.has(v));
  const dead = all.filter((v) => !counts.has(v));
  return opt("", "Any") +
    live.map((v) => opt(v, `${name(v)} (${counts.get(v)})`)).join("") +
    (dead.length ? `<option disabled class="sep">── none with the other filters ──</option>` + dead.map((v) => opt(v, name(v), "na")).join("") : "");
}

/** Filters like the wiki's equipment page: name, slot, rarity, main stat, runes, place, monster. */
function filterBar(rows) {
  const f = S.filter;
  const select = (key) => `<label class="small muted">${FACETS[key].label}<select id="${FACETS[key].id}">${facetOptions(rows, key)}</select></label>`;
  return `<div class="filters">
    <label class="small muted">Name<input id="fQ" maxlength="60" placeholder="Search gear…" value="${esc(f.q)}" /></label>
    ${Object.keys(FACETS).map(select).join("")}
    <label class="small muted">Dropped by<input id="fMob" maxlength="60" placeholder="e.g. Tak-Ogg" value="${esc(f.mob)}" /></label>
    <div class="checks">
      <label class="small"><input type="checkbox" id="fOwned" ${f.hideOwned ? "checked" : ""}/> Hide owned</label>
      <label class="small"><input type="checkbox" id="fDrops" ${f.onlyDrops ? "checked" : ""}/> Only monster drops</label>
      <button class="link small" id="fReset">Clear filters</button>
    </div>
  </div>
  <div class="wishbar">
    <button id="fWish" title="Wanted until you own one: the dungeon list, set swaps and drop alerts include every piece that matches">Want any piece like this</button>
    <span class="muted small" id="fWishText"></span>
  </div>`;
}

/** Puts the dropdowns' options back in line with the other filters (text boxes are left alone). */
function refreshFacets(rows) {
  for (const key of Object.keys(FACETS)) {
    const el = $("#" + FACETS[key].id);
    if (el) el.innerHTML = facetOptions(rows, key);
  }
}

function bindFilters(onChange) {
  const f = S.filter;
  const on = (id, ev, fn) => $(id)?.addEventListener(ev, () => { fn(); onChange(); });
  on("#fQ", "input", () => (f.q = $("#fQ").value));
  on("#fMob", "input", () => (f.mob = $("#fMob").value));
  for (const [key, facet] of Object.entries(FACETS)) on("#" + facet.id, "change", () => (f[key] = $("#" + facet.id).value));
  on("#fOwned", "change", () => (f.hideOwned = $("#fOwned").checked));
  on("#fDrops", "change", () => (f.onlyDrops = $("#fDrops").checked));
  $("#fReset")?.addEventListener("click", () => { S.filter = { ...FILTER_DEFAULTS }; renderBuilds(); });
}

/** Whether a row passes the filters; `skip` leaves one dropdown out (for its own options). */
function matches(r, skip) {
  const f = S.filter;
  const q = f.q.toLowerCase();
  const mob = f.mob.toLowerCase();
  for (const [key, facet] of Object.entries(FACETS)) {
    if (key !== skip && f[key] && !facet.values(r).includes(f[key])) return false;
  }
  return (!q || r.name.toLowerCase().includes(q)) &&
    (!mob || r.sources.some((s) => s.monsters.some((m) => m.name.toLowerCase().includes(mob)))) &&
    (!f.hideOwned || !r.owned) &&
    (!f.onlyDrops || r.sources.some((s) => s.monsters.some((m) => m.drops)));
}

/** Asks before something that can't be undone, in the app's own style. Esc is Cancel. */
function ask(question, yes) {
  const d = document.createElement("dialog");
  d.className = "ask";
  d.innerHTML = `<form method="dialog"><p>${esc(question)}</p>
    <div class="row"><button value="" autofocus>Cancel</button><button class="danger" value="yes">${esc(yes)}</button></div></form>`;
  document.body.append(d);
  d.showModal();
  return new Promise((done) => d.addEventListener("close", () => {
    d.remove();
    done(d.returnValue === "yes");
  }));
}

// ------------------------------------------------------------------ wishes

function wishMatches(w, r) {
  return WISH_KEYS.every((k) => !w[k] || FACETS[k].values(r).includes(w[k]));
}

function wishText(w) {
  const parts = [w.rarity && RARITY[w.rarity], w.slot, w.stat, w.ability, w.bonus, w.effect].filter(Boolean);
  return parts.length ? parts.join(" · ") : "anything";
}

function currentWish() {
  return Object.fromEntries(WISH_KEYS.map((k) => [k, S.filter[k] || ""]));
}

function wishesHtml(build, rows) {
  if (!build.wishes.length) return "";
  return `<div class="stack" style="gap:6px"><h3 style="margin:6px 0 0">Any piece like…</h3>` + build.wishes.map((w, i) => {
    const hits = rows.filter((r) => wishMatches(w, r));
    const got = hits.find((r) => r.owned);
    const drops = hits.filter((r) => r.sources.some((s) => s.monsters.some((m) => m.drops)));
    const status = got
      ? `<span class="badge owned">got ${esc(got.name)}</span>`
      : `<span class="muted small">${hits.length} piece${hits.length === 1 ? "" : "s"} match, ${drops.length} from monsters${drops.length ? ": " + drops.slice(0, 3).map((r) => gearName(r.name, r.rarity)).join(", ") + (drops.length > 3 ? "…" : "") : ""}</span>`;
    return `<div class="wish"><span class="badge want">${esc(wishText(w))}</span> ${status}
      <span class="grow"></span><button class="link" data-show-wish="${i}">Show</button> <button class="link" data-remove-wish="${i}">Remove</button></div>`;
  }).join("") + `</div>`;
}

async function renderBrowser(build) {
  const rows = await gearRows(build.class);
  refreshFacets(rows);
  const wish = currentWish();
  const empty = WISH_KEYS.every((k) => !wish[k]);
  const have = build.wishes.some((w) => WISH_KEYS.every((k) => w[k] === wish[k]));
  $("#fWish").disabled = empty || have;
  $("#fWishText").innerHTML = empty
    ? "Pick a slot, rarity, stat or rune above to want any piece that has them."
    : have ? "Already in this build." : `Adds <b>${esc(wishText(wish))}</b> to the build: any matching piece counts until you own one.`;
  const hits = rows.filter((r) => matches(r));
  const shown = hits.slice(0, 200);
  const inBuild = new Set(build.items);
  $("#browser").innerHTML = `<div class="muted small">${hits.length} match${hits.length === 1 ? "" : "es"}${hits.length > shown.length ? `, showing the first ${shown.length}: narrow the filters to see the rest` : ""}. Hover a rune for what it does.</div>` +
    (shown.length ? `<div class="scrollx"><table><thead><tr><th></th><th>Piece</th><th>Slot</th><th>Main stat</th><th>Ability rune</th><th>Bonus</th><th>Effect rune</th><th>Where</th></tr></thead><tbody>
    ${shown.map((r) => `<tr><td><input type="checkbox" data-gear="${r.gear}" ${inBuild.has(r.gear) ? "checked" : ""} title="Want this in the build"/></td>
      <td>${gearName(r.name, r.rarity)} ${r.owned ? '<span class="badge owned">owned</span>' : ""}</td><td class="muted">${esc(r.slot)}</td>
      <td class="small">${esc(r.stat)}</td><td class="small">${abilityHtml(r)}</td>
      <td class="small">${runesHtml(r.bonus)}</td><td class="small">${runesHtml(r.effects) || '<span class="muted">—</span>'}</td>
      <td class="sources">${bestSource(r)}</td></tr>`).join("")}</tbody></table></div>` : `<div class="empty">No gear matches.</div>`);
  document.querySelectorAll("[data-gear]").forEach((cb) => cb.addEventListener("change", () =>
    invoke("set_build_item", { id: build.id, gear: cb.dataset.gear, wanted: cb.checked })));
}

async function renderPlanner() {
  const p = S.char ? await invoke("plan", { character: S.char }) : null;
  if (!p) {
    $("#tab-planner").innerHTML = `<div class="panel empty">Play a character once so the tracker knows its gear, then make a build for its class.</div>`;
    return;
  }
  if (!p.total_wanted) {
    const cls = esc(p.class);
    const why = !p.builds ? `You have no ${cls} build yet. Make one on the Builds tab, or turn on Collection at the top.`
      : !p.builds_on ? `All your ${cls} builds are switched off by the discipline icons at the top. Switch one on, or turn on Collection.`
      : `Your ${cls} builds that are switched on don't want anything yet. Add gear to them on the Builds tab.`;
    $("#tab-planner").innerHTML = `<div class="panel empty">${why}</div>`;
    return;
  }
  S.planData = p;
  const zones = [...new Set(p.dungeons.map((d) => d.zone))].sort();
  if (S.plan.zone && !zones.includes(S.plan.zone)) S.plan.zone = "";
  $("#tab-planner").innerHTML = `<div class="toolbar"><h2 style="margin:0">Where to farm</h2><span class="badge">${p.owned_wanted} of ${p.total_wanted} wanted pieces owned</span>
    <span class="badge">Gear Find ${gf(p.gear_find)}</span><span class="help" title="Chances per run are for a full clear: every monster that drops gear killed, at most 2 drops before the boss (of any rarity).">?</span></div>
    <div class="toolbar planfilters">
      <select id="pZone"><option value="">All regions</option>${zones.map((z) => `<option ${S.plan.zone === z ? "selected" : ""}>${esc(z)}</option>`).join("")}</select>
      <input id="pQuery" type="search" maxlength="60" placeholder="Search dungeon, piece or monster…" value="${esc(S.plan.q)}" style="min-width:260px" />
    </div>
    ${eventNoteHtml(selectedChar())}
    <div id="planList"></div>`;
  $("#pZone").addEventListener("change", () => { S.plan.zone = $("#pZone").value; drawPlan(); });
  $("#pQuery").addEventListener("input", () => { S.plan.q = $("#pQuery").value; drawPlan(); });
  drawPlan();
}

/** The planner's dungeons, by the region and search filters. */
function drawPlan() {
  const p = S.planData;
  const q = S.plan.q.trim().toLowerCase();
  const has = (t) => String(t || "").toLowerCase().includes(q);
  const pieceHit = (x) => has(x.name) || x.monsters.some((m) => has(m.name));
  const dungeons = p.dungeons.filter((d) => !S.plan.zone || d.zone === S.plan.zone).map((d) => {
    if (!q || has(d.dungeon)) return d;
    const pieces = d.pieces.filter(pieceHit);
    return pieces.length ? { ...d, pieces } : null;
  }).filter(Boolean);
  const elsewhere = S.plan.zone ? [] : p.elsewhere.filter((r) => !q || has(r.name));
  let html = "";
  if (!p.dungeons.length && !p.elsewhere.length) html += `<div class="panel empty">Everything your builds want is already owned.</div>`;
  else if (!dungeons.length && !elsewhere.length) html += `<div class="panel empty">Nothing matches these filters.</div>`;
  html += dungeons.map((d) => `<div class="panel dungeon">
    <header><h3>${esc(d.dungeon)}</h3>${d.dread ? '<span class="badge dread">Dread</span>' : ""}<span class="badge">Lv ${d.level}</span>
      <span class="muted small">${esc(d.zone)}</span><span class="grow"></span>
      <span class="badge">${oddsHtml(d.chance_any_per_run)} per run for any · ${runs(d.expected_runs)}</span>
      <span class="muted small">${d.clears} clears</span></header>
    <table><thead><tr><th>Piece</th><th>Builds</th><th>Dropped by</th><th class="num">Per run</th></tr></thead><tbody>
    ${d.pieces.map((x) => `<tr><td>${gearName(x.name, x.rarity)} <span class="muted small">${esc(x.slot)}</span></td>
      <td>${x.wanted_by.map((b) => `<span class="badge want">${esc(b)}</span>`).join(" ")}</td>
      <td class="sources">${x.monsters.map((m) => `<b>${esc(m.name)}</b>${m.count > 1 ? ` ×${m.count}` : ""} ${oddsHtml(m.chance)}/kill`).join(" · ")}</td>
      <td class="num">${oddsHtml(x.chance_per_run)}</td></tr>`).join("")}
    </tbody></table></div>`).join("");
  if (elsewhere.length) {
    html += `<div class="panel"><h3>Not dropped by monsters</h3><p class="muted small">Treasure Troves, vendors, crafting or events.</p>
      ${elsewhere.map((r) => `<div>${gearName(r.name, r.rarity)} <span class="muted small">${esc(r.slot)}</span> ${r.wanted_by.map((b) => `<span class="badge want">${esc(b)}</span>`).join(" ")}</div>`).join("")}</div>`;
  }
  $("#planList").innerHTML = html;
}

async function renderStats() {
  const s = S.char ? await invoke("stats", { character: S.char }) : null;
  if (!s || (!s.dungeons.length && !s.items.length)) {
    $("#tab-stats").innerHTML = `<div class="panel empty">No kills recorded yet. Clear a dungeon and come back.</div>`;
    return;
  }
  // Which rarities count (saved with the settings).
  const picked = new Set(S.ov.settings.stats_rarities || "MRL");
  const total = (list) => {
    const expected = list.reduce((a, i) => a + i.expected, 0);
    const dropped = list.reduce((a, i) => a + i.dropped, 0);
    return { expected, dropped, luck: luckOf(dropped, expected) };
  };
  const card = (label, cls, list) => {
    const t = total(list);
    return `<div class="card"><div class="muted small">${cls ? `<span class="${cls}">${label}</span>` : label} drops</div><div class="big">${t.dropped}</div><div class="small">${luckText(t.dropped, t.expected, t.luck)}</div></div>`;
  };
  const chosen = s.items.filter((i) => picked.has(i.rarity));
  const items = chosen.filter((i) => i.wanted_by.length || i.dropped || i.expected >= 0.01).slice(0, 200);
  const drops = s.drops.filter((d) => picked.has(d.rarity));
  $("#tab-stats").innerHTML = `
    <div class="toolbar">
      <span class="muted small">Count these rarities:</span>
      ${["L", "R", "M"].map((r) => `<label class="small"><input type="checkbox" data-rarity="${r}" ${picked.has(r) ? "checked" : ""}/> <span class="r-${r}">${RARITY[r]}</span></label>`).join("")}
      ${S.ov.settings.developer ? `<span class="grow"></span>
      <span class="muted small">Gear events count as</span> ${assumeToggleHtml(S.ov.settings.event_effect)}
      <span class="help" title="${esc(ASSUME_HELP)}">?</span>` : ""}
    </div>
    <div class="cards" style="margin-bottom:16px">
      ${card(picked.size === 3 ? "All gear" : "Chosen gear", "", chosen)}
      ${["L", "R", "M"].filter((r) => picked.has(r)).map((r) => card(RARITY[r], "r-" + r, s.items.filter((i) => i.rarity === r))).join("")}
      <div class="card"><div class="muted small">Clears</div><div class="big">${s.dungeons.reduce((a, d) => a + d.clears, 0)}</div><div class="muted">in ${s.dungeons.length} dungeon modes</div></div>
    </div>
    ${S.ov.settings.developer ? eventStatsHtml(s, picked) : ""}
    <div class="panel" style="margin-bottom:14px"><h3>Pieces: expected vs got</h3>
      <table><thead><tr><th>Piece</th><th>Builds</th><th class="num">Kills</th><th>Expected vs got</th></tr></thead><tbody>
      ${items.map((i) => `<tr><td>${gearName(i.name, i.rarity)}</td><td>${i.wanted_by.map((b) => `<span class="badge want">${esc(b)}</span>`).join(" ")}</td>
        <td class="num">${i.kills}</td><td class="small">${luckText(i.dropped, i.expected, i.luck)}</td></tr>`).join("")}
      </tbody></table></div>
    ${statsDungeonsHtml(s.dungeons)}
    <div class="panel"><h3>Drop log</h3>
      ${drops.length ? `<table><thead><tr><th>When</th><th>Piece</th><th>Where</th></tr></thead><tbody>
      ${drops.map((d) => `<tr><td class="muted small">${timeText(d.ts)}</td><td>${gearName(d.name, d.rarity)}${d.event ? ' <span class="badge want">gear event</span>' : ""}</td><td class="small">${esc(d.place)}</td></tr>`).join("")}
      </tbody></table>` : `<div class="muted">No ${picked.size === 3 ? "" : "such "}drops yet.</div>`}</div>`;
  $("#tab-stats [data-open-normal]")?.addEventListener("click", () => { S.statsNormalOpen = !S.statsNormalOpen; renderStats(); });
  document.querySelectorAll("[data-assume]").forEach((b) => b.addEventListener("click", () => {
    if (S.ov.settings.event_effect !== b.dataset.assume) invoke("set_settings", { settings: { ...S.ov.settings, event_effect: b.dataset.assume } });
  }));
  document.querySelectorAll("[data-rarity]").forEach((cb) => cb.addEventListener("change", () => {
    const next = [...document.querySelectorAll("[data-rarity]:checked")].map((x) => x.dataset.rarity).join("");
    invoke("set_settings", { settings: { ...S.ov.settings, stats_rarities: next } });
  }));
}

/** Bosses first, then Mini Bosses, Lieutenants and the rest; the most killed first within each. */
const KILL_ORDER = { Boss: 0, MiniBoss: 1, Lieutenant: 2 };

/** The Dungeons panel: kills by rank, bosses marked. Once there are Dread clears, the normal
 *  dungeons go to the bottom, folded until clicked. */
function statsDungeonsHtml(dungeons) {
  const row = (d) => {
    const kills = Object.entries(d.kills).sort(([a, x], [b, y]) =>
      (KILL_ORDER[d.ranks[a]] ?? 3) - (KILL_ORDER[d.ranks[b]] ?? 3) || y - x || a.localeCompare(b));
    return `<tr><td>${esc(d.dungeon)} ${d.dread ? '<span class="badge dread">Dread</span>' : ""}</td><td class="num">${d.clears}</td>
      <td class="small">${kills.map(([m, n]) => d.ranks[m] === "Boss" ? `<span class="kill-boss">${esc(m)} ×${n}</span>` : `${esc(m)} ×${n}`).join(" · ")}</td></tr>`;
  };
  const anyDread = dungeons.some((d) => d.dread && d.clears > 0);
  const main = anyDread ? dungeons.filter((d) => d.dread) : dungeons;
  const normal = anyDread ? dungeons.filter((d) => !d.dread) : [];
  const open = S.statsNormalOpen;
  const fold = normal.length ? `<tr><td colspan="3"><button class="link muted" data-open-normal>${open ? "▾" : "▸"} Normal dungeons (${normal.length})</button></td></tr>` + (open ? normal.map(row).join("") : "") : "";
  return `<div class="panel" style="margin-bottom:14px"><h3>Dungeons</h3>
    <table><thead><tr><th>Dungeon</th><th class="num">Clears</th><th>Kills</th></tr></thead><tbody>
    ${main.map(row).join("")}${fold}
    </tbody></table></div>`;
}

const ASSUME_HELP = "Luck includes kills during gear events. As the wiki says, an event doubles the drop odds on top of your Gear Find (for a Boss, its Rare and Legendary odds). For comparison, switch to \"Gear Find ×2\" to count an event as doubling your Gear Find instead (+350% plays as +700%). Event kills and drops are saved apart both ways, so nothing is lost by switching. While an event is on, the drop chances shown elsewhere use the same choice.";

/** What a gear event counts as doubling, in the drop chances and luck figures. */
function assumeToggleHtml(a) {
  const b = (v, text, title) => `<button class="seg ${a === v ? "on" : ""}" data-assume="${v}" title="${title}">${text}</button>`;
  return `<span class="segs">${b("gear_find", "Gear Find ×2", "The event doubles your Gear Find")}${b("chance", "drop odds ×2", "The event doubles the drop odds")}</span>`;
}

/** Gear event kills (saved apart, counted into luck as the switch says) and the Boss rarity test. */
function eventStatsHtml(s, picked) {
  const ev = s.event.filter((e) => picked.has(e.rarity));
  const got = ev.reduce((a, e) => a + e.dropped, 0), exp = ev.reduce((a, e) => a + e.expected, 0);
  const bn = s.boss_normal, be = s.boss_event;
  if (!be.kills && !exp && !got) {
    return `<div class="panel" style="margin-bottom:14px"><h3>Gear events</h3><div class="muted small">Nothing recorded during a gear event yet. Kills and drops then are saved apart (with the drops to expect either way an event can count) and shown here.</div></div>`;
  }
  const ratio = exp > 0 ? `×${(got / exp).toFixed(2)} the normal odds` : "—";
  const fx = (x) => x.toFixed(x >= 10 ? 0 : 2);
  const expGf = ev.reduce((a, e) => a + e.expected_double_gear_find, 0), expCh = ev.reduce((a, e) => a + e.expected_double_chance, 0);
  // Rare or better, and Legendary, from Boss drops: got vs normal odds and both ways to count an event.
  const row = (label, t) => {
    if (!t.kills) return `<tr><td>${label}</td><td class="num">0</td><td colspan="4" class="muted small">no Boss kills yet</td></tr>`;
    const n = t.got[0] + t.got[1] + t.got[2];
    const share = (k) => (k / Math.max(n, 1) * 100).toFixed(0) + "%";
    // Shares of the drops to expect: a rarity with nothing left to drop is out of the sums.
    const pred = (p) => {
      const all = p[0] + p[1] + p[2] || 1;
      return `${(((p[1] + p[2]) / all) * 100).toFixed(0)}% · ${((p[2] / all) * 100).toFixed(1)}%`;
    };
    return `<tr><td>${label}</td><td class="num">${n}</td><td>${share(t.got[1] + t.got[2])} · ${(t.got[2] / Math.max(n, 1) * 100).toFixed(1)}%</td>
      <td class="small">${pred(t.normal)}</td><td class="small">${pred(t.double_gear_find)}</td><td class="small">${pred(t.double_chance)}</td></tr>`;
  };
  return `<div class="panel" style="margin-bottom:14px"><h3>Gear events</h3>
    <div class="small" style="margin-bottom:8px">Drops during events: <b>${got}</b>. Expected: ${fx(exp)} at normal odds (${ratio}), ${fx(expGf)} if Gear Find ×2, ${fx(expCh)} if drop odds ×2. The luck figures above count them as "${S.ov.settings.event_effect === "chance" ? "drop odds ×2" : "Gear Find ×2"}".</div>
    <table><thead><tr><th>Boss drops</th><th class="num">Drops</th><th>Got: Rare or better · Legendary</th><th>Normal odds</th><th>If Gear Find ×2</th><th>If drop odds ×2</th></tr></thead><tbody>
      ${row("Outside events", bn)}${row("During gear events", be)}
    </tbody></table>
    <div class="hint">A Boss always rolls a rarity (and drops a piece if it has one of that rarity you lack), so its drops can check what the wiki says about events. Outside events, "Got" should match "Normal odds"; during events, "If drop odds ×2". It takes about 50 to 100 event Boss drops to tell that from "If Gear Find ×2".</div></div>`;
}

async function renderSettings() {
  const st = S.ov.settings;
  const status = S.ov.status;
  let devices = [];
  try { devices = await invoke("devices"); } catch (e) { /* Npcap missing: shown below */ }
  const DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
  const hhmm = (m) => `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
  // Event hours are saved in game time (Turkey, UTC+3) and shown in this computer's time.
  const WEEK = 7 * 1440, toLocal = -new Date().getTimezoneOffset() - 180;
  const shift = (t, by) => { const m = (((t.day * 1440 + t.minute + by) % WEEK) + WEEK) % WEEK; return { day: Math.floor(m / 1440), minute: m % 1440 }; };
  const weekTime = (id, game) => { const t = shift(game, toLocal); return `<select id="${id}Day">${DAYS.map((d, i) => `<option value="${i}" ${t.day === i ? "selected" : ""}>${d}</option>`).join("")}</select>
    <input id="${id}Time" type="time" value="${hhmm(t.minute)}"/>`; };
  const readWeekTime = (id) => {
    const [h, m] = ($(`#${id}Time`).value || "00:00").split(":").map(Number);
    return shift({ day: Number($(`#${id}Day`).value), minute: (h || 0) * 60 + (m || 0) }, -toLocal);
  };
  $("#tab-settings").innerHTML = `<div class="panel stack">
    <h2>Settings</h2>
    <div class="form">
      <label for="evMode">Gear event</label>
      <div><select id="evMode"><option value="auto" ${st.gear_event === "auto" ? "selected" : ""}>By the hours below</option><option value="on" ${st.gear_event === "on" ? "selected" : ""}>On</option><option value="off" ${st.gear_event === "off" ? "selected" : ""}>Off</option></select>
        <span class="muted small">${S.ov.gear_event_now ? '<span class="good">on now</span>' : "off now"}</span></div>
      <label>Event hours</label>
      <div>From ${weekTime("evStart", st.gear_event_start)} to ${weekTime("evEnd", st.gear_event_end)}</div>
      <div class="hint">In your computer's time.</div>
      <label for="setAdvice">Set swaps</label>
      <div><label><input type="checkbox" id="setAdvice" ${st.set_advice ? "checked" : ""}/> In dungeons, say when to wear the Gear Find set and when the Gold Find set</label></div>
      <div class="hint">A run gives at most 2 gear drops before the boss. Gear Find set while something you're after can still drop, Gold Find set otherwise.</div>
      <label for="ovGame">Overlay shows</label>
      <div><select id="ovGame"><option value="1" ${st.overlay_with_game_only ? "selected" : ""}>Only while the game is in front</option><option value="0" ${st.overlay_with_game_only ? "" : "selected"}>Always, on top of everything</option></select></div>
      <label for="ovLegOnly">Overlay pieces</label>
      <div><label><input type="checkbox" id="ovLegOnly" ${st.overlay_legendary_only ? "checked" : ""}/> Only list Legendaries, so Magic and Rare don't crowd the lists</label></div>
      <label for="ovOpacity">Overlay opacity</label><div><input id="ovOpacity" type="range" min="0.4" max="1" step="0.02" value="${st.overlay_opacity}"/></div>
      <label for="ovClick">Overlay clicks</label>
      <div><label><input type="checkbox" id="ovClick" ${st.overlay_click_through ? "checked" : ""}/> Let clicks pass through to the game</label></div>
      <div class="hint">Hotkeys: Ctrl+Shift+G shows or hides the overlay, Ctrl+Shift+L turns click-through on or off.
        The button at the top right also shows or hides it.${(status.hotkey_errors || []).length ? ` <span class="bad">Taken by another program: ${esc(status.hotkey_errors.join(", "))}.</span>` : ""}</div>
      <label for="dev">Network adapter</label>
      <div><select id="dev"><option value="">Automatic</option>${devices.map((d) => `<option ${st.device === d ? "selected" : ""}>${esc(d)}</option>`).join("")}</select>
        <button id="restart">Restart capture</button></div>
      <div class="hint" title="${esc(status.error_detail || "")}">Now: ${status.capturing ? "capturing" : esc(status.error || "not capturing")}</div>
      <label>Game data</label><div><button id="refresh">Download the latest game data</button> <span class="muted small" id="refreshMsg">Using ${esc(status.data_source)}</span></div>
      <label for="dataAtStart"></label>
      <div><label><input type="checkbox" id="dataAtStart" ${st.update_data_at_start ? "checked" : ""}/> Download it each time the app starts</label></div>
      ${status.data_update_error ? `<div class="hint"><span class="bad" title="${esc(status.data_update_error_detail || "")}">${esc(status.data_update_error)}</span></div>` : ""}
      <label>Problems</label>
      <div><button id="openLogs">Open logs folder</button> <button id="reportProblem">Report a problem</button> <span class="muted small" id="logsMsg"></span></div>
      <div class="hint">The logs list what the tracker read from the game each day, without your login, so they're safe to attach to a report. A run that wasn't properly counted should still have useful information in the log for that day.</div>
      <label>Version</label>
      <div>${esc(status.version)}${status.update ? ` <span class="muted small">· ${esc(status.update.version)} is out</span> <button id="getUpdate">Download</button>` : ""}</div>
      <label for="checkUpdates"></label>
      <div><label><input type="checkbox" id="checkUpdates" ${st.check_updates ? "checked" : ""}/> Look for a new version each time the app starts</label></div>
      <div class="hint">Only checks GitHub and shows a note at the top of this window; nothing is downloaded or installed for you.</div>
      <label>Support</label>
      <div><button id="kofi">Support me on Ko-fi</button></div>
      <div class="hint">This tracker is free. If you find it useful, supporting helps keep it going.</div>
    </div></div>`;

  const save = () => {
    const next = {
      ...st,
      gear_event: $("#evMode").value,
      gear_event_start: readWeekTime("evStart"),
      gear_event_end: readWeekTime("evEnd"),
      set_advice: $("#setAdvice").checked,
      overlay_legendary_only: $("#ovLegOnly").checked,
      overlay_opacity: Number($("#ovOpacity").value),
      overlay_with_game_only: $("#ovGame").value === "1",
      overlay_click_through: $("#ovClick").checked,
      device: $("#dev").value || null,
      update_data_at_start: $("#dataAtStart").checked,
      check_updates: $("#checkUpdates").checked,
    };
    invoke("set_settings", { settings: next });
  };
  ["#evMode", "#evStartDay", "#evStartTime", "#evEndDay", "#evEndTime", "#setAdvice", "#ovLegOnly", "#ovGame", "#ovOpacity", "#ovClick", "#dev", "#dataAtStart", "#checkUpdates"].forEach((id) => $(id).addEventListener("change", save));
  $("#restart").addEventListener("click", () => invoke("restart_capture"));
  $("#openLogs").addEventListener("click", () => invoke("open_logs").catch((e) => ($("#logsMsg").textContent = "Failed: " + e)));
  $("#reportProblem").addEventListener("click", () => invoke("open_page", { page: "issues" }).catch((e) => ($("#logsMsg").textContent = "Failed: " + e)));
  $("#kofi").addEventListener("click", () => invoke("open_page", { page: "kofi" }));
  if ($("#getUpdate")) $("#getUpdate").addEventListener("click", () => invoke("open_page", { page: "update" }));
  $("#refresh").addEventListener("click", async (e) => {
    const btn = e.currentTarget;
    btn.disabled = true; // one download at a time
    $("#refreshMsg").textContent = "Downloading…";
    try { $("#refreshMsg").textContent = "Using " + (await invoke("refresh_data")); }
    catch (e) { $("#refreshMsg").textContent = String(e); }
    finally { btn.disabled = false; }
  });
}

// ------------------------------------------------------------------ plumbing

function renderStatus() {
  const st = S.ov.status;
  const dot = st.capturing ? "on" : "off";
  $("#status").innerHTML = `<span class="dot ${dot}"></span>${st.capturing ? "Capturing" : "Not capturing"}<br>
    <span>${esc(S.ov.character ? `Playing ${S.ov.character}` : "No character yet")}</span>`;
  const bar = $("#updateBar");
  const showUpdate = st.update && S.updateHidden !== st.update.version;
  bar.classList.toggle("hidden", !showUpdate);
  if (showUpdate && bar.dataset.version !== st.update.version) {
    bar.dataset.version = st.update.version;
    bar.innerHTML = `<span>Version ${esc(st.update.version)} is out (you have ${esc(st.version)}).</span>
      <button id="updGet">Download</button><button id="updHide" title="Hide until the app starts again">Not now</button>`;
    $("#updGet").addEventListener("click", () => invoke("open_page", { page: "update" }));
    $("#updHide").addEventListener("click", () => { S.updateHidden = st.update.version; bar.classList.add("hidden"); });
  }
  const keysTaken = st.hotkey_errors || [];
  $("#ovToggle").textContent = st.overlay_visible ? "Hide overlay" : "Show overlay";
  $("#ovToggle").title = (keysTaken.includes("Ctrl+Shift+G") ? "Ctrl+Shift+G is taken by another program" : "Ctrl+Shift+G") +
    (st.overlay_visible && S.ov.settings.overlay_with_game_only ? " · shows while the game is in front" : "");
  const pick = $("#charPick");
  const names = S.ov.characters.map((c) => c.name);
  // Follow the character being played when it changes (a login on another one); a pick
  // from the list stays until then.
  if (S.ov.character && S.ov.character !== S.playing && names.includes(S.ov.character)) S.char = S.ov.character;
  S.playing = S.ov.character;
  if (!S.char || !names.includes(S.char)) S.char = S.ov.character || names[0] || null;
  pick.innerHTML = names.length ? S.ov.characters.map((c) => `<option value="${esc(c.name)}" ${c.name === S.char ? "selected" : ""}>${esc(c.name)} (${esc(c.class)} ${c.level})</option>`).join("") : "<option>none yet</option>";
  const c = selectedChar();
  markEvent(c);
  $("#gfNow").textContent = c ? `Gear Find ${gf(c.gear_find)}` : "";
  $("#collectNow").innerHTML = wantTogglesHtml(S.ov, c ? c.class : null);
}

async function refresh() {
  S.ov = await invoke("overview");
  S.gear = {};
  renderStatus();
  const tabs = { now: renderNow, builds: renderBuilds, planner: renderPlanner, stats: renderStats, settings: renderSettings };
  // Don't redraw a form while someone is typing in it.
  const typing = document.activeElement && document.activeElement.matches("input[type=text], input[type=search], input:not([type]), input[type=number], select");
  if (typing && document.activeElement.closest("#tab-settings, .filters, .planfilters, .keepform")) return;
  const event = S.ov.gear_event_now;
  await tabs[S.tab]();
  S.drawnEvent = event;
}

// At most a few refreshes a second, also while events keep coming.
let pending = null;
function refreshSoon() {
  if (pending) return;
  pending = setTimeout(() => {
    pending = null;
    refresh();
  }, 300);
}

document.querySelectorAll(".tab").forEach((b) => b.addEventListener("click", () => {
  S.tab = b.dataset.tab;
  document.querySelectorAll(".tab").forEach((x) => x.classList.toggle("active", x === b));
  document.querySelectorAll("main > section").forEach((s) => s.classList.toggle("hidden", s.id !== "tab-" + S.tab));
  refresh();
}));
$("#charPick").addEventListener("change", () => { S.char = $("#charPick").value; refresh(); });
$("#ovToggle").addEventListener("click", () => invoke("show_overlay", {}));

listen("changed", refreshSoon);
listen("status", refreshSoon);
// The gear event hours start and end on their own. Checked against what the tab was last drawn
// with, so a redraw skipped while someone was typing is tried again.
setInterval(async () => {
  const o = await invoke("overview");
  if (S.ov && o.gear_event_now !== S.drawnEvent) refreshSoon();
}, 60000);
refresh();
