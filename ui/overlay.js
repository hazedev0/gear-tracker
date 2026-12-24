// Overlay: what can still drop in the current dungeon, plus drop toasts.

const $ = (sel) => document.querySelector(sel);

let perRun = false;

// The layout follows the window's shape, as each player sizes it: "tall" (the list), "wide"
// (switches on the left, monsters in columns) or "strip" (one line; switches behind ⚙).
let layout = null;
function pickLayout() {
  const w = window.innerWidth, h = window.innerHeight;
  if (h < 120) return "strip";
  return w >= 560 && w >= h * 1.6 ? "wide" : "tall";
}
function applyLayout() {
  const l = pickLayout();
  if (l === layout) return false;
  layout = l;
  document.body.dataset.layout = l;
  if (l !== "strip") document.body.classList.remove("switches-open");
  return true;
}
applyLayout();
window.addEventListener("resize", () => { if (applyLayout()) render(); });

const RANK_ORDER = ["Boss", "MiniBoss", "Lieutenant"];
const RANKS_PLURAL = { Boss: "Bosses", MiniBoss: "Mini Bosses", Lieutenant: "Lieutenants" };

/** "Boss: Svar" / "Mini Bosses: A, B" / "Lieutenant: C", one line per rank. */
function sourcesText(byRank) {
  return RANK_ORDER.filter((r) => byRank[r]).map((r) => {
    const names = [...new Set(byRank[r])];
    const label = names.length > 1 ? RANKS_PLURAL[r] : RANK[r];
    return `${label || r}: ${names.join(", ")}`;
  }).join("\n");
}

/** Strip: the wanted pieces as one row of chips, best rarity first, then the likeliest. A piece
 *  several monsters drop is one chip, at its best chance; boss drops get their own border. */
function chipsHtml(view) {
  const byGear = new Map();
  for (const m of view.monsters) {
    for (const p of m.pieces) {
      const key = p.gear;
      const e = byGear.get(key) || { p, ranks: {} };
      if (chanceOf(p, perRun) > chanceOf(e.p, perRun)) e.p = p;
      (e.ranks[m.rank] ||= []).push(...m.name.split(", "));
      byGear.set(key, e);
    }
  }
  const list = [...byGear.values()];
  if (!list.length) return `<span class="muted">${emptyText(view.show)}</span>`;
  return list.sort((a, b) => byRarity(a.p, b.p) || chanceOf(b.p, perRun) - chanceOf(a.p, perRun))
    .map(({ p, ranks }) => `<span class="chip ${ranks.Boss ? "boss" : ""} ${p.owned ? "is-owned" : ""}" title="${esc(sourcesText(ranks))}"><span class="r-${esc(p.rarity)}">${esc(p.name)}</span> <span class="num">${oddsHtml(chanceOf(p, perRun))}</span></span>`).join("");
}

/** Strip: the set to wear, short. */
function adviceChip(a) {
  return a ? `<span class="chip advice-chip ${esc(a.now)}"><b>${SET_NAME[a.now]}</b></span>` : "";
}

function piecesHtml(view, limit) {
  const mons = view.monsters.filter((m) => m.pieces.length);
  if (!mons.length) return `<div class="muted">${emptyText(view.show)}</div>`;
  return mons.map((m) => `<div class="mon">
    <div class="mon-name"><span>${esc(m.name)}</span><span>${esc(RANK[m.rank] || m.rank)} · ${countText(m)}${m.kills} killed</span></div>
    ${m.pieces.slice(0, limit).map((p) => `<div class="piece ${p.owned ? "is-owned" : ""}">
      <span>${gearName(p.name, p.rarity)}${p.owned ? ' <span class="badge owned">owned</span>' : ""}</span><span class="num">${oddsHtml(chanceOf(p, perRun))}</span>
      <span class="meta">${esc(p.slot)}${p.wanted_by.length ? " · for " + p.wanted_by.map(esc).join(", ") : ""} · ${luckText(p.dropped, p.expected, p.luck)}</span>
    </div>`).join("")}
    ${m.pieces.length > limit ? `<div class="muted small">+${m.pieces.length - limit} more</div>` : ""}
  </div>`).join("");
}

async function render() {
  const o = await invoke("overview");
  $("#ov").style.setProperty("--ov-alpha", o.settings.overlay_opacity);
  $("#lock").textContent = o.settings.overlay_click_through ? "Locked" : "Lock";
  perRun = o.settings.odds_per_run;
  const c = o.characters.find((x) => x.name === o.character);
  markEvent(c);
  if (!o.status.capturing && o.status.error) {
    $("#title").textContent = "DB Gear Tracker";
    $("#top").innerHTML = "";
    $("#body").innerHTML = `<div class="bad">Not capturing.</div><div class="muted small" title="${esc(o.status.error_detail || "")}">${esc(o.status.error)}</div>`;
    return;
  }
  if (!c) {
    $("#title").textContent = "DB Gear Tracker";
    $("#top").innerHTML = "";
    $("#body").innerHTML = `<div class="muted">Waiting for the game: log in or change map.</div>`;
    return;
  }
  // Kept at the top while the list scrolls: the quick values, then the list filters.
  const finds = `<span>Gear Find ${gf(c.gear_find)}</span><span>Gold Find ${gf(c.gold_find)}</span>`;
  const strip = layout === "strip";
  const top = (extra, note) => {
    $("#top").innerHTML = `<div class="ov-sub">${strip ? "" : finds}${extra}${wantTogglesHtml(o, c.class)}</div>
      <div class="ov-sub">${showToggleHtml(o.settings.dungeon_show)}${legendaryOnlyToggleHtml(o.settings.overlay_legendary_only)}${oddsToggleHtml(perRun)}${note || ""}</div>
      <div class="ov-sub">${eventToggleHtml(o.settings.gear_event, o.gear_event_now)}</div>`;
  };
  const stripFinds = `<span class="chip muted">Gear Find ${gf(c.gear_find)}</span><span class="chip muted">Gold Find ${gf(c.gold_find)}</span>`;
  const note = !strip ? eventNoteHtml(c) : eventRaises(c) ? `<span class="chip event-chip" title="${eventText(c)}">Gear event chances</span>` : "";
  if (o.dungeon) {
    const v = o.dungeon;
    if (o.settings.overlay_legendary_only) {
      for (const m of v.monsters) m.pieces = m.pieces.filter((p) => p.rarity === "L" || p.rarity === "Y");
    }
    $("#title").textContent = v.name + (v.dread ? " · Dread" : "");
    top(`<span>${v.clears} clears</span>`);
    const rift = !strip ? riftNoteHtml(v) : v.rift ? `<span class="chip rift-chip" title="${RIFT_HELP}">${riftText(v.rift)}</span>` : "";
    $("#body").innerHTML = strip ? stripFinds + rift + note + adviceChip(o.advice) + chipsHtml(v) : rift + note + adviceHtml(o.advice) + piecesHtml(v, layout === "wide" ? 10 : 6);
    return;
  }
  $("#title").textContent = o.map_name ? `${c.name} · ${o.map_name}` : c.name;
  top("");
  let html = (strip ? stripFinds : "") + note;
  if (!c.inventory_synced) html += strip ? `<span class="chip bad">Inventory not read: relog</span>` : `<div class="bad small" style="margin-bottom:6px">Inventory not read: relog to sync.</div>`;
  const plan = await invoke("plan", { character: c.name });
  if (strip && plan && plan.dungeons.length) {
    html += plan.dungeons.slice(0, 8).map((d) => `<span class="chip">${esc(d.dungeon)}${d.dread ? " (Dread)" : ""} <span class="num">${oddsHtml(d.chance_any_per_run)}/run</span></span>`).join("");
  } else if (plan && plan.dungeons.length) {
    html += `<div class="muted small" style="margin-bottom:4px">Best places to farm your builds:</div>` +
      plan.dungeons.slice(0, 4).map((d) => `<div class="piece"><span>${esc(d.dungeon)}${d.dread ? " (Dread)" : ""}</span><span class="num">${d.pieces.length} wanted</span>
        <span class="meta">${oddsHtml(d.chance_any_per_run)} per run for any · ${runs(d.expected_runs)}</span></div>`).join("");
  } else if (plan && plan.total_wanted) {
    html += `<div class="muted">Everything your builds want is owned.</div>`;
  } else if (plan && plan.builds && !plan.builds_on) {
    html += `<div class="muted">Your builds are all switched off: switch a discipline on above, or turn on Collection.</div>`;
  } else {
    html += `<div class="muted">Make a build in the main window, or turn on Collection, to see where to farm.</div>`;
  }
  $("#body").innerHTML = html;
}

function toast(html, cls, ms) {
  // A strip has room for one: the newest replaces the rest.
  if (layout === "strip") $("#toasts").innerHTML = "";
  const t = document.createElement("div");
  t.className = "toast " + (cls || "");
  t.innerHTML = html;
  $("#toasts").appendChild(t);
  setTimeout(() => t.remove(), ms);
  while ($("#toasts").children.length > 4) $("#toasts").firstChild.remove();
}

listen("notice", (n) => {
  if (n.kind === "Drop") {
    if (n.wanted_by.length) {
      toast(`<b>Wanted drop!</b> ${gearName(n.name, n.rarity)}<br><span class="small">for ${n.wanted_by.map(esc).join(", ")}${n.owned ? " · already owned" : ""}</span>`, "want", 15000);
    } else if (!n.owned) {
      toast(`New: ${gearName(n.name, n.rarity)}`, "", 5000);
    }
  } else if (n.kind === "Cleared") {
    toast(`Cleared ${esc(n.dungeon)}${n.dread ? " (Dread)" : ""}: ${n.clears} clear${n.clears === 1 ? "" : "s"} so far`, "", 5000);
  } else if (n.kind === "SwapSet") {
    const a = n.advice;
    toast(`<b>Swap to your ${SET_NAME[a.now]}</b><br><span class="small">${esc(a.reason)}</span>`, "swap-" + a.now, 12000);
  } else if (n.kind === "Gap") {
    toast(`Missed some game traffic: change map to resync`, "", 6000);
  }
});

let pending = null;
const renderSoon = () => { clearTimeout(pending); pending = setTimeout(render, 200); };
listen("changed", renderSoon);
listen("status", renderSoon);
setInterval(renderSoon, 60000); // the gear event hours start and end on their own

$("#lock").addEventListener("click", () => invoke("set_overlay_click_through", { on: true }));
$("#openMain").addEventListener("click", () => invoke("show_main"));
$("#hide").addEventListener("click", () => invoke("show_overlay", { show: false }));
$("#gear").addEventListener("click", () => document.body.classList.toggle("switches-open"));
// A strip scrolls sideways with the mouse wheel.
$("#body").addEventListener("wheel", (e) => {
  if (layout !== "strip" || !e.deltaY) return;
  $("#body").scrollLeft += e.deltaY;
  e.preventDefault();
}, { passive: false });
render();
