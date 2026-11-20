// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const dialog = window.__TAURI__.dialog;

const $ = (id) => document.getElementById(id);
const t = (k, a) => I18n.t(k, a);
const state = { secret: "", scanning: false, building: false };

// ---------- helpers ----------

function errorText(e) {
  if (e && typeof e === "object" && e.code) {
    return t("error.line", { message: t(`error.${e.code}`), detail: e.detail });
  }
  return t("error.line", { message: t("error.internal"), detail: String(e) });
}

function setStatus(el, text, isError) {
  el.textContent = text;
  el.classList.toggle("error", !!isError);
}

function parseSettings(text) {
  const out = {};
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const i = line.indexOf("=");
    if (i <= 0) throw { code: "invalid_profile", detail: line };
    out[line.slice(0, i).trim()] = line.slice(i + 1).trim();
  }
  return out;
}

function formatSettings(obj) {
  return Object.entries(obj || {}).map(([k, v]) => `${k}=${v}`).join("\n");
}

function readProfile() {
  return {
    "app-name": $("p-app-name").value.trim(),
    host: $("p-host").value.trim(),
    key: $("p-key").value.trim(),
    api: $("p-api").value.trim(),
    relay: $("p-relay").value.trim(),
    company: $("p-company").value.trim(),
    homepage: $("p-homepage").value.trim(),
    "source-url": $("p-source-url").value.trim(),
    "app-id": $("p-app-id").value.trim(),
    "default-settings": parseSettings($("p-default").value),
    "override-settings": parseSettings($("p-override").value),
    "hard-settings": parseSettings($("p-hard").value),
  };
}

function writeProfile(p) {
  $("p-app-name").value = p["app-name"] || "";
  $("p-host").value = p.host || "";
  $("p-key").value = p.key || "";
  $("p-api").value = p.api || "";
  $("p-relay").value = p.relay || "";
  $("p-company").value = p.company || "";
  $("p-homepage").value = p.homepage || "";
  $("p-source-url").value = p["source-url"] || "";
  $("p-app-id").value = p["app-id"] || p["android-id"] || "";
  $("p-default").value = formatSettings(p["default-settings"]);
  $("p-override").value = formatSettings(p["override-settings"]);
  $("p-hard").value = formatSettings(p["hard-settings"]);
}

function showTab(name) {
  document.querySelectorAll(".tab").forEach((b) => b.classList.toggle("active", b.dataset.tab === name));
  document.querySelectorAll(".panel").forEach((p) => p.classList.toggle("active", p.id === `tab-${name}`));
}

function stateText(open) {
  return t(open ? "state.open" : "state.closed");
}

// ---------- server tab ----------

function addServerRow(r) {
  const table = $("servers");
  table.hidden = false;
  const tr = document.createElement("tr");
  const announced = (r.rendezvous && r.rendezvous.rendezvous_servers) || [];
  const cells = [
    r.host,
    stateText(r.relay_open),
    stateText(r.websocket_open),
    r.api ? `${r.api.url} (HTTP ${r.api.status})` : "—",
    announced.join(", ") || "—",
  ];
  for (const c of cells) {
    const td = document.createElement("td");
    td.textContent = c;
    tr.appendChild(td);
  }
  const td = document.createElement("td");
  const use = document.createElement("button");
  use.textContent = t("ui.use");
  use.addEventListener("click", () => useServer(r));
  td.appendChild(use);
  tr.appendChild(td);
  table.querySelector("tbody").appendChild(tr);
}

function useServer(r) {
  const announced = (r.rendezvous && r.rendezvous.rendezvous_servers) || [];
  // Prefer the name the server announces; it also works outside the LAN.
  let host = announced[0] || r.host;
  host = host.replace(/:21116$/, "");
  $("p-host").value = host;
  $("probe-host").value = host;
  if (r.api) $("p-api").value = r.api.url;
  showTab("client");
  setStatus($("profile-status"), t("ui.profile.prefilled", { host }));
}

async function discover() {
  if (state.scanning) return;
  state.scanning = true;
  $("btn-discover").disabled = true;
  $("servers").querySelector("tbody").replaceChildren();
  $("servers").hidden = true;
  const bar = $("scan-progress");
  bar.hidden = false;
  bar.value = 0;
  setStatus($("scan-status"), t("ui.discover.running"));
  try {
    const networks = $("networks").value.split(/[\s,]+/).filter(Boolean);
    const found = await invoke("discover", { networks });
    setStatus($("scan-status"), found.length ? t("ui.discover.done", { count: found.length }) : t("msg.no_servers"));
  } catch (e) {
    setStatus($("scan-status"), errorText(e), true);
  } finally {
    bar.hidden = true;
    state.scanning = false;
    $("btn-discover").disabled = false;
  }
}

function renderReport(r) {
  const ul = $("probe-result");
  ul.replaceChildren();
  const add = (text, cls) => {
    const li = document.createElement("li");
    li.textContent = text;
    if (cls) li.className = cls;
    ul.appendChild(li);
  };
  if (r.rendezvous) {
    add(t("probe.rendezvous_ok", { addr: r.rendezvous.addr, rtt: r.rendezvous.rtt_ms }), "ok");
    if (r.rendezvous.rendezvous_servers.length) {
      add(t("probe.announced", { servers: r.rendezvous.rendezvous_servers.join(", ") }));
    }
  } else {
    add(t("probe.rendezvous_fail", { error: r.rendezvous_error || "-" }), "bad");
  }
  add(t("probe.relay", { state: stateText(r.relay_open) }), r.relay_open ? "ok" : "bad");
  add(t("probe.websocket", { state: stateText(r.websocket_open) }));
  add(r.api ? t("probe.api", { url: r.api.url, status: r.api.status }) : t("probe.api_none"));
  if (r.key_required === true) add(t("probe.key_required"));
  if (r.key_required === false) add(t("probe.key_not_required"), "bad");
  if (r.key_check === "accepted") add(t("probe.key_accepted"), "ok");
  if (r.key_check === "rejected") add(t("probe.key_rejected"), "bad");
}

async function probeServer() {
  const host = $("probe-host").value.trim();
  if (!host) return;
  $("btn-probe").disabled = true;
  try {
    const key = $("probe-key").value.trim() || null;
    const r = await invoke("probe_server", { host, key });
    renderReport(r);
    if (r.rendezvous) {
      $("p-host").value = host;
      if (key && r.key_check === "accepted") $("p-key").value = key;
      if (r.api) $("p-api").value = r.api.url;
    }
  } catch (e) {
    $("probe-result").replaceChildren();
    const li = document.createElement("li");
    li.className = "bad";
    li.textContent = errorText(e);
    $("probe-result").appendChild(li);
  } finally {
    $("btn-probe").disabled = false;
  }
}

// ---------- profile files ----------

const JSON_FILTER = [{ name: "JSON", extensions: ["json"] }];

async function loadProfile() {
  try {
    const path = await dialog.open({ multiple: false, filters: JSON_FILTER });
    if (!path) return;
    writeProfile(JSON.parse(await invoke("read_text_file", { path })));
    setStatus($("profile-status"), t("ui.profile.loaded", { path }));
  } catch (e) {
    setStatus($("profile-status"), errorText(e), true);
  }
}

async function saveProfile() {
  try {
    const content = JSON.stringify(readProfile(), null, 2) + "\n";
    const path = await dialog.save({ filters: JSON_FILTER, defaultPath: "profile.json" });
    if (!path) return;
    await invoke("write_text_file", { path, content });
    setStatus($("profile-status"), t("ui.profile.saved", { path }));
  } catch (e) {
    setStatus($("profile-status"), errorText(e), true);
  }
}

// ---------- outputs ----------

async function makeConfigString() {
  try {
    const r = await invoke("make_config_string", { profile: readProfile() });
    $("config-string").value = r.config;
    $("config-exe").value = r.exe_name;
  } catch (e) {
    $("config-string").value = errorText(e);
    $("config-exe").value = "";
  }
}

async function setSecret(secret) {
  const pub = await invoke("public_key_of", { secret });
  state.secret = secret;
  $("key-public").textContent = pub;
}

async function newKey() {
  const k = await invoke("generate_key");
  state.secret = k.secret;
  $("key-public").textContent = k.public;
  setStatus($("build-step"), t("ui.out.key.unsaved"));
}

async function loadKey() {
  try {
    const path = await dialog.open({ multiple: false });
    if (!path) return;
    await setSecret((await invoke("read_text_file", { path })).trim());
  } catch (e) {
    setStatus($("build-step"), errorText(e), true);
  }
}

async function saveKey() {
  if (!state.secret) return;
  try {
    const path = await dialog.save({ defaultPath: "builder.key" });
    if (!path) return;
    await invoke("write_secret_file", { path, content: state.secret + "\n" });
    setStatus($("build-step"), t("ui.out.key.saved", { path }));
  } catch (e) {
    setStatus($("build-step"), errorText(e), true);
  }
}

async function saveCustomTxt() {
  try {
    if (!state.secret) throw { code: "invalid_signing_key", detail: t("ui.out.key.missing") };
    const content = await invoke("make_custom_txt", { profile: readProfile(), secret: state.secret });
    const path = await dialog.save({ defaultPath: "custom.txt" });
    if (!path) return;
    await invoke("write_text_file", { path, content });
    setStatus($("build-step"), t("ui.out.custom.saved", { path }));
  } catch (e) {
    setStatus($("build-step"), errorText(e), true);
  }
}

function updateBackendFields() {
  const ssh = $("b-backend").value === "ssh";
  document.querySelectorAll(".ssh-only").forEach((el) => { el.hidden = !ssh; });
}

async function chooseOutDir() {
  const dir = await dialog.open({ directory: true });
  if (dir) $("b-out").value = dir;
}

function appendLog(line) {
  const log = $("build-log");
  const atBottom = log.scrollTop + log.clientHeight >= log.scrollHeight - 4;
  log.textContent += line + "\n";
  // Keep the log bounded; full logs stay on the build host.
  if (log.textContent.length > 400000) log.textContent = log.textContent.slice(-300000);
  if (atBottom) log.scrollTop = log.scrollHeight;
}

async function startBuild() {
  if (state.building) return;
  const out = $("b-out").value.trim();
  if (!out) {
    setStatus($("build-step"), t("ui.out.build.need_out"), true);
    return;
  }
  let profile;
  try {
    profile = readProfile();
  } catch (e) {
    setStatus($("build-step"), errorText(e), true);
    return;
  }
  const backend = $("b-backend").value === "ssh"
    ? {
        kind: "ssh",
        destination: $("b-dest").value.trim(),
        port: $("b-port").value ? Number($("b-port").value) : null,
        identity_file: $("b-identity").value.trim() || null,
        remote_dir: $("b-remote-dir").value.trim() || "/opt/rdcb",
      }
    : { kind: "local" };
  state.building = true;
  $("btn-build").disabled = true;
  $("build-log").textContent = "";
  $("build-artifacts").replaceChildren();
  setStatus($("build-step"), t("ui.out.build.running"));
  try {
    const artifacts = await invoke("run_build", {
      args: {
        profile,
        secret: state.secret || null,
        backend,
        tag: $("b-tag").value.trim() || null,
        rdcb_bin: $("b-rdcb-bin").value.trim() || null,
        output_dir: out,
        recipe: null,
        target: $("b-target").value,
      },
    });
    setStatus($("build-step"), t("ui.out.build.success", { count: artifacts.length }));
    for (const a of artifacts) {
      const li = document.createElement("li");
      li.textContent = t("msg.build_artifact", { path: a });
      $("build-artifacts").appendChild(li);
    }
  } catch (e) {
    setStatus($("build-step"), errorText(e), true);
  } finally {
    state.building = false;
    $("btn-build").disabled = false;
  }
}

// ---------- startup ----------

async function init() {
  const info = await invoke("locale_info");
  const sel = $("lang");
  for (const l of info.available) {
    const o = document.createElement("option");
    o.value = l;
    o.dataset.i18n = `lang.${l}`;
    sel.appendChild(o);
  }
  sel.value = info.locale;
  await I18n.load(info.locale);
  sel.addEventListener("change", () => I18n.load(sel.value));

  document.querySelectorAll(".tab").forEach((b) => b.addEventListener("click", () => showTab(b.dataset.tab)));
  $("btn-discover").addEventListener("click", discover);
  $("btn-probe").addEventListener("click", probeServer);
  $("btn-load-profile").addEventListener("click", loadProfile);
  $("btn-save-profile").addEventListener("click", saveProfile);
  $("btn-config").addEventListener("click", makeConfigString);
  $("btn-key-new").addEventListener("click", newKey);
  $("btn-key-load").addEventListener("click", loadKey);
  $("btn-key-save").addEventListener("click", saveKey);
  $("btn-custom-txt").addEventListener("click", saveCustomTxt);
  $("b-backend").addEventListener("change", updateBackendFields);
  $("btn-out-dir").addEventListener("click", chooseOutDir);
  $("btn-build").addEventListener("click", startBuild);
  updateBackendFields();

  await listen("scan-event", ({ payload }) => {
    const bar = $("scan-progress");
    if (payload.event === "started") bar.max = Math.max(payload.total, 1);
    if (payload.event === "progress") bar.value = payload.done;
    if (payload.event === "found") addServerRow(payload.report);
  });
  await listen("build-event", ({ payload }) => {
    if (payload.event === "step") {
      setStatus($("build-step"), t("ui.out.build.step", { name: t(`step.${payload.name}`) }));
      appendLog(t("msg.build_step", { name: payload.name }));
    } else if (payload.event === "log") {
      appendLog(payload.line);
    } else if (payload.event === "reconnecting") {
      appendLog(t("msg.build_reconnect", { attempt: payload.attempt }));
    }
  });

  try {
    $("networks").value = (await invoke("local_networks")).join(", ");
  } catch (e) {
    setStatus($("scan-status"), errorText(e), true);
  }
}

init();
