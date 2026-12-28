"use strict";

const $ = (id) => document.getElementById(id);

let services = [];
let editing = null; // The name of the service being edited, or null when adding
let currentTab = "overview";
let toastTimer = null;
let authenticated = false;

class Unauthorized extends Error {}

// ---------- Helpers ----------

async function api(path, options = {}) {
  const res = await fetch(path, {
    headers: { "Content-Type": "application/json" },
    ...options,
  });

  const text = await res.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch (e) {
    data = null;
  }

  if (res.status === 401) {
    showLogin();
    throw new Unauthorized("Unauthorized");
  }

  if (!res.ok) {
    const message = data && data.error ? data.error : text || res.statusText;
    throw new Error(message);
  }

  return data;
}

function toast(message, kind = "ok") {
  const el = $("toast");
  el.textContent = message;
  el.className = "toast " + kind;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.add("hidden"), 4000);
}

function formatBytes(n) {
  if (!n) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return (i === 0 ? v : v.toFixed(1)) + " " + units[i];
}

function formatDuration(secs) {
  const s = Math.floor(secs % 60);
  const m = Math.floor((secs / 60) % 60);
  const h = Math.floor((secs / 3600) % 24);
  const d = Math.floor(secs / 86400);
  const parts = [];
  if (d) parts.push(d + "d");
  if (h) parts.push(h + "h");
  if (m) parts.push(m + "m");
  parts.push(s + "s");
  return parts.join(" ");
}

function escapeHtml(s) {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

// ---------- Session ----------

function showLogin() {
  authenticated = false;
  $("login").classList.remove("hidden");
  $("logout").classList.add("hidden");
  $("l-password").value = "";
}

function showApp() {
  authenticated = true;
  $("login").classList.add("hidden");
  $("logout").classList.remove("hidden");
  $("a-username").value = $("a-username").value || "";
  showTab(currentTab);
}

async function refreshSession() {
  const res = await fetch("/api/session");
  if (!res.ok) return false;
  const info = await res.json();
  $("a-username").value = info.username;
  return info.authenticated;
}

async function submitLogin(event) {
  event.preventDefault();

  try {
    await fetch("/api/login", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        username: $("l-username").value,
        password: $("l-password").value,
      }),
    }).then(async (res) => {
      if (!res.ok) {
        const data = await res.json().catch(() => null);
        throw new Error((data && data.error) || res.statusText);
      }
    });

    $("l-password").value = "";
    authenticated = true;
    await refreshSession();
    showApp();
    toast("Signed in");
  } catch (e) {
    toast(e.message, "error");
  }
}

async function logout() {
  try {
    await fetch("/api/logout", { method: "POST" });
  } finally {
    showLogin();
  }
}

async function submitAccount(event) {
  event.preventDefault();

  const username = $("a-username").value.trim();
  const password = $("a-password").value;
  const current = $("a-current").value;

  if (!username || !password) {
    toast("The username and the new password are required", "error");
    return;
  }

  try {
    await api("/api/account", {
      method: "PUT",
      body: JSON.stringify({
        username,
        password,
        current_password: current,
      }),
    });

    $("a-password").value = "";
    $("a-current").value = "";
    toast("Credentials updated. Sign in with the new ones");
    showLogin();
  } catch (e) {
    if (!(e instanceof Unauthorized)) toast(e.message, "error");
  }
}

// ---------- Tabs ----------

function showTab(name) {
  currentTab = name;
  document.querySelectorAll(".tab-button").forEach((b) => {
    b.classList.toggle("active", b.dataset.tab === name);
  });
  document.querySelectorAll(".tab").forEach((t) => {
    t.classList.toggle("active", t.id === "tab-" + name);
  });

  if (name === "services") {
    refreshServices();
  } else if (name === "config") {
    loadConfig();
  } else if (name === "overview") {
    refreshOverview();
  }
}

// ---------- Overview ----------

async function refreshOverview() {
  const o = await api("/api/overview");

  $("meta-version").textContent = "v" + o.version;
  $("meta-uptime").textContent = "up " + formatDuration(o.uptime_secs);

  const cards = [
    ["Services", o.services],
    ["Connected", o.connected + " / " + o.services],
    ["Active connections", o.connections],
    ["Total connections", o.total_connections],
    ["Traffic in", formatBytes(o.bytes_in)],
    ["Traffic out", formatBytes(o.bytes_out)],
  ];

  $("cards").innerHTML = cards
    .map(
      ([label, value]) =>
        `<div class="card"><div class="label">${label}</div><div class="value">${value}</div></div>`
    )
    .join("");

  const rows = [
    ["Bind address", o.bind_addr],
    ["Transport", o.transport],
    ["Heartbeat interval", o.heartbeat_interval + "s"],
    ["Hot reload", o.hot_reload ? "enabled" : "disabled"],
    ["Configuration file", o.config_path],
  ];

  $("runtime").innerHTML = rows
    .map(([k, v]) => `<tr><td>${k}</td><td>${escapeHtml(String(v))}</td></tr>`)
    .join("");
}

// ---------- Services ----------

async function refreshServices() {
  services = await api("/api/services");
  renderServices();
}

function renderServices() {
  const body = $("services-body");
  $("services-empty").classList.toggle("hidden", services.length !== 0);

  body.innerHTML = services
    .map((s) => {
      const status = s.connected
        ? '<span class="badge online">online</span>'
        : '<span class="badge offline">offline</span>';
      return `<tr>
        <td><strong>${escapeHtml(s.name)}</strong></td>
        <td>${s.type}</td>
        <td>${escapeHtml(s.bind_addr)}</td>
        <td>${status}</td>
        <td class="num">${s.connections}</td>
        <td class="num">${s.total_connections}</td>
        <td class="num">${formatBytes(s.bytes_in)}</td>
        <td class="num">${formatBytes(s.bytes_out)}</td>
        <td class="num">
          <button data-action="edit" data-name="${escapeHtml(s.name)}">Edit</button>
          <button class="danger" data-action="delete" data-name="${escapeHtml(s.name)}">Delete</button>
        </td>
      </tr>`;
    })
    .join("");

  body.querySelectorAll("button[data-action]").forEach((b) => {
    b.addEventListener("click", () => {
      if (b.dataset.action === "edit") {
        openServiceModal(b.dataset.name);
      } else {
        removeService(b.dataset.name);
      }
    });
  });
}

function openServiceModal(name) {
  editing = name || null;
  const service = name ? services.find((s) => s.name === name) : null;

  $("modal-title").textContent = service ? "Edit service" : "Add service";
  $("f-name").value = service ? service.name : "";
  $("f-name").disabled = !!service;
  $("f-type").value = service ? service.type : "tcp";
  $("f-bind").value = service ? service.bind_addr : "";
  $("f-token").value = "";
  $("f-token").placeholder = service
    ? "leave blank to keep the current token"
    : "optional if default_token is set";
  $("f-keep-token").parentElement.classList.toggle("hidden", !service);
  $("f-keep-token").checked = !!service;

  $("modal").classList.remove("hidden");
  $("f-name").focus();
}

function closeServiceModal() {
  $("modal").classList.add("hidden");
  editing = null;
}

async function submitService(event) {
  event.preventDefault();

  const name = $("f-name").value.trim();
  const bind_addr = $("f-bind").value.trim();
  const token = $("f-token").value;
  const keepToken = $("f-keep-token").checked;

  if (!bind_addr) {
    toast("The bind address is required", "error");
    return;
  }

  try {
    if (editing) {
      await api("/api/services/" + encodeURIComponent(editing), {
        method: "PUT",
        body: JSON.stringify({
          type: $("f-type").value,
          bind_addr,
          token: token ? token : null,
          keep_token: keepToken || !token,
        }),
      });
      toast(`Service "${editing}" updated`);
    } else {
      if (!name) {
        toast("The service name is required", "error");
        return;
      }
      await api("/api/services", {
        method: "POST",
        body: JSON.stringify({
          name,
          type: $("f-type").value,
          bind_addr,
          token: token ? token : null,
        }),
      });
      toast(`Service "${name}" added`);
    }

    closeServiceModal();
    await refreshServices();
  } catch (e) {
    if (!(e instanceof Unauthorized)) toast(e.message, "error");
  }
}

async function removeService(name) {
  if (!confirm(`Delete the service "${name}"?`)) return;

  try {
    await api("/api/services/" + encodeURIComponent(name), { method: "DELETE" });
    toast(`Service "${name}" deleted`);
    await refreshServices();
  } catch (e) {
    if (!(e instanceof Unauthorized)) toast(e.message, "error");
  }
}

// ---------- Configuration ----------

async function loadConfig() {
  try {
    const res = await fetch("/api/config");
    if (res.status === 401) {
      showLogin();
      return;
    }
    if (!res.ok) {
      const text = await res.text();
      throw new Error(text || res.statusText);
    }
    $("config-editor").value = await res.text();
  } catch (e) {
    toast("Failed to load the configuration: " + e.message, "error");
  }
}

async function saveConfig() {
  try {
    const data = await api("/api/config", {
      method: "PUT",
      body: $("config-editor").value,
    });
    toast(
      data && data.hot_reload
        ? "Configuration saved and applied"
        : "Configuration saved. Restart rathole to apply it"
    );
  } catch (e) {
    if (!(e instanceof Unauthorized)) {
      toast("Invalid configuration: " + e.message, "error");
    }
  }
}

async function validateConfig() {
  try {
    await api("/api/config/validate", {
      method: "POST",
      body: $("config-editor").value,
    });
    toast("The configuration is valid");
  } catch (e) {
    if (!(e instanceof Unauthorized)) {
      toast("Invalid configuration: " + e.message, "error");
    }
  }
}

// ---------- Bootstrap ----------

document.querySelectorAll(".tab-button").forEach((b) => {
  b.addEventListener("click", () => showTab(b.dataset.tab));
});

$("add-service").addEventListener("click", () => openServiceModal(null));
$("modal-cancel").addEventListener("click", closeServiceModal);
$("service-form").addEventListener("submit", submitService);
$("save-config").addEventListener("click", saveConfig);
$("validate-config").addEventListener("click", validateConfig);
$("reload-config").addEventListener("click", loadConfig);
$("login-form").addEventListener("submit", submitLogin);
$("account-form").addEventListener("submit", submitAccount);
$("logout").addEventListener("click", logout);

$("modal").addEventListener("click", (e) => {
  if (e.target === $("modal")) closeServiceModal();
});

async function tick() {
  try {
    if (authenticated) {
      if (currentTab === "overview") {
        await refreshOverview();
      } else if (currentTab === "services") {
        await refreshServices();
      }
    }
  } catch (e) {
    if (!(e instanceof Unauthorized)) console.error(e);
  } finally {
    setTimeout(tick, 2000);
  }
}

(async () => {
  try {
    if (await refreshSession()) {
      showApp();
    } else {
      showLogin();
    }
  } catch (e) {
    showLogin();
  }

  tick();
})();
