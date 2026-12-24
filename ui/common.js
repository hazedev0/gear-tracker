// Shared helpers for the main window and the overlay.

// No browser menu (back, print, share, save...) on right click.
document.addEventListener("contextmenu", (e) => e.preventDefault());

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const listen = (name, fn) => T.event.listen(name, (e) => fn(e.payload));

const RARITY = { M: "Magic", R: "Rare", L: "Legendary", Y: "Mystic" };
const RANK = { Boss: "Boss", MiniBoss: "Mini Boss", Lieutenant: "Lieutenant" };

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

/** 0.00433 -> "0.43%", 0.5 -> "50%" */
function pct(x) {
  if (!x) return "0%";
  const v = x * 100;
  if (v >= 10) return v.toFixed(0) + "%";
  if (v >= 1) return v.toFixed(1) + "%";
  if (v >= 0.01) return v.toFixed(2) + "%";
  return v.toPrecision(2) + "%";
}

function gf(x) {
  return "+" + Math.round((x || 0) * 100) + "%";
}

function oneIn(p) {
  if (!p) return "—";
  const n = 1 / p;
  return "1 in " + (n >= 100 ? Math.round(n).toLocaleString() : n.toFixed(n >= 10 ? 0 : 1));
}

function runs(n) {
  if (n == null) return "—";
  return "~" + (n >= 100 ? Math.round(n).toLocaleString() : n.toFixed(n >= 10 ? 0 : 1)) + " runs";
}

function gearName(name, rarity) {
  return `<span class="r-${esc(rarity)}" title="${esc(RARITY[rarity] || "")}">${esc(name)}</span>`;
}

/** Expected vs got, with a luck label. */
function luckText(dropped, expected, luck) {
  const base = `${dropped} of ${expected.toFixed(expected >= 10 ? 0 : 2)} expected`;
  if (expected < 0.05 && dropped === 0) return base;
  // Too early to call it bad luck while not even one drop is expected.
  if (luck < 0 && expected <= 1) return base;
  let label = "about as expected", cls = "muted";
  if (luck <= -0.8) { label = "very unlucky"; cls = "bad"; }
  else if (luck <= -0.4) { label = "unlucky"; cls = "bad"; }
  else if (luck >= 0.8) { label = "very lucky"; cls = "good"; }
  else if (luck >= 0.4) { label = "lucky"; cls = "good"; }
  return `${base} · <span class="${cls}">${label}</span>`;
}

/** P(X <= k) for X ~ Poisson(lambda); same as odds::poisson_cdf in the core. */
function poissonCdf(k, lambda) {
  if (lambda <= 0) return 1;
  let term = Math.exp(-lambda), sum = term;
  for (let i = 1; i <= k; i++) {
    term *= lambda / i;
    sum += term;
  }
  return Math.min(1, sum);
}

/** -1 very unlucky .. +1 very lucky; same as odds::luck in the core. */
function luckOf(got, expected) {
  if (expected <= 0) return 0;
  const worse = got === 0 ? 0 : poissonCdf(got - 1, expected);
  return worse - (1 - poissonCdf(got, expected));
}

/** Best rarity first: Mystic, Legendary, Rare, Magic. */
const RARITY_ORDER = { Y: 3, L: 2, R: 1, M: 0 };
const byRarity = (a, b) => (RARITY_ORDER[b.rarity] ?? -1) - (RARITY_ORDER[a.rarity] ?? -1);

function timeText(ts) {
  return new Date(ts * 1000).toLocaleString();
}

const SET_NAME = { gear: "Gear Find set", gold: "Gold Find set" };

/** What to wear in this dungeon run, and for the boss. */
function adviceHtml(a) {
  if (!a) return "";
  const boss = a.boss_reached ? "" : `<div class="small muted">Boss: ${SET_NAME[a.boss]} (${esc(a.boss_reason)})</div>`;
  return `<div class="advice ${esc(a.now)}"><b>Wear your ${SET_NAME[a.now]}</b> <span class="small muted">${esc(a.reason)}</span>${boss}</div>`;
}

/** Drop chance per kill, or for a whole run (every one of those monsters the dungeon has). */
function chanceOf(p, perRun) {
  return perRun ? p.chance_run : p.chance;
}

/** A drop chance. Green during a gear event (see .gear-event in style.css). */
function oddsHtml(p) {
  return `<span class="odds">${pct(p)}</span>`;
}

/** Marks the window while the chances shown are a gear event's. */
function markEvent(c) {
  document.body.classList.toggle("gear-event", eventRaises(c));
}

const eventRaises = (c) => !!c && c.event_gear_find != null && c.event_gear_find > c.gear_find;

/** During a gear event: says why the chances are higher than usual. */
function eventNoteHtml(c) {
  if (!eventRaises(c)) return "";
  return `<div class="event-note" title="${EVENT_HELP}"><b>${eventText(c)}</b></div>`;
}

const EVENT_HELP = "A gear event doubles the drop chance of Lieutenants and Mini Bosses, on top of your Gear Find. For a Boss it doubles the Rare and Legendary chances, and Magic makes room: once those two reach 100% together, the Boss never drops Magic. Chances per run can go up by less than double, because a run gives 2 drops at most before the boss.";

/** What the event does to the chances. The developer switch can count it as Gear Find ×2 instead. */
function eventText(c) {
  const doubled = Math.abs(c.event_gear_find - (1 + 2 * c.gear_find)) < 1e-6;
  return doubled ? "Gear event: drop chances are doubled until it ends." : "Gear event: your Gear Find counts double until it ends.";
}

const RIFT_HELP = "Tracker uses lowest estimate.";

/** The run's Dungeon Rift, short: its affixes and reward bonus. */
function riftText(r) {
  const bonus = r.rewards == null ? "reward bonus unknown" : `rewards +${Math.round(r.rewards * 100)}%`;
  return `Rift: ${r.affixes.map(esc).join(", ")}${r.affixes.length ? " · " : ""}${bonus}`;
}

/** In a Dungeon Rift: which one. */
function riftNoteHtml(v) {
  if (!v.rift) return "";
  return `<div class="rift-note" title="${RIFT_HELP}"><b>${riftText(v.rift)}</b></div>`;
}

function oddsToggleHtml(perRun) {
  const b = (on, run, text, title) => `<button class="seg ${on ? "on" : ""}" data-odds="${run}" title="${title}">${text}</button>`;
  return `<span class="segs">${b(!perRun, 0, "per kill", "Chance each time one of them dies")}${b(perRun, 1, "per run", "Chance from all of them in one full run")}</span>`;
}

/** Which pieces dungeon lists show: wishlisted (default), missing, or all. */
function showToggleHtml(show) {
  const b = (v, text, title) => `<button class="seg ${show === v ? "on" : ""}" data-show="${v}" title="${title}">${text}</button>`;
  return `<span class="segs">${b("wanted", "wishlisted", "Pieces your builds want that you don't have")}${b("missing", "missing", "Every piece you don't have yet")}${b("all", "all", "Every piece for your class, owned or not")}</span>`;
}

/** Collection mode: while on, every missing Legendary counts as wanted. */
function collectionToggleHtml(on) {
  const title = on ? "Collection mode is on: every Legendary you don't have counts as wanted. Click to go back to your builds only."
    : "Turn on collection mode: every Legendary you don't have counts as wanted";
  return `<button class="collect ${on ? "on" : ""}" data-collection="${on ? 0 : 1}" title="${title}">Collection${on ? ": on" : ""}</button>`;
}

/** Overlay: list only Legendary (and Mystic) pieces. */
function legendaryOnlyToggleHtml(on) {
  const title = on ? "Only Legendaries are listed. Click to list every rarity." : "Click to list only Legendaries";
  return `<button class="collect ${on ? "on" : ""}" data-legendary-only="${on ? 0 : 1}" title="${title}">Legendary only</button>`;
}

/** The disciplines of a class (from the overview), each with its icon in ui/disciplines. */
function disciplinesOf(o, cls) {
  return (o.disciplines || []).filter((d) => d.class === cls);
}

function disciplineIcon(d, cls = "dicon") {
  return `<img class="${cls}" src="disciplines/${esc(d.key)}.png" alt="${esc(d.name)}" />`;
}

/** Collection mode, then a switch per discipline of the class: off hides its builds' pieces. */
function wantTogglesHtml(o, cls) {
  const off = o.settings.disciplines_off || [];
  const ds = disciplinesOf(o, cls).map((d) => {
    const on = !off.includes(d.key);
    const title = on ? `${d.name} builds: shown. Click to hide their pieces.` : `${d.name} builds: hidden. Click to show their pieces.`;
    return `<button class="disc ${on ? "on" : ""}" data-discipline="${esc(d.key)}" title="${esc(title)}">${disciplineIcon(d)}</button>`;
  }).join("");
  return `<span class="wants">${collectionToggleHtml(o.settings.collection_mode)}${ds}</span>`;
}
/** Gear event: by the hours in Settings, on, or off. `now` = on at the moment. */
function eventToggleHtml(mode, now) {
  const b = (v, text, title) => `<button class="seg ${mode === v ? "on" : ""}" data-event="${v}" title="${title}">${text}</button>`;
  return `<span class="event ${now ? "live" : ""}">Gear event${now ? " on" : ""}</span>` +
    `<span class="segs">${b("auto", "hours", "By the event hours in Settings")}${b("on", "on", "Event on now")}${b("off", "off", "No event now")}</span>`;
}

/** What an empty dungeon list says, by what it shows. */
function emptyText(show) {
  return { all: "Nothing drops here for your class.", missing: "You have everything from here." }[show] || "Nothing your builds want here.";
}

/** "×19 here" when the dungeon has more than one of them. */
function countText(m) {
  return m.count > 1 ? `×${m.count} here · ` : "";
}

document.addEventListener("click", async (e) => {
  const b = e.target.closest("[data-odds]");
  if (!b) return;
  const o = await invoke("overview");
  const run = b.dataset.odds === "1";
  if (o.settings.odds_per_run !== run) invoke("set_settings", { settings: { ...o.settings, odds_per_run: run } });
});

document.addEventListener("click", async (e) => {
  const b = e.target.closest("[data-event]");
  if (!b) return;
  const o = await invoke("overview");
  if (o.settings.gear_event !== b.dataset.event) invoke("set_settings", { settings: { ...o.settings, gear_event: b.dataset.event } });
});

document.addEventListener("click", async (e) => {
  const b = e.target.closest("[data-collection]");
  if (!b) return;
  const o = await invoke("overview");
  const on = b.dataset.collection === "1";
  if (o.settings.collection_mode !== on) invoke("set_settings", { settings: { ...o.settings, collection_mode: on } });
});

document.addEventListener("click", async (e) => {
  const b = e.target.closest("[data-legendary-only]");
  if (!b) return;
  const o = await invoke("overview");
  const on = b.dataset.legendaryOnly === "1";
  if (o.settings.overlay_legendary_only !== on) invoke("set_settings", { settings: { ...o.settings, overlay_legendary_only: on } });
});

document.addEventListener("click", async (e) => {
  const b = e.target.closest("[data-discipline]");
  if (!b) return;
  const o = await invoke("overview");
  const off = new Set(o.settings.disciplines_off || []);
  if (off.has(b.dataset.discipline)) off.delete(b.dataset.discipline);
  else off.add(b.dataset.discipline);
  invoke("set_settings", { settings: { ...o.settings, disciplines_off: [...off] } });
});

document.addEventListener("click", async (e) => {
  const b = e.target.closest("[data-show]");
  if (!b) return;
  const o = await invoke("overview");
  if (o.settings.dungeon_show !== b.dataset.show) invoke("set_settings", { settings: { ...o.settings, dungeon_show: b.dataset.show } });
});
