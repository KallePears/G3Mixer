const tauri = window.__TAURI__;
const send = (request) =>
  tauri.core.invoke("send", { request }).catch((e) => console.error("G3 Mixer rejected", request, e));
const $ = (id) => document.getElementById(id);
const SEGMENTS = 10;
const DESIGN = { width: 1080, height: 660 };
let zoom = 1;

function fit() {
  zoom = Math.min(innerWidth / DESIGN.width, innerHeight / DESIGN.height);
  document.documentElement.style.setProperty("--zoom", zoom);
}
fit();
addEventListener("resize", fit);

function box(el) {
  const r = el.getBoundingClientRect();
  return {
    left: r.left / zoom,
    right: r.right / zoom,
    top: r.top / zoom,
    bottom: r.bottom / zoom,
    width: r.width / zoom,
    height: r.height / zoom,
  };
}
const clamp = (v) => Math.min(100, Math.max(0, v));

let state = null;
let dragging = -1;
let lastNotice = 0;
const strips = [];

function buildStrips() {
  const tpl = $("strip-template");
  for (let i = 0; i < 4; i++) {
    const node = tpl.content.firstElementChild.cloneNode(true);
    const ladder = node.querySelector(".ladder");
    for (let s = 0; s < SEGMENTS; s++) ladder.appendChild(document.createElement("i"));
    const strip = {
      node,
      name: node.querySelector(".name"),
      readout: node.querySelector(".readout"),
      fader: node.querySelector(".fader"),
      slot: node.querySelector(".slot"),
      cap: node.querySelector(".cap"),
      leds: [...ladder.children],
      mute: node.querySelector(".mute"),
      apps: node.querySelector(".apps"),
      rest: node.querySelector(".rest"),
      local: null,
    };
    wireStrip(strip, i);
    strips.push(strip);
    $("console").appendChild(node);
  }
}

function wireStrip(strip, i) {
  let pending = null;
  let timer = null;
  const sendLevel = (value) => {
    pending = value;
    if (timer) return;
    send({ type: "level", fader: i, value });
    timer = setTimeout(() => {
      timer = null;
      if (pending !== null && pending !== value) send({ type: "level", fader: i, value: pending });
    }, 30);
  };
  const valueAt = (y) => {
    const r = strip.slot.getBoundingClientRect();
    return clamp(Math.round(((r.bottom - y) / r.height) * 100));
  };
  const set = (v) => {
    strip.local = v;
    paintLevel(strip, v);
    sendLevel(v);
  };
  strip.fader.addEventListener("pointerdown", (e) => {
    dragging = i;
    strip.fader.setPointerCapture(e.pointerId);
    strip.fader.focus();
    set(valueAt(e.clientY));
  });
  strip.fader.addEventListener("pointermove", (e) => {
    if (dragging === i) set(valueAt(e.clientY));
  });
  const end = () => {
    if (dragging !== i) return;
    dragging = -1;
    if (strip.local !== null) send({ type: "level", fader: i, value: strip.local });
    setTimeout(() => { strip.local = null; }, 250);
  };
  strip.fader.addEventListener("pointerup", end);
  strip.fader.addEventListener("pointercancel", end);
  strip.fader.addEventListener("wheel", (e) => {
    e.preventDefault();
    const base = strip.local ?? state?.faders[i].level ?? 0;
    set(clamp(base + (e.deltaY < 0 ? 2 : -2)));
    clearTimeout(strip.wheelTimer);
    strip.wheelTimer = setTimeout(() => { strip.local = null; }, 400);
  }, { passive: false });
  strip.fader.addEventListener("keydown", (e) => {
    const step = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1, PageUp: 10, PageDown: -10 }[e.key];
    const jump = { Home: 0, End: 100 }[e.key];
    if (step === undefined && jump === undefined) return;
    e.preventDefault();
    const base = strip.local ?? state?.faders[i].level ?? 0;
    set(jump ?? clamp(base + step));
    clearTimeout(strip.keyTimer);
    strip.keyTimer = setTimeout(() => { strip.local = null; }, 400);
  });
  strip.mute.addEventListener("click", () => send({ type: "toggle_mute", fader: i }));
  strip.name.addEventListener("keydown", (e) => {
    if (e.key === "Enter") strip.name.blur();
    if (e.key === "Escape") { strip.name.value = state.faders[i].name; strip.name.blur(); }
  });
  strip.name.addEventListener("blur", () => {
    const name = strip.name.value.trim();
    if (name && state && name !== state.faders[i].name) send({ type: "rename", fader: i, name });
    else if (state) strip.name.value = state.faders[i].name;
  });
}

function paintLevel(strip, level) {
  strip.readout.textContent = level;
  strip.cap.style.bottom = `${level}%`;
  strip.fader.setAttribute("aria-valuenow", level);
  const lit = Math.min(SEGMENTS, Math.floor(level / 10));
  strip.leds.forEach((led, k) => led.classList.toggle("lit", k < lit));
}

function render(s) {
  state = s;
  $("status").classList.toggle("on", s.connected);
  $("status-text").textContent = s.connected
    ? "G3 connected"
    : "G3 disconnected.";
  const mic = $("mic");
  mic.hidden = !s.mic_connected;
  mic.classList.toggle("low", s.mic != null && s.mic <= 10);
  if (s.mic != null) {
    const level = document.createElement("span");
    level.className = "level";
    level.textContent = `(${s.mic}%)`;
    $("mic-text").replaceChildren("PD500W connected ", level);
  } else {
    $("mic-text").replaceChildren("PD500W connected");
  }
  $("arena-banner").hidden = !s.arena;
  $("audio-banner").hidden = s.audio_ok;
  $("auto").checked = s.auto;
  setTheme(s.dark);
  $("show-levels").checked = !!s.show_levels;
  document.body.classList.toggle("levels", !!s.show_levels);
  if (!lights || Date.now() - lightsEditedAt > 500) {
    lights = s.lights;
    paintLights(lights);
  }
  $("login").checked = s.login;

  s.faders.forEach((f, i) => {
    const strip = strips[i];
    strip.node.classList.toggle("muted", f.muted);
    if (document.activeElement !== strip.name) strip.name.value = f.name;
    strip.fader.setAttribute("aria-label", `${f.name} volume`);
    if (strip.local === null) paintLevel(strip, f.level);
    strip.mute.setAttribute("aria-pressed", f.muted);
    strip.mute.textContent = f.muted ? "Muted" : "Mute";
    strip.rest.hidden = !f.everything_else;
    strip.apps.replaceChildren(...f.apps.map((a) => appChip(a, i)));
  });

  renderDevices(s);
  paintPads(s);
  paintSong(s);

  if (s.notice_id !== lastNotice) {
    const first = lastNotice === 0 && !s.notice;
    lastNotice = s.notice_id;
    if (!first && s.notice) toast(s.notice);
  }
}

function appChip(app, fader) {
  const li = document.createElement("li");
  const b = document.createElement("button");
  b.textContent = app.name;
  b.className = app.playing ? "playing" : app.running ? "" : "idle";
  b.title = app.running ? app.exe : `${app.exe} (not running)`;
  b.addEventListener("click", (e) => openMoveMenu(app, fader, e.currentTarget));
  li.appendChild(b);
  return li;
}

function openMoveMenu(app, fader, anchor) {
  const menu = $("move-menu");
  const head = document.createElement("p");
  head.textContent = `Move ${app.name} to`;
  const items = state.faders.map((f, i) => {
    const b = document.createElement("button");
    b.setAttribute("role", "menuitem");
    b.append(f.everything_else ? `${f.name} (with everything else)` : f.name);
    b.disabled = i === fader;
    b.addEventListener("click", () => {
      send({ type: "assign", exe: app.exe, fader: i });
      closeMenu();
    });
    return b;
  });
  menu.replaceChildren(head, ...items);
  menu.hidden = false;
  const r = box(anchor);
  const m = box(menu);
  menu.style.left = `${Math.min(innerWidth / zoom - m.width - 8, Math.max(8, r.left))}px`;
  const below = r.bottom + 6;
  menu.style.top = `${below + m.height > innerHeight / zoom ? r.top - m.height - 6 : below}px`;
  items.find((b) => !b.disabled)?.focus();
}

function closeMenu() {
  $("move-menu").hidden = true;
}

document.addEventListener("pointerdown", (e) => {
  if (!$("move-menu").hidden && !$("move-menu").contains(e.target)) closeMenu();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeMenu();
});

function renderDevices(s) {
  const list = $("devices");
  $("devices-empty").hidden = s.outputs.length > 0;
  const ranked = s.outputs.filter((o) => o.rank !== null).length;
  list.replaceChildren(...s.outputs.map((o) => {
    const li = document.createElement("li");
    li.className = `device${o.current ? " current" : ""}${o.connected ? "" : " away"}`;
    const order = document.createElement("span");
    order.className = "order";
    order.textContent = o.rank !== null ? o.rank + 1 : "";
    const info = document.createElement("span");
    info.className = "device-name";
    const { kind, name: label } = splitDeviceName(o.name);
    const name = document.createElement("strong");
    name.textContent = label;
    const sub = document.createElement("small");
    sub.textContent = !o.connected
      ? `${kind}, not connected`
      : o.current ? `${kind}, playing now`
      : o.fallback ? `${kind}, backup when nothing ranked is connected` : kind;
    info.append(name, sub);
    const tools = document.createElement("span");
    tools.className = "tools";
    const tool = (label, title, onClick, disabled = false) => {
      const b = document.createElement("button");
      b.type = "button";
      b.textContent = label;
      b.title = title;
      b.disabled = disabled;
      b.setAttribute("aria-label", `${title}: ${name.textContent}`);
      b.addEventListener("click", onClick);
      return b;
    };
    const rank = (step) => () => send({ type: "rank", id: o.id, step });
    if (o.connected && !o.current) tools.append(tool("Use now", "Play through this device now", () => send({ type: "output", id: o.id })));
    if (o.rank !== null) {
      tools.append(
        tool("↑", "Rank higher", rank("up"), o.rank === 0),
        tool("↓", "Rank lower", rank("down"), o.rank === ranked - 1),
        tool("Remove", "Remove from ranking", rank("remove")),
      );
    } else if (!o.fallback) {
      tools.append(tool("Rank", "Add to ranking", rank("add")));
    }
    li.append(order, info, tools);
    return li;
  }));
}

function setTheme(dark) {
  $("dark").checked = dark;
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  try { localStorage.setItem("theme", dark ? "dark" : "light"); } catch (e) {}
}

const PALETTE = [
  ["Orange", "#FFA959"], ["Yellow", "#FFDD00"], ["Green", "#00F87C"], ["Blue", "#0077FF"],
  ["Purple", "#7B5EFF"], ["Pink", "#FF2EE7"], ["Red", "#FF3062"], ["Cyan", "#01FFF7"],
];
let lights = null;
let lightsTimer = null;
let lightsEditedAt = 0;
const lightControls = [];

function sendLights(patch) {
  lights = { ...lights, ...patch };
  lightsEditedAt = Date.now();
  paintLights(lights);
  clearTimeout(lightsTimer);
  lightsTimer = setTimeout(() => send({ type: "lights", lights }), 25);
}

function radioGroup(container, items, key) {
  const buttons = items.map(([value, label, color]) => {
    const b = document.createElement("button");
    b.type = "button";
    b.setAttribute("role", "radio");
    b.dataset.value = String(value);
    if (color) {
      b.className = "swatch";
      b.style.setProperty("--sw", color);
      b.setAttribute("aria-label", label);
      b.title = label;
    } else {
      b.textContent = label;
    }
    b.addEventListener("click", () => sendLights({ [key]: value }));
    container.appendChild(b);
    return b;
  });
  container.addEventListener("keydown", (e) => {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const usable = buttons.filter((b) => !b.disabled);
    const at = usable.indexOf(document.activeElement);
    const next = usable[(at + step + usable.length) % usable.length];
    next.focus();
    next.click();
  });
  return (value, taken = []) => {
    for (const b of buttons) {
      const on = b.dataset.value === String(value);
      b.setAttribute("aria-checked", on);
      b.tabIndex = on ? 0 : -1;
      b.disabled = !on && taken.map(String).includes(b.dataset.value);
    }
  };
}

function buildLights() {
  const colors = (indices) => indices.map((i) => [i, ...PALETTE[i]]);
  const add = (id, items, key, taken) => {
    const update = radioGroup($(id), items, key);
    lightControls.push((l) => update(l[key], taken ? taken(l) : []));
  };
  add("ring-mode", [["sound", "Reacts to sound"], ["solid", "Solid"], ["breathing", "Breathing"], ["off", "Off"]], "ring");
  add("ring-style", [[1, "1"], [2, "2"], [3, "3"]], "style");
  add("ring-color", colors([0, 2, 4, 6]), "ring_color");
  const all = colors([0, 1, 2, 3, 4, 5, 6, 7]);
  add("color-live", all, "live", (l) => [l.personal, l.chat]);
  add("color-personal", all, "personal", (l) => [l.live, l.chat]);
  add("color-chat", all, "chat", (l) => [l.live, l.personal]);
  add("color-muted", colors([0, 1, 5, 6]), "muted");
  add("color-unmuted", [...colors([2, 4, 3]), [7, "White", "#FFFFFF"]], "unmuted");
  add("keys-off", [[true, "White"], [false, "Dark"]], "keys_white");
  $("brightness").addEventListener("input", (e) => sendLights({ brightness: Number(e.target.value) }));
}

function paintLights(l) {
  for (const update of lightControls) update(l);
  $("style-row").hidden = l.ring !== "sound";
  $("ring-color-row").hidden = l.ring !== "solid" && l.ring !== "breathing";
  if (document.activeElement !== $("brightness")) $("brightness").value = l.brightness;
  $("brightness-value").textContent = l.brightness;
}

const PAD_ACTIONS = [
  ["none", "Nothing"],
  ["play_pause", "Play or pause music"],
  ["next_track", "Next track"],
  ["previous_track", "Previous track"],
  ["mic_mute", "Mute microphone"],
  ["mute_fader", "Mute a fader"],
  ["output", "Switch output"],
  ["shortcut", "Keyboard shortcut"],
  ["open", "Open an app or website"],
];
const padKeys = [];
let pads = null;
let openPad = -1;
let popSig = "";
const padEditedAt = [0, 0, 0, 0];

function splitDeviceName(full) {
  const parts = full.match(/^(.*?) \((.*)\)$/);
  return parts ? { kind: parts[1], name: parts[2] } : { kind: "Output", name: full };
}

function deviceName(o) {
  return splitDeviceName(o.name).name;
}

function padSummary(a) {
  switch (a.kind) {
    case "play_pause": return "Play / Pause";
    case "next_track": return "Next track";
    case "previous_track": return "Previous track";
    case "mic_mute": return "Mute mic";
    case "mute_fader": return `Mute ${state?.faders[a.fader]?.name ?? "fader"}`;
    case "output": {
      const o = state?.outputs.find((x) => x.id === a.id);
      return o ? deviceName(o) : "Switch output";
    }
    case "shortcut": return a.label || "Shortcut";
    case "open": {
      if (a.label && a.label.trim()) return a.label.trim();
      const t = (a.target || "").trim().replace(/^"|"$/g, "").trim();
      if (!t) return "Open…";
      if (/^https?:\/\//i.test(t)) {
        try { return new URL(t).hostname.replace(/^www\./, ""); } catch (e) {}
      }
      return t.split(/[\\/]/).pop().replace(/\.(exe|lnk)$/i, "");
    }
    default: return "Choose action";
  }
}

function freshAction(kind) {
  if (kind === "mute_fader") return { kind, fader: 0 };
  if (kind === "output") return { kind, id: state?.outputs.find((o) => o.connected)?.id ?? "" };
  if (kind === "shortcut") return { kind, keys: [], label: "" };
  if (kind === "open") return { kind, target: "", label: "" };
  return { kind };
}

function setPad(k, action) {
  pads[k] = action;
  padEditedAt[k] = Date.now();
  paintPadKey(k);
  if (openPad === k) paintPop();
  send({ type: "pad", pad: k, action });
}

function buildPads() {
  for (const [value, text] of PAD_ACTIONS) $("pad-select").add(new Option(text, value));
  $("pad-select").addEventListener("change", (e) => setPad(openPad, freshAction(e.target.value)));
  for (let k = 0; k < 4; k++) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "pad-key";
    b.setAttribute("aria-haspopup", "dialog");
    b.setAttribute("aria-expanded", "false");
    const num = document.createElement("span");
    num.className = "num";
    num.textContent = `Pad ${k + 1}`;
    const what = document.createElement("span");
    what.className = "what";
    b.append(num, what);
    b.addEventListener("click", () => (openPad === k ? closePop() : openPop(k)));
    $("pad-grid").appendChild(b);
    padKeys.push({ b, what });
  }
}

function openPop(k) {
  openPad = k;
  padKeys.forEach((p, i) => p.b.setAttribute("aria-expanded", i === k));
  const pop = $("pad-pop");
  $("pad-pop-title").textContent = `Pad ${k + 1}`;
  popSig = "";
  paintPop();
  pop.hidden = false;
  const r = box(padKeys[k].b);
  const w = pop.offsetWidth;
  const h = pop.offsetHeight;
  let left = r.left - w - 12;
  if (left < 8) left = Math.min(innerWidth / zoom - w - 8, r.right + 12);
  const top = Math.max(8, Math.min(innerHeight / zoom - h - 8, r.top));
  pop.style.left = `${left}px`;
  pop.style.top = `${top}px`;
  $("pad-select").focus();
}

function closePop() {
  if (openPad < 0) return;
  const k = openPad;
  openPad = -1;
  $("pad-pop").hidden = true;
  padKeys.forEach((p) => p.b.setAttribute("aria-expanded", "false"));
  padKeys[k].b.focus();
}

document.addEventListener("pointerdown", (e) => {
  if (openPad < 0) return;
  if ($("pad-pop").contains(e.target) || padKeys[openPad].b.contains(e.target)) return;
  closePop();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && openPad >= 0 && !document.activeElement.classList.contains("recording")) closePop();
});

function keyName(e) {
  if (e.code.startsWith("Key")) return e.code.slice(3);
  if (e.code.startsWith("Digit")) return e.code.slice(5);
  if (e.key === " ") return "Space";
  return e.key.length === 1 ? e.key.toUpperCase() : e.key;
}

function note(text) {
  const n = document.createElement("small");
  n.textContent = text;
  return n;
}

function padDetail(k, a) {
  if (a.kind === "mute_fader") {
    const sel = document.createElement("select");
    sel.setAttribute("aria-label", "Fader");
    state.faders.forEach((f, i) => sel.add(new Option(f.name, i)));
    sel.value = a.fader;
    sel.addEventListener("change", () => setPad(k, { kind: "mute_fader", fader: Number(sel.value) }));
    return [sel, note("The pad lights red while that fader is muted.")];
  }
  if (a.kind === "output") {
    const sel = document.createElement("select");
    sel.setAttribute("aria-label", "Output device");
    for (const o of state.outputs) sel.add(new Option(deviceName(o) + (o.connected ? "" : " (not connected)"), o.id));
    if (a.id && !state.outputs.some((o) => o.id === a.id)) sel.add(new Option("Saved device (not connected)", a.id));
    sel.value = a.id;
    sel.addEventListener("change", () => setPad(k, { kind: "output", id: sel.value }));
    return [sel, note("Turns off automatic switching.")];
  }
  if (a.kind === "shortcut") {
    const input = document.createElement("input");
    input.type = "text";
    input.readOnly = true;
    input.value = a.label;
    input.placeholder = "Click here, then press the keys";
    input.setAttribute("aria-label", "Shortcut");
    input.addEventListener("focus", () => input.classList.add("recording"));
    input.addEventListener("blur", () => { input.classList.remove("recording"); input.value = pads[k].label ?? ""; });
    input.addEventListener("keydown", (e) => {
      if (e.key === "Tab") return;
      e.preventDefault();
      if (e.key === "Escape") return input.blur();
      const mods = [[e.ctrlKey, 0x11, "Ctrl"], [e.shiftKey, 0x10, "Shift"], [e.altKey, 0x12, "Alt"], [e.metaKey, 0x5b, "Win"]].filter((m) => m[0]);
      if (["Control", "Shift", "Alt", "Meta"].includes(e.key)) {
        input.value = mods.map((m) => m[2]).join(" + ") + " + …";
        return;
      }
      const keys = [...mods.map((m) => m[1]), e.keyCode];
      const label = [...mods.map((m) => m[2]), keyName(e)].join(" + ");
      setPad(k, { kind: "shortcut", keys, label });
      input.blur();
    });
    return [input, note("Doesn't reach apps running as administrator.")];
  }
  if (a.kind === "open") {
    const field = (value, placeholder, label, key) => {
      const input = document.createElement("input");
      input.type = "text";
      input.value = value ?? "";
      input.placeholder = placeholder;
      input.spellcheck = false;
      input.maxLength = key === "label" ? 24 : 512;
      input.setAttribute("aria-label", label);
      input.addEventListener("change", () => {
        if (input.value !== (pads[k][key] ?? "")) setPad(k, { ...pads[k], [key]: input.value });
      });
      input.addEventListener("keydown", (e) => { if (e.key === "Enter") input.blur(); });
      return input;
    };
    return [
      field(a.target, "C:\\Path\\To\\App.exe or https://…", "App or website", "target"),
      field(a.label, "Name on the pad (optional)", "Pad name", "label"),
    ];
  }
  if (a.kind === "mic_mute") return [note("Mutes your Windows default microphone. The pad lights red while muted.")];
  return [];
}

function paintPadKey(k) {
  const a = pads[k];
  padKeys[k].what.textContent = padSummary(a);
  padKeys[k].b.classList.toggle("empty", a.kind === "none");
  padKeys[k].b.setAttribute("aria-label", `Pad ${k + 1}: ${padSummary(a)}. Change action`);
}

function paintPop() {
  if (openPad < 0) return;
  const a = pads[openPad];
  $("pad-select").value = a.kind;
  const sig = JSON.stringify([openPad, a, state.faders.map((f) => f.name), state.outputs.map((o) => [o.id, o.connected])]);
  const detail = $("pad-detail");
  if (sig === popSig || detail.contains(document.activeElement)) return;
  popSig = sig;
  detail.replaceChildren(...padDetail(openPad, a));
}

function paintPads(s) {
  if (!pads) pads = s.pads.map((a) => ({ ...a }));
  for (let k = 0; k < 4; k++) {
    if (Date.now() - padEditedAt[k] > 500) pads[k] = s.pads[k];
    paintPadKey(k);
    padKeys[k].b.classList.toggle("lit", Boolean(s.pad_lights?.[k]));
  }
  paintPop();
  $("noise-key").setAttribute("aria-pressed", s.noise > 0);
  $("noise-state").textContent = s.noise > 0 ? `Level ${s.noise}` : "Off";
  $("monitor-key").setAttribute("aria-pressed", s.monitor);
  $("monitor-state").textContent = s.monitor ? "On" : "Off";
}

$("noise-key").addEventListener("click", () => send({ type: "step_noise" }));
$("monitor-key").addEventListener("click", () => send({ type: "toggle_monitor" }));

function paintSong(s) {
  $("presence").checked = !!s.presence;
  $("scaling").checked = !!s.scaling;
  $("now-playing").hidden = !s.presence;
  const song = s.song;
  $("np-title").textContent = song ? song.title : "Nothing playing";
  $("np-artist").textContent = song ? song.artist : "";
  $("np-album").textContent = song ? song.album : "";
  const cover = song && song.cover;
  $("np-cover").hidden = !cover;
  if (cover && $("np-cover").src !== cover) $("np-cover").src = cover;
}

const setting = (name, on) => send({ type: "setting", setting: name, on });

let toastTimer = null;
function toast(text) {
  const t = $("toast");
  t.textContent = text;
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, 4200);
}

$("auto").addEventListener("change", (e) => setting("auto_output", e.target.checked));
$("dark").addEventListener("change", (e) => {
  setTheme(e.target.checked);
  setting("dark", e.target.checked);
});
$("show-levels").addEventListener("change", (e) => {
  document.body.classList.toggle("levels", e.target.checked);
  setting("show_levels", e.target.checked);
});
$("presence").addEventListener("change", (e) => {
  $("now-playing").hidden = !e.target.checked;
  setting("presence", e.target.checked);
});
$("scaling").addEventListener("change", (e) => setting("scaling", e.target.checked));
$("login").addEventListener("change", (e) => setting("login", e.target.checked));
$("open-settings").addEventListener("click", () => $("settings").showModal());

const tabs = [...document.querySelectorAll('[role="tab"]')];
function selectTab(tab) {
  for (const t of tabs) {
    const on = t === tab;
    t.setAttribute("aria-selected", on);
    t.tabIndex = on ? 0 : -1;
    $(t.getAttribute("aria-controls")).hidden = !on;
  }
}
tabs.forEach((tab, i) => {
  tab.addEventListener("click", () => selectTab(tab));
  tab.addEventListener("keydown", (e) => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const next = tabs[(i + step + tabs.length) % tabs.length];
    selectTab(next);
    next.focus();
  });
});
$("reset-routing").addEventListener("click", () => send({ type: "reset_routing" }));
$("close-arena").addEventListener("click", () => send({ type: "close_arena" }));

buildStrips();
buildLights();
buildPads();
tauri.event.listen("state", (e) => render(e.payload));
tauri.core.invoke("get_state").then(render).catch((e) => console.error("Couldn't load the current state", e));
