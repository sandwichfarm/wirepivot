<script setup>
import { ref, computed, onUnmounted } from "vue";
import Suggest from "./Suggest.vue";
import Mullvad from "./Mullvad.vue";
import {
  readProfile,
  guess,
  unique,
  unzip,
  countries,
  cities,
  countryName,
} from "./wg.js";
import {
  Plus,
  Pencil,
  Trash2,
  LayoutDashboard,
  Network,
  SlidersHorizontal,
  ScrollText,
  ArrowRight,
  ChevronRight,
  RefreshCw,
  Clock3,
  ShieldCheck,
  Check,
  CheckCircle2,
  AlertTriangle,
  Activity,
  ArrowUp,
  ArrowDown,
  Pause,
  Play,
  ArrowLeftRight,
  Shuffle,
  GitFork,
  Snowflake,
  Flame,
  Search,
  ArrowUpToLine,
  ArrowDownToLine,
  RotateCcw,
  Lock,
  Info,
  Copy,
  LogOut,
  Upload,
  X,
  FileWarning,
  Globe,
} from "lucide-vue-next";
const page = ref("Overview");
const tabs = [
  ["Overview", LayoutDashboard],
  ["Exits", Network],
  ["Configuration", SlidersHorizontal],
  ["Activity", ScrollText],
];
const policies = [
  [
    "Round robin",
    ArrowLeftRight,
    "Spread new connections across warm exits in turn.",
  ],
  ["Random", Shuffle, "Spread new connections across warm exits at random."],
  [
    "Failover",
    GitFork,
    "Send everything to one exit. Switch only when it fails.",
  ],
];
const modes = ["round_robin", "random", "failover"];
const fields = {
  interval: "Probe interval",
  timeout: "Probe timeout",
  passes: "Passes to recover",
  failures: "Failures to remove",
  slow: "Degraded above",
  total: "Total connections",
  limit: "Connections per exit",
  budget: "Connect budget",
  idle: "Idle timeout",
  warm: "Max warm exits",
};
const units = {
  slow: "ms",
  interval: "s",
  timeout: "s",
  budget: "s",
  idle: "s",
};
// Zero turns these off.
const optional = ["slow", "warm"];
const toggles = {
  schedule: "Rotate on a schedule",
  degraded: "Treat degraded exits as failed",
};
const spans = { min: "Shortest", max: "Longest" };
// Exit lists longer than this get a filter, jumps and typed positions.
const LARGE = 8;
const vFocus = { mounted: (el) => el.select() };
const steps = [
  ["d", 86400],
  ["h", 3600],
  ["m", 60],
  ["s", 1],
];
function format(seconds) {
  let left = seconds,
    out = "";
  for (const [unit, size] of steps)
    if (left >= size) {
      out += Math.floor(left / size) + unit;
      left %= size;
    }
  return out;
}
// Accept 45s, 10m, 1h30m, 2h or 1d. A bare number is seconds.
function parse(text) {
  const t = String(text).trim();
  if (/^\d+$/.test(t)) return Number(t);
  const m = t.match(/^(?:(\d+)d)?(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?$/);
  if (!t || !m) return null;
  return steps.reduce(
    (n, [, size], i) => n + (Number(m[i + 1]) || 0) * size,
    0,
  );
}
const clone = (x) => JSON.parse(JSON.stringify(x));
const snapshot = ref(null),
  token = ref(""),
  error = ref(""),
  checking = ref(false);
const draft = ref(null),
  previous = ref(null),
  rev = ref(0),
  saved = ref(null),
  notice = ref(""),
  section = ref("Rotation");
const live = computed(() => saved.value);
const selected = ref(0),
  filter = ref("All"),
  range = ref("1h");
const exits = computed(() =>
  snapshot.value.exits.map(
    ({
      worker,
      state,
      health,
      web_socks,
      has_credentials,
      mullvad_device,
    }) => ({
      has_credentials,
      mullvad_device,
      web_socks,
      ...worker,
      health,
      state,
      cc: worker.country.toLowerCase(),
    }),
  ),
);
const focus = computed(() => exits.value[selected.value]);
const routable = (e) => ["Ready", "Degraded"].includes(e.state);
const ready = computed(() => exits.value.filter(routable));
// Cold and disabled exits are not expected to carry traffic.
const pool = computed(() =>
  exits.value.filter((e) => !["Cold", "Disabled"].includes(e.state)),
);
const cold = computed(() => exits.value.filter((e) => e.state === "Cold"));
const showCold = ref(false);
const shown = computed(() =>
  exits.value
    .map((e, i) => [e, i])
    .filter(
      ([e]) =>
        showCold.value || exits.value.length <= LARGE || e.state !== "Cold",
    ),
);
// Cold exits in the order the warm pool starts them.
const nextCold = computed(() =>
  saved.value.order
    .map((i) => exits.value[i])
    .filter((e) => e.state === "Cold")
    .slice(0, 3)
    .map((e) => e.id)
    .join(", "),
);
const total = computed(() => exits.value.reduce((n, e) => n + e.count, 0));
const status = computed(() =>
  !ready.value.length
    ? "Offline"
    : pool.value.some((e) => e.state !== "Ready")
      ? "Degraded"
      : "Healthy",
);
const count = (e) => e.count;
const state = (e) => e.state;
const stamp = (t) => new Date(t * 1000).toISOString().slice(11, 19);
const rows = computed(() =>
  snapshot.value.events.map(([time, ...rest]) => [stamp(time), ...rest]),
);
const decimal = (n) => n.toLocaleString("en-US");
function unpack(p, list) {
  return {
    ...p.tuning,
    min: format(p.tuning.min),
    max: format(p.tuning.max),
    policy: modes.indexOf(p.policy),
    order: p.order.map((id) => list.findIndex((e) => e.id === id)),
    enabled: list.map((e) => !p.disabled.includes(e.id)),
  };
}
function pack() {
  const { policy, order, enabled, min, max, ...tuning } = draft.value;
  return {
    revision: rev.value,
    policy: modes[policy],
    tuning: { ...tuning, min: parse(min), max: parse(max) },
    order: order.map((i) => exits.value[i].id),
    disabled: exits.value.filter((_, i) => !enabled[i]).map((e) => e.id),
  };
}
let timer,
  epoch = 0;
const editor = ref(null);
const endpointDraft = ref(null);
function editEndpoint() {
  const value = snapshot.value.client_endpoint;
  endpointDraft.value = { previous: value, value };
  error.value = notice.value = "";
}
async function saveEndpoint() {
  const { previous, value } = endpointDraft.value;
  if (await sync("endpoint", { previous, value })) {
    endpointDraft.value = null;
    copied.value = false;
    notice.value = "Client endpoint updated.";
  } else {
    // Refresh the stored value after a conflict without losing the draft.
    await sync();
  }
}
function editExit(
  action,
  source = {
    id: "",
    city: "",
    country: "",
    managed: snapshot.value.wireproxy,
    web_socks: "",
  },
) {
  go("Exits");
  editor.value = {
    action,
    clearCredentials: false,
    exit: {
      id: source.id,
      city: source.city,
      country: source.country,
      managed: source.managed,
      socks: source.web_socks,
      secret: "",
    },
  };
}
async function applyExit() {
  const { action, exit } = editor.value;
  const change =
    action === "remove" ? { action, id: exit.id } : { action, exit };
  if (editor.value.clearCredentials) change.clear_credentials = true;
  if (await sync("exits", { revision: rev.value, change })) {
    selected.value = Math.max(
      0,
      exits.value.findIndex((e) => e.id === exit.id),
    );
    notice.value = "Exit pool updated. Changed exits are restarting.";
  }
}
// Upload: read WireGuard profiles in the browser, guess where each exit is,
// and let the user confirm or correct every row before one import.
const importing = ref(null),
  dragging = ref(false),
  picker = ref(null);
const canImport = computed(
  () =>
    snapshot.value.web_exits &&
    snapshot.value.wireproxy &&
    !changes.value.length &&
    exits.value.length < 128,
);
const countryOptions = countries.map((c) => ({
  value: c.code,
  label: c.name,
  hint: c.code.toUpperCase(),
  cc: c.code,
}));
function cityOptions(cc) {
  const used = exits.value.map((e) => ({ name: e.city, cc: e.cc }));
  const seen = new Set();
  // Cities in the exit's country come first. Others still match when typed.
  return [...used, ...cities]
    .filter((c) => c.name && !seen.has(c.name) && seen.add(c.name))
    .sort((a, b) => (b.cc === cc) - (a.cc === cc))
    .map((c) => ({ value: c.name, label: c.name, hint: countryName(c.cc) }));
}
const MAX_PROFILE = 64 * 1024;
async function files(list) {
  const out = [];
  for (const file of list) {
    if (/\.zip$/i.test(file.name) && file.size <= 8 * 1024 * 1024) {
      try {
        for (const entry of await unzip(await file.arrayBuffer()))
          if (
            /\.conf$/i.test(entry.name) &&
            !/(^|\/)__MACOSX\//.test(entry.name)
          )
            out.push({
              path: entry.name,
              name: entry.name.replace(/^.*\//, ""),
              size: entry.data?.length ?? 0,
              text: entry.data && new TextDecoder().decode(entry.data),
            });
      } catch {
        out.push({ name: file.name, size: 0, text: null });
      }
    } else
      out.push({
        name: file.name,
        size: file.size,
        text: file.size <= MAX_PROFILE ? await file.text() : null,
      });
  }
  return out;
}
async function receive(list) {
  dragging.value = false;
  if (!canImport.value || !list.length) return;
  const taken = new Set(exits.value.map((e) => e.id));
  const seen = new Set();
  const rows = [];
  for (const f of await files(list)) {
    const profile =
      f.text === null || f.size > MAX_PROFILE
        ? { error: "Not a WireGuard profile or too large" }
        : readProfile(f.text);
    const row = {
      file: f.name,
      text: profile.text,
      error: profile.error,
      id: "",
      country: "",
      city: "",
      socks: "",
      from: {},
    };
    if (!row.error && seen.has(profile.identity))
      row.error = "Same key and peer as another file";
    if (!row.error) {
      seen.add(profile.identity);
      const found = guess(f.path || f.name, profile);
      row.id = unique(found.id, taken);
      taken.add(row.id);
      Object.assign(row, {
        country: found.country,
        city: found.city,
        from: found.from,
        guessed: { country: found.country, city: found.city },
      });
    }
    rows.push(row);
  }
  if (rows.length) importing.value = { rows };
  error.value = notice.value = "";
}
function choose(event) {
  receive([...event.target.files]);
  event.target.value = "";
}
function drop(event) {
  dragging.value = false;
  if (page.value === "Exits" && !editor.value)
    receive([...(event.dataTransfer?.files || [])]);
}
function dragover(event) {
  if (canImport.value && page.value === "Exits" && !editor.value)
    dragging.value = event.dataTransfer.types.includes("Files");
}
const valid = (r) => !r.error;
function idProblem(row) {
  if (!/^[A-Za-z0-9_-]{1,48}$/.test(row.id))
    return "Use 1–48 letters, digits, - or _";
  const rows = importing.value.rows.filter(valid);
  if (
    exits.value.some((e) => e.id === row.id) ||
    rows.filter((r) => r.id === row.id).length > 1
  )
    return "This ID is already used";
  return "";
}
// Read only while the dialog is open.
const importable = computed(() => importing.value.rows.filter(valid));
const importBlocked = computed(
  () =>
    !importable.value.length ||
    importable.value.some(idProblem) ||
    exits.value.length + importable.value.length > 128,
);
function fillCountry(row, city) {
  const known = cities.find((c) => c.name === city);
  if (known && !row.country) row.country = known.cc;
}
function source(row, field) {
  if (!row[field]) return "Not detected";
  if (row[field] !== row.guessed[field]) return "Edited";
  return row.from[field] === "file" ? "From profile" : "From file name";
}
function dropRow(i) {
  importing.value.rows.splice(i, 1);
  if (!importing.value.rows.length) importing.value = null;
}
async function confirmImport() {
  const rows = importable.value;
  const change = {
    action: "import",
    exits: rows.map((r) => ({
      id: r.id,
      city: r.city,
      country: r.country,
      managed: true,
      socks: r.socks.trim(),
      secret: r.text,
    })),
  };
  if (await sync("exits", { revision: rev.value, change })) {
    importing.value = null;
    selected.value = exits.value.findIndex((e) => e.id === rows[0].id);
    notice.value =
      rows.length === 1
        ? "Imported 1 exit. It routes once health checks pass."
        : "Imported " +
          rows.length +
          " exits. They route once health checks pass.";
  }
}
// Mullvad relays. The dialog keeps the account number and forgets it on close.
const browsing = ref(false);
async function added({ count, first, device }) {
  browsing.value = false;
  await sync();
  selected.value = Math.max(
    0,
    exits.value.findIndex((e) => e.id === first),
  );
  notice.value =
    "Added " +
    count +
    (count === 1 ? " Mullvad exit" : " Mullvad exits") +
    (device ? " with the new device " + device : "") +
    ". New exits route once health checks pass.";
}
// Escape closes the dialog wherever focus is, unless a list consumed it.
function escape(event) {
  if (event.key !== "Escape") return;
  importing.value = null;
  browsing.value = false;
}
window.addEventListener("keydown", escape);
onUnmounted(() => window.removeEventListener("keydown", escape));
// Inline country and city edits from the exit header.
const placing = ref(null);
function place(field) {
  placing.value = {
    field,
    value: field === "country" ? focus.value.cc : focus.value.city,
  };
}
async function setPlace(value) {
  const { field } = placing.value;
  const e = focus.value;
  placing.value = null;
  if (value === (field === "country" ? e.cc : e.city)) return;
  const exit = {
    id: e.id,
    city: e.city,
    country: e.cc,
    managed: e.managed,
    socks: e.web_socks,
    secret: "",
    [field]: value,
  };
  // A known city settles the country too.
  const known = cities.find((c) => c.name === value);
  if (field === "city" && known && !e.cc) exit.country = known.cc;
  if (
    await sync("exits", {
      revision: rev.value,
      change: { action: "edit", exit },
    })
  )
    notice.value =
      (field === "city" ? "City" : "Country") +
      " updated. The exit kept running.";
}
function signOut() {
  endpointDraft.value = null;
  editor.value = null;
  importing.value = placing.value = null;
  browsing.value = false;
  epoch++;
  clearInterval(timer);
  snapshot.value = null;
  token.value = "";
  error.value = "";
  previous.value = null;
  notice.value = "";
  draft.value = null;
  saved.value = null;
  selected.value = 0;
  rev.value = 0;
  page.value = "Overview";
  section.value = "Rotation";
}
async function request(path, data) {
  const r = await fetch("/api/" + path, {
    method: data ? "POST" : "GET",
    headers: {
      Authorization: "Bearer " + token.value,
      "Content-Type": "application/json",
    },
    body: data ? JSON.stringify(data) : undefined,
  });
  if (path === "exits" && r.status === 422)
    throw Error(
      data.change.action === "import"
        ? "The gateway refused the import. A profile may already be in the pool with the same key and peer, or a SOCKS address may be taken."
        : "Check the exit ID, SOCKS address and credentials or profile. IDs and addresses must be unique, and so must each WireGuard key and peer pair.",
    );
  if (path === "endpoint" && r.status === 422)
    throw Error(
      "Enter a hostname or IP and port, such as proxy.example.org:1080.",
    );
  if (path === "endpoint" && r.status === 409)
    throw Error(
      "The client endpoint changed elsewhere. Cancel and reopen the editor to review it.",
    );
  if (!r.ok)
    throw Error(
      {
        401: "Invalid token.",
        403: "Use the configured admin address.",
        409: "Revision conflict or last ready exit. Refresh before retrying.",
        422: "One or more settings are outside the allowed range.",
        429: "Too many attempts. Wait a minute.",
        503: "Keep a healthy exit enabled.",
      }[r.status] || "Request failed. Check the gateway.",
    );
  return r.json();
}
async function sync(action, body) {
  if (checking.value) return;
  checking.value = true;
  const session = epoch;
  try {
    if (action) await request(action, body);
    const data = await request("status");
    if (session !== epoch) return;
    error.value = "";
    if (
      snapshot.value &&
      rev.value !== data.policy.revision &&
      changes.value.length &&
      action !== "policy"
    ) {
      error.value =
        "Configuration changed elsewhere. Discard local edits to reload.";
      return;
    }
    snapshot.value = data;
    if (rev.value !== data.policy.revision) {
      if (editor.value && action !== "exits")
        error.value =
          "Exits changed elsewhere. Review the current pool before retrying.";
      editor.value = null;
      selected.value = Math.max(
        0,
        Math.min(selected.value, data.exits.length - 1),
      );
      rev.value = data.policy.revision;
      saved.value = unpack(data.policy, exits.value);
      draft.value = clone(live.value);
      if (action !== "policy") previous.value = null;
    }
    clearInterval(timer);
    timer = setInterval(() => sync(), 5000);
    return true;
  } catch (e) {
    if (session === epoch) {
      if (action === "endpoint" && endpointDraft.value)
        endpointDraft.value.error = e.message;
      else error.value = e.message;
    }
  } finally {
    checking.value = false;
  }
}
onUnmounted(() => clearInterval(timer));
function go(name) {
  endpointDraft.value = null;
  editor.value = null;
  importing.value = placing.value = null;
  browsing.value = false;
  error.value = "";
  page.value = name;
  notice.value = "";
  filter.value = "All";
  window.scrollTo(0, 0);
}
function inspect(i) {
  selected.value = i;
  go("Exits");
}
function configure() {
  section.value = "Rotation";
  go("Configuration");
}
async function probe(list) {
  if (
    await sync("change", {
      action: "probe",
      id: list.length === 1 ? list[0].id : null,
    })
  )
    notice.value = "Probe requested. Results refresh every five seconds.";
}
async function drain(e) {
  const action = e.state === "Draining" ? "resume" : "drain";
  if (await sync("change", { action, id: e.id }))
    notice.value =
      action === "drain"
        ? "Draining " + e.id + ". Existing streams stay connected."
        : e.id + " resumed.";
}
const validation = computed(() => {
  const d = draft.value;
  if (!d.enabled.includes(true)) return "Enable at least one exit.";
  if (
    !exits.value.some(
      (e, i) =>
        d.enabled[i] &&
        ["Ready", "Degraded"].includes(e.health) &&
        e.state !== "Draining",
    )
  )
    return "Keep at least one ready exit enabled.";
  if (
    Object.keys(fields).some(
      (k) => !Number.isInteger(d[k]) || d[k] < (optional.includes(k) ? 0 : 1),
    )
  )
    return "Enter a positive whole number in each field.";
  const [min, max] = [parse(d.min), parse(d.max)];
  if (d.policy === 1 && d.schedule) {
    if (!min || !max) return "Enter durations such as 45s, 10m or 1h30m.";
    if (min > max) return "The shortest time exceeds the longest.";
    if (max > 604800) return "Keep the schedule within 7 days.";
  }
  if (d.timeout >= d.interval)
    return "The probe timeout must be shorter than the interval.";
  if (d.limit > d.total) return "The per-exit limit exceeds the gateway limit.";
  return "";
});
const changes = computed(() => {
  const d = draft.value,
    l = live.value,
    out = [];
  if (l.policy !== d.policy)
    out.push(["Strategy", policies[l.policy][0], policies[d.policy][0]]);
  const on = (v) => (v ? "On" : "Off");
  for (const key in toggles)
    if (l[key] !== d[key]) out.push([toggles[key], on(l[key]), on(d[key])]);
  for (const key in spans)
    if (l[key] !== d[key]) out.push([spans[key], l[key], d[key]]);
  const show = (k, v) =>
    k === "warm" && !v ? "All" : k === "slow" && !v ? "Off" : v;
  for (const key in fields)
    if (l[key] !== d[key])
      out.push([fields[key], show(key, l[key]), show(key, d[key])]);
  const order = (s) =>
    s.order
      .map((i) => exits.value[i].id + (s.enabled[i] ? "" : " (off)"))
      .join(" → ");
  if (order(l) !== order(d)) out.push(["Exit order", order(l), order(d)]);
  return out;
});
// Move the exit at position `from` to position `to` in the draft order.
function move(from, to) {
  const a = draft.value.order;
  a.splice(Math.max(0, Math.min(to, a.length - 1)), 0, ...a.splice(from, 1));
}
const large = computed(() => exits.value.length > LARGE);
const query = ref(""),
  tier = ref("All"),
  position = ref(null);
const tiers = computed(() => {
  const d = draft.value,
    e = exits.value;
  return {
    All: d.order.length,
    Warm: d.order.filter((i) => d.enabled[i] && e[i].state !== "Cold").length,
    Cold: d.order.filter((i) => d.enabled[i] && e[i].state === "Cold").length,
    Off: d.order.filter((i) => !d.enabled[i]).length,
  };
});
const rowsInOrder = computed(() => {
  const d = draft.value,
    q = query.value.trim().toLowerCase();
  return d.order
    .map((i, j) => ({ i, j, e: exits.value[i] }))
    .filter(
      ({ i, e }) =>
        (!q ||
          [e.id, e.city, e.country].some((v) => v.toLowerCase().includes(q))) &&
        (tier.value === "All" ||
          (tier.value === "Off"
            ? !d.enabled[i]
            : d.enabled[i] &&
              (e.state === "Cold") === (tier.value === "Cold"))),
    );
});
// With a warm limit, the first enabled exits in order start warm.
const standby = computed(() => {
  const d = draft.value;
  if (!d.warm || query.value || tier.value !== "All") return -1;
  let seen = 0;
  const j = d.order.findIndex((i) => d.enabled[i] && ++seen > d.warm);
  return j;
});
function editPosition(j) {
  position.value = { j, value: String(j + 1) };
}
function placeAt() {
  const { j, value } = position.value;
  position.value = null;
  if (/^\d+$/.test(value.trim())) move(j, Number(value) - 1);
}
function choosePolicy(i) {
  draft.value.policy = i;
}
function reset() {
  draft.value = clone(live.value);
  section.value = "Rotation";
  notice.value = "";
}
async function save() {
  const old = clone(live.value);
  if (await sync("policy", pack())) {
    previous.value = old;
    section.value = "Rotation";
    go("Overview");
    notice.value =
      "Revision " + rev.value + " applied. Open streams kept their exits.";
  }
}
function rollback() {
  draft.value = clone(previous.value);
  section.value = "Review";
  go("Configuration");
}
function review() {
  section.value = "Review";
  window.scrollTo(0, 0);
}
function switchSection(s) {
  section.value = s;
  window.scrollTo(0, 0);
}
const duration = computed(
  () => ({ "15m": 900, "1h": 3600, "24h": 86400 })[range.value],
);
const marks = computed(() =>
  Array.from({ length: 6 }, (_, i) =>
    stamp(snapshot.value.now - duration.value * (1 - i / 5)).slice(0, 5),
  ),
);
const samples = computed(() =>
  snapshot.value.samples
    .filter(([t]) => t >= snapshot.value.now - duration.value)
    .reverse(),
);
const peak = computed(() =>
  Math.max(4, ...samples.value.map((s) => s[1]), total.value),
);
const line = computed(() =>
  [...samples.value, [snapshot.value.now, total.value]].map(([t, n]) => [
    720 * (1 - (snapshot.value.now - t) / duration.value),
    150 - (n / peak.value) * 150,
  ]),
);
const points = computed(() => line.value.map((p) => p.join(",")).join(" "));
const hovered = ref(null);
function track(e) {
  const r = e.currentTarget.getBoundingClientRect();
  const x = ((e.clientX - r.left) / r.width) * 720;
  hovered.value = line.value.reduce((a, b) =>
    Math.abs(b[0] - x) < Math.abs(a[0] - x) ? b : a,
  );
}
const checks = computed(() =>
  exits.value.map((e) => {
    const bins = Array(60).fill("unknown");
    for (const [stamp, ok] of e.history) {
      const i = 59 - Math.floor((snapshot.value.now - stamp) / 60);
      if (i >= 0 && i < 60 && bins[i] !== "bad") bins[i] = ok ? "pass" : "bad";
    }
    return bins;
  }),
);
const pending = computed(() => focus.value.checks);
const copied = ref(false);
async function copy() {
  try {
    await navigator.clipboard.writeText(snapshot.value.endpoint);
    copied.value = true;
    setTimeout(() => (copied.value = false), 1600);
  } catch {
    notice.value = "Proxy address " + snapshot.value.endpoint;
  }
}
</script>
<template>
  <main class="panel login" v-if="!snapshot">
    <div class="flex">
      <img src="./mark.svg" width="32" alt="" />
      <h1>wirepivot</h1>
    </div>
    <p>Enter the admin token configured on this host.</p>
    <form @submit.prevent="sync()">
      <label
        >Admin token<input
          required
          type="password"
          v-model="token"
          autocomplete="off"
      /></label>
      <p role="alert" v-if="error">{{ error }}</p>
      <button class="primary" :disabled="checking">
        Sign in <ArrowRight />
      </button>
    </form>
  </main>
  <template v-else>
    <header class="top">
      <div class="wrap">
        <button class="brand plain" @click="go('Overview')">
          <img src="./mark.svg" alt="" width="31" />wirepivot
        </button>
        <nav>
          <button
            v-for="[title, icon] in tabs"
            class="plain"
            :class="{ on: page === title }"
            @click="go(title)"
          >
            <component :is="icon" />{{ title }}
          </button>
        </nav>
        <span class="right badge" :class="status"><i />{{ status }}</span>
        <span class="uptime"
          ><Clock3 /> {{ Math.floor(snapshot.uptime / 3600) }}h
          {{ Math.floor(snapshot.uptime / 60) % 60 }}m</span
        ><button aria-label="Sign out" class="plain" @click="signOut">
          <LogOut />
        </button>
      </div>
    </header>
    <main
      class="wrap"
      @dragover.prevent="dragover"
      @dragleave.self="dragging = false"
      @drop.prevent="drop"
    >
      <div class="dropping" v-if="dragging" @dragleave="dragging = false">
        <div>
          <Upload /><b>Drop to import WireGuard profiles</b
          ><small>.conf files or a provider's .zip</small>
        </div>
      </div>
      <div class="modal-back" v-if="importing">
        <form
          class="panel modal"
          role="dialog"
          aria-modal="true"
          aria-labelledby="import-title"
          autocomplete="off"
          @submit.prevent="confirmImport"
        >
          <div class="heading">
            <h2 id="import-title">Import WireGuard profiles</h2>
            <button
              type="button"
              class="plain right"
              aria-label="Close"
              @click="importing = null"
            >
              <X />
            </button>
          </div>
          <p>
            Check the guesses below and correct any that are wrong. Country and
            city are optional labels.
          </p>
          <div class="alert error" role="alert" v-if="error">{{ error }}</div>
          <div class="imports">
            <div class="line head">
              <span>File</span><span>Exit ID</span><span>Country</span
              ><span>City</span><span>SOCKS address</span><span />
            </div>
            <div
              v-for="(r, i) in importing.rows"
              :key="r.file + i"
              class="line"
              :class="{ skipped: r.error }"
            >
              <code class="file" :title="r.file">{{ r.file }}</code>
              <span v-if="r.error" class="problem skip-note"
                ><FileWarning />{{ r.error }}. This file is skipped.</span
              >
              <template v-else>
                <label
                  ><input
                    v-model.trim="r.id"
                    maxlength="48"
                    :aria-label="'Exit ID for ' + r.file"
                    :aria-invalid="Boolean(idProblem(r)) || undefined"
                  /><small class="problem">{{ idProblem(r) }}</small></label
                >
                <label
                  ><Suggest
                    v-model="r.country"
                    :options="countryOptions"
                    placeholder="Search countries"
                    :label="'Country for ' + r.file"
                  /><small :class="r.country ? 'source' : 'missing'">{{
                    source(r, "country")
                  }}</small></label
                >
                <label
                  ><Suggest
                    v-model="r.city"
                    free
                    :options="cityOptions(r.country)"
                    placeholder="Search or type a city"
                    :label="'City for ' + r.file"
                    @done="fillCountry(r, $event)"
                  /><small :class="r.city ? 'source' : 'missing'">{{
                    source(r, "city")
                  }}</small></label
                >
                <label
                  ><input
                    v-model.trim="r.socks"
                    maxlength="255"
                    placeholder="Automatic"
                    :aria-label="'SOCKS address for ' + r.file"
                /></label>
              </template>
              <button
                type="button"
                class="plain"
                :aria-label="'Leave out ' + r.file"
                @click="dropRow(i)"
              >
                <X />
              </button>
            </div>
          </div>
          <div class="alert">
            <Info />Each exit gets a free loopback port unless you set one.
            Other exits keep running. New ones route once their health checks
            pass.
          </div>
          <div class="flex">
            <small v-if="exits.length + importable.length > 128" class="problem"
              >The pool holds at most 128 exits.</small
            >
            <button
              type="button"
              class="right"
              :disabled="checking"
              @click="importing = null"
            >
              Cancel
            </button>
            <button class="primary" :disabled="checking || importBlocked">
              Import {{ importable.length }}
              {{ importable.length === 1 ? "exit" : "exits" }}
            </button>
          </div>
        </form>
      </div>
      <Mullvad
        v-if="browsing"
        :token="token"
        :revision="rev"
        :exits="exits"
        :room="128 - exits.length"
        @close="browsing = false"
        @imported="added"
      />
      <div class="alert error" v-if="error && !importing" role="alert">
        {{ error }}
      </div>
      <div class="title">
        <div>
          <h1>
            {{ page === "Overview" ? "Gateway overview" : page }}
          </h1>
          <template v-if="page === 'Overview'">
            <div class="sub endpoint">
              <span>Client endpoint</span>
              <button
                v-if="snapshot.endpoint"
                class="plain copy"
                @click="copy"
                aria-label="Copy endpoint"
              >
                <code>{{ snapshot.endpoint }}</code><Check v-if="copied" /><Copy
                  v-else
                />
              </button>
              <button
                class="plain link"
                @click="editEndpoint"
                v-if="!endpointDraft"
                aria-label="Edit client endpoint"
              >
                <Pencil />{{ snapshot.endpoint ? "Edit" : "Set address" }}
              </button>
              <span class="protocols">SOCKS5 &amp; HTTP CONNECT</span>
            </div>
            <div
              v-if="snapshot.loopback && !endpointDraft"
              class="sub endpoint"
            >
              <Info />Local connections only
              <template v-if="snapshot.local_ips.length">
                <span class="dot" />Detected IPs
                <code>{{ snapshot.local_ips.join(", ") }}</code>
              </template>
            </div>
          </template>
          <p v-else>
            {{
              page === "Exits"
                ? snapshot.web_exits
                  ? "Manage workers and inspect their health checks."
                  : "Exit definitions are managed at startup. Web editing is disabled."
                : page === "Configuration"
                  ? "Changes apply to new connections. Existing streams keep their exit."
                  : "Recent health checks, routing decisions and configuration changes."
            }}
          </p>
        </div>
        <button
          v-if="page === 'Overview' && exits.length"
          @click="probe(exits)"
          :disabled="checking"
        >
          <RefreshCw :class="{ spin: checking }" />{{
            checking ? "Checking…" : "Check all exits"
          }}
        </button>
        <button
          v-if="
            page === 'Exits' &&
            snapshot.web_exits &&
            snapshot.wireproxy &&
            exits.length &&
            !editor
          "
          class="import"
          :disabled="checking || !canImport"
          @click="picker.click()"
        >
          <Upload /> Import profiles
        </button>
        <button
          v-if="
            page === 'Exits' &&
            snapshot.mullvad &&
            snapshot.web_exits &&
            snapshot.wireproxy &&
            exits.length &&
            !editor
          "
          :disabled="checking || !canImport"
          @click="browsing = true"
        >
          <Globe /> Browse Mullvad
        </button>
        <button
          v-if="
            page === 'Exits' && snapshot.web_exits && exits.length && !editor
          "
          class="primary"
          :disabled="checking || changes.length > 0 || exits.length >= 128"
          @click="editExit('add')"
        >
          <Plus /> Add exit
        </button>
        <code v-if="page === 'Configuration'" class="sub"
          >Revision {{ rev }}</code
        >
      </div>
      <form
        v-if="endpointDraft"
        class="panel padded endpoint-editor"
        @submit.prevent="saveEndpoint"
      >
        <h2>Client endpoint</h2>
        <p>
          Set the address clients copy for SOCKS5 and HTTP CONNECT. This leaves
          the listener and port mappings unchanged.
        </p>
        <div class="addresses">
          <div>
            <small>Listen address</small><code>{{ snapshot.listen }}</code>
          </div>
          <div>
            <small>Detected IPs</small
            ><code>{{ snapshot.local_ips.join(", ") || "None detected" }}</code>
          </div>
        </div>
        <div class="alert" v-if="snapshot.loopback">
          <Info />The listener accepts only local connections. Remote clients
          need a forwarder or a network listener.
        </div>
        <label for="client-address">Client address</label>
        <input
          id="client-address"
          v-model.trim="endpointDraft.value"
          @input="endpointDraft.error = ''"
          :placeholder="snapshot.automatic_endpoint || 'proxy.example.org:1080'"
          autocomplete="off"
          spellcheck="false"
          aria-describedby="endpoint-help"
        />
        <small id="endpoint-help"
          >Enter a hostname or IP and port. Leave blank for automatic selection.
          <template v-if="!snapshot.automatic_endpoint"
            >No single local address matches the listener.</template
          >
        </small>
        <details>
          <summary>How do I connect from another device?</summary>
          <ol>
            <li>
              Configure <code>listen</code> on a network interface, set
              <code>client_auth</code> and restrict <code>clients</code> to
              trusted addresses. Restart the gateway.
            </li>
            <li>
              For containers on the same network, use the service name and
              internal port. For LAN access, publish the proxy port on the
              host’s LAN interface and restrict access to trusted devices.
            </li>
            <li>
              Save the address and port reachable from the client here. Once an
              exit is healthy, test the proxy from that device with its client
              credentials.
            </li>
          </ol>
        </details>
        <div class="alert error" role="alert" v-if="endpointDraft.error">
          {{ endpointDraft.error }}
        </div>
        <div class="flex">
          <button
            type="button"
            class="plain link"
            :disabled="checking || !endpointDraft.value"
            @click="
              endpointDraft.value = '';
              endpointDraft.error = '';
            "
          >
            <RotateCcw />Use automatic
          </button>
          <button
            type="button"
            class="right"
            :disabled="checking"
            @click="endpointDraft = null"
          >
            Cancel
          </button>
          <button
            class="primary"
            :disabled="
              checking || endpointDraft.value === endpointDraft.previous
            "
          >
            Save endpoint
          </button>
        </div>
      </form>
      <div v-if="notice" role="status" class="alert ok">
        <CheckCircle2 />{{ notice
        }}<button
          v-if="
            previous && page === 'Overview' && notice.startsWith('Revision')
          "
          class="plain right"
          @click="rollback"
        >
          <RotateCcw />Review rollback
        </button>
      </div>
      <div v-if="page === 'Exits' && changes.length" class="alert">
        <Info />Apply or discard your pending policy changes before editing
        exits.
      </div>
      <section
        v-if="!exits.length && !editor && ['Overview', 'Exits'].includes(page)"
        class="panel empty-pool"
      >
        <Network />
        <h2>No exits configured</h2>
        <p>
          Add your first exit to start routing connections. Until an exit passes
          its health checks, the gateway refuses new streams.
        </p>
        <div class="flex">
          <button
            class="primary"
            :disabled="checking || changes.length > 0"
            @click="editExit('add')"
          >
            <Plus /> Add exit
          </button>
          <button
            v-if="snapshot.wireproxy"
            :disabled="checking || !canImport"
            @click="picker.click()"
          >
            <Upload /> Import profiles
          </button>
          <button
            v-if="snapshot.wireproxy && snapshot.mullvad"
            :disabled="checking || !canImport"
            @click="browsing = true"
          >
            <Globe /> Browse Mullvad
          </button>
        </div>
        <p v-if="snapshot.wireproxy" class="drop-note">
          Or drop WireGuard <code>.conf</code> files, or a provider's
          <code>.zip</code>, anywhere on this page.
        </p>
      </section>
      <div
        v-if="exits.length && status !== 'Healthy' && page === 'Overview'"
        class="alert"
        :class="{ error: !ready.length }"
      >
        <AlertTriangle />
        <div>
          <b>{{
            ready.length
              ? pool.filter((e) => e.state !== "Ready").length +
                " of " +
                pool.length +
                " warm exits need attention"
              : "No healthy exits"
          }}</b>
          <p>
            {{
              ready.length
                ? "Down exits get no new connections. Degraded ones still do unless they count as failed."
                : "New connections are refused. Direct fallback is disabled. Probes continue automatically."
            }}
          </p>
        </div>
        <button
          class="plain right"
          @click="
            inspect(exits.indexOf(pool.find((e) => state(e) !== 'Ready')))
          "
        >
          Inspect <ArrowRight />
        </button>
      </div>
      <template v-if="page === 'Overview' && exits.length">
        <section class="panel plot">
          <div class="stats">
            <div>
              <span>Active connections</span
              ><strong
                >{{ decimal(total) }}
                <small>/ {{ decimal(live.total) }}</small></strong
              >
            </div>
            <div>
              <span>Ready exits</span
              ><strong
                >{{ ready.length }} <small>/ {{ pool.length }}</small
                ><small v-if="cold.length" class="cold-count">
                  · {{ cold.length }} cold</small
                ></strong
              >
            </div>
            <div>
              <span>Throughput</span
              ><strong
                >{{ snapshot.mbps.toFixed(1) }} <small>Mbps</small></strong
              >
            </div>
            <div>
              <span>Rotation strategy</span
              ><button class="plain policyLink" @click="configure">
                {{ policies[live.policy][0] }} <ChevronRight />
              </button>
              <small v-if="live.policy === 1 && live.schedule" class="schedule"
                >Reconnects each connection after {{ live.min }}–{{
                  live.max
                }}</small
              >
            </div>
          </div>
          <div class="chartHead">
            <h2><i class="legend" />Concurrent connections</h2>
            <div class="seg">
              <button
                class="plain"
                v-for="r in ['15m', '1h', '24h']"
                :aria-pressed="range === r"
                @click="range = r"
              >
                {{ r }}
              </button>
            </div>
          </div>
          <div class="chart">
            <div class="y">
              <span
                v-for="n in [4, 3, 2, 1, 0].map((n) =>
                  Math.round((peak * n) / 4),
                )"
                >{{ n }}</span
              >
            </div>
            <div
              class="trace"
              @pointermove="track"
              @pointerleave="hovered = null"
            >
              <svg
                viewBox="0 0 720 150"
                preserveAspectRatio="none"
                role="img"
                aria-label="Active TCP connections over time"
              >
                <defs>
                  <linearGradient id="wash" x1="0" x2="0" y1="0" y2="1">
                    <stop offset="0" stop-color="#2375ff" stop-opacity=".24" />
                    <stop offset="1" stop-color="#2375ff" stop-opacity=".015" />
                  </linearGradient>
                </defs>
                <path
                  v-for="n in [0, 37.5, 75, 112.5, 150]"
                  :d="'M0 ' + n + 'h720'"
                  stroke="#dbe4f0"
                  stroke-dasharray="3 3"
                  vector-effect="non-scaling-stroke"
                />
                <polygon
                  :points="line[0][0] + ',150 ' + points + ' 720,150'"
                  fill="url(#wash)"
                />
                <polyline
                  :points="points"
                  fill="none"
                  stroke="#1563dc"
                  stroke-width="2.2"
                  stroke-linejoin="round"
                  vector-effect="non-scaling-stroke"
                />
              </svg>
              <b class="end" :style="{ top: line.at(-1)[1] / 1.5 + '%' }" />
              <div
                v-if="hovered !== null"
                class="cursor"
                :style="{ left: hovered[0] / 7.2 + '%' }"
              >
                <code :class="{ flip: hovered[0] > 510 }"
                  >{{
                    decimal(Math.round(((150 - hovered[1]) * peak) / 150))
                  }}
                  active</code
                >
              </div>
              <div class="labels">
                <span v-for="(n, j) in marks" :class="{ mid: j === 3 }">{{
                  n
                }}</span>
              </div>
            </div>
          </div>
        </section>
        <section class="panel">
          <div class="heading">
            <h2>Exit pool</h2>
            <span class="sub">Updated {{ stamp(snapshot.now) }} UTC</span
            ><button class="plain right link" @click="go('Exits')">
              Manage exits <ArrowRight />
            </button>
          </div>
          <div class="row cap">
            <span>Exit</span><span>Status</span><span>Connections</span
            ><span>Latency</span><span>Health · 1h</span>
          </div>
          <button class="row plain" v-for="[e, i] in shown" @click="inspect(i)">
            <span class="identity"
              ><b :class="'flag ' + e.cc" :data-cc="e.cc" /><span
                ><code>{{ e.id }}</code
                ><small>{{ e.city }}</small></span
              ></span
            >
            <span class="badge" :class="state(e)"
              ><Snowflake v-if="state(e) === 'Cold'" /><i v-else />{{
                state(e)
              }}</span
            >
            <span class="load"
              >{{ count(e)
              }}<span
                ><b
                  :style="{
                    width: Math.min((count(e) / live.limit) * 100, 100) + '%',
                  }" /></span
            ></span>
            <span class="ms">{{ e.ms === null ? "—" : e.ms + " ms" }}</span>
            <span class="checks"
              ><i v-for="bin in checks[i]" :class="bin"
            /></span>
            <ChevronRight class="arrow" />
          </button>
          <button
            v-if="large && cold.length"
            class="row plain coldsum"
            @click="showCold = !showCold"
          >
            <span class="identity"
              ><Snowflake /><span
                ><b>{{ cold.length }} cold exits</b
                ><small>Next to start: {{ nextCold }}</small></span
              ></span
            ><span /><span /><span /><span class="link">{{
              showCold ? "Hide cold exits" : "Show all"
            }}</span>
            <ChevronRight class="arrow" />
          </button>
        </section>
        <div class="recent">
          <Activity />{{ rows[0][0] }} · {{ rows[0][2] }} · {{ rows[0][3]
          }}<button class="plain right link" @click="go('Activity')">
            View activity <ArrowRight />
          </button>
        </div>
      </template>
      <template v-if="page === 'Exits'">
        <form
          v-if="editor"
          class="panel padded exit-editor"
          autocomplete="off"
          @submit.prevent="applyExit"
        >
          <h2>
            {{
              editor.action === "add"
                ? "Add exit"
                : editor.action === "edit"
                  ? "Edit exit"
                  : "Remove exit"
            }}
          </h2>
          <p v-if="editor.action === 'remove'">
            Remove <code>{{ editor.exit.id }}</code> and its stored credentials?
            This cannot be undone.
          </p>
          <template v-else>
            <div class="inputs">
              <label
                >Exit ID<input
                  v-model.trim="editor.exit.id"
                  :disabled="editor.action === 'edit'"
                  required
                  pattern="[A-Za-z0-9_\-]{1,48}"
                  maxlength="48"
                  placeholder="ams-01"
              /></label>
              <label
                >Worker type<select
                  :disabled="editor.action === 'edit'"
                  v-model="editor.exit.managed"
                  @change="
                    editor.exit.secret = '';
                    editor.exit.socks = '';
                  "
                >
                  <option :value="true" :disabled="!snapshot.wireproxy">
                    WireGuard
                  </option>
                  <option :value="false">External SOCKS5</option>
                </select></label
              >
              <label
                >City <small>Optional</small
                ><input
                  v-model.trim="editor.exit.city"
                  maxlength="64"
                  placeholder="Amsterdam"
              /></label>
              <label
                >Country code <small>Optional</small
                ><input
                  v-model.trim="editor.exit.country"
                  maxlength="2"
                  placeholder="NL"
              /></label>
              <label class="full"
                >SOCKS address<input
                  v-model.trim="editor.exit.socks"
                  required
                  maxlength="255"
                  :placeholder="
                    editor.exit.managed
                      ? '127.0.0.1:12001'
                      : 'proxy.example.org:1080'
                  "
                />
                <small>{{
                  editor.exit.managed
                    ? "Use a unique loopback address and port for this worker."
                    : "Enter a host and port without a protocol or credentials."
                }}</small>
              </label>
              <label class="full" v-if="editor.exit.managed"
                >WireGuard profile
                <textarea
                  v-model="editor.exit.secret"
                  spellcheck="false"
                  :required="editor.action === 'add'"
                  placeholder="Paste the complete WireGuard configuration"
                  rows="5"
                ></textarea>
                <small
                  >Include numeric DNS, one peer and a default route.</small
                >
              </label>
              <div v-else class="full">
                <label
                  >SOCKS credentials
                  <small
                    v-if="editor.action === 'add' || !focus.has_credentials"
                    >Optional</small
                  >
                  <input
                    type="password"
                    v-model="editor.exit.secret"
                    autocomplete="new-password"
                    :disabled="editor.clearCredentials"
                    :required="
                      editor.action === 'edit' &&
                      focus.has_credentials &&
                      !editor.clearCredentials &&
                      editor.exit.socks !== focus.web_socks
                    "
                    placeholder="username:password"
                  />
                </label>
                <template
                  v-if="editor.action === 'edit' && focus.has_credentials"
                >
                  <small v-if="!editor.clearCredentials">{{
                    editor.exit.socks === focus.web_socks
                      ? "Leave blank to keep the saved credentials."
                      : "Enter credentials for the new address or remove the saved credentials."
                  }}</small>
                  <label class="clear-credentials"
                    ><input
                      type="checkbox"
                      v-model="editor.clearCredentials"
                      @change="editor.exit.secret = ''"
                    />Remove saved credentials</label
                  >
                </template>
                <small v-else
                  >Leave blank if the proxy requires no authentication.
                  Otherwise, use a password of at least 12 characters.</small
                >
              </div>
            </div>
            <p v-if="editor.action === 'edit' && editor.exit.managed">
              Leave the profile blank to keep the current one.
            </p>
          </template>
          <div class="alert">
            <Info />Saving restarts only this exit. Its streams drain up to the
            configured timeout, and it routes again once health checks pass.
            Other exits keep serving.
          </div>
          <div class="flex">
            <button
              type="button"
              class="right"
              :disabled="checking"
              @click="go('Exits')"
            >
              Cancel
            </button>
            <button
              :disabled="checking"
              :class="editor.action === 'remove' ? 'remove-exit' : 'primary'"
            >
              {{ editor.action === "remove" ? "Confirm removal" : "Save exit" }}
            </button>
          </div>
        </form>
        <div class="split" v-else-if="focus">
          <aside class="panel">
            <div class="heading">
              <h2>Exit pool</h2>
              <small class="right">{{ ready.length }} ready</small>
            </div>
            <button
              v-for="(e, i) in exits"
              class="plain side"
              :aria-pressed="selected === i"
              @click="
                selected = i;
                notice = '';
              "
            >
              <b :class="'flag ' + e.cc" :data-cc="e.cc" /><span
                ><code>{{ e.id }}</code
                ><small>{{ e.city }}</small
                ><small v-if="snapshot.web_exits" class="exit-source">{{
                  e.web_socks ? "Admin" : "Startup"
                }}</small></span
              ><span class="badge right" :class="state(e)"
                ><i />{{ state(e) }}</span
              >
            </button>
          </aside>
          <div>
            <section class="panel padded">
              <div class="flex">
                <span
                  class="place"
                  v-if="snapshot.web_exits && focus.web_socks"
                  @keydown.esc="placing = null"
                >
                  <button
                    class="plain"
                    aria-label="Change country"
                    :disabled="checking || changes.length > 0"
                    @click="place('country')"
                  >
                    <b :class="'flag big ' + focus.cc" :data-cc="focus.cc" />
                  </button>
                  <span class="where">
                    <button
                      class="plain city"
                      :class="{ unset: !focus.city }"
                      aria-label="Change city"
                      :disabled="checking || changes.length > 0"
                      @click="place('city')"
                    >
                      {{ focus.city || "Set city" }}
                    </button>
                    <button
                      class="plain country"
                      :class="{ unset: !countryName(focus.cc) }"
                      aria-label="Change country"
                      :disabled="checking || changes.length > 0"
                      @click="place('country')"
                    >
                      {{ countryName(focus.cc) || "Set country" }}
                    </button>
                  </span>
                  <span class="pop place-pop" v-if="placing">
                    <Suggest
                      v-if="placing.field === 'country'"
                      v-model="placing.value"
                      autofocus
                      :options="countryOptions"
                      placeholder="Search countries"
                      label="Country"
                      @done="setPlace"
                      @cancel="placing = null"
                    />
                    <Suggest
                      v-else
                      v-model="placing.value"
                      autofocus
                      free
                      :options="cityOptions(focus.cc)"
                      placeholder="Search or type a city"
                      label="City"
                      @done="setPlace"
                      @cancel="placing = null"
                    />
                    <small
                      ><kbd>↵</kbd> save · <kbd>Esc</kbd> cancel · empty
                      clears</small
                    >
                  </span>
                </span>
                <template v-else>
                  <b :class="'flag big ' + focus.cc" :data-cc="focus.cc" />
                  <h2>{{ focus.city || focus.id }}</h2>
                </template>
                <code>{{ focus.id }}</code><span
                  class="badge right"
                  :class="state(focus)"
                  ><i />{{ state(focus) }}</span
                >
              </div>
              <div class="exit-tools" v-if="snapshot.web_exits">
                <template v-if="focus.web_socks">
                  <code>{{ focus.web_socks }}</code>
                  <button
                    class="plain link right"
                    :disabled="checking || changes.length > 0"
                    @click="editExit('edit', focus)"
                  >
                    <Pencil /> Edit exit
                  </button>
                  <button
                    class="plain remove-exit"
                    :disabled="checking || changes.length > 0"
                    @click="editExit('remove', focus)"
                  >
                    <Trash2 /> Remove
                  </button>
                </template>
                <small v-else
                  ><Lock /> Defined at startup. Update this exit in the gateway
                  configuration.</small
                >
              </div>
              <div class="details">
                <div>
                  Open streams<strong>{{ count(focus) }}</strong>
                </div>
                <div>
                  Latest probe<strong>{{
                    focus.ms === null ? "—" : focus.ms + " ms"
                  }}</strong>
                </div>
                <div>
                  Worker<strong>{{
                    focus.managed ? "Managed" : "External"
                  }}</strong>
                </div>
              </div>
              <div class="alert" v-if="state(focus) === 'Recovering'">
                <RefreshCw />
                <div>
                  <b
                    >{{ pending }} of {{ live.passes }} recovery checks
                    passed</b
                  >
                  <p>
                    New connections stay on the other exits until recovery
                    completes.
                  </p>
                </div>
              </div>
              <div class="alert error" v-if="state(focus) === 'Down'">
                <AlertTriangle />
                <div>
                  <b>Tunnel health check failed</b>
                  <p>Removed from rotation. Probes continue automatically.</p>
                </div>
              </div>
              <div class="alert ok" v-if="state(focus) === 'Ready'">
                <CheckCircle2 />This exit is ready for new connections.
              </div>
              <div class="alert" v-if="state(focus) === 'Degraded'">
                <AlertTriangle />
                <div>
                  <b>Degraded</b>
                  <p>
                    A recent probe failed or responses are slow. It still takes
                    connections{{
                      live.degraded ? " when no healthy exit is left" : ""
                    }}.
                  </p>
                </div>
              </div>
              <div class="alert cold" v-if="state(focus) === 'Cold'">
                <Snowflake />
                <div>
                  <b>Cold standby</b>
                  <p>
                    No worker runs and no probes are sent. It starts when a warm
                    exit fails.
                  </p>
                </div>
              </div>
              <div class="flex">
                <button
                  class="primary"
                  :disabled="
                    checking ||
                    ['Disabled', 'Draining', 'Cold'].includes(state(focus))
                  "
                  @click="probe([focus])"
                >
                  <RefreshCw :class="{ spin: checking }" />{{
                    checking ? "Checking…" : "Check now"
                  }}
                </button>
                <button
                  :disabled="
                    !['Draining', 'Ready', 'Degraded'].includes(state(focus)) ||
                    (routable(focus) && ready.length === 1)
                  "
                  @click="drain(focus)"
                >
                  <component
                    :is="focus.state === 'Draining' ? Play : Pause"
                  />{{ focus.state === "Draining" ? "Resume" : "Drain exit" }}
                </button>
              </div>
            </section>
            <section class="panel padded">
              <div class="flex">
                <h2>Probe history</h2>
                <span class="sub right">Last hour</span>
              </div>
              <div class="checks wide">
                <i v-for="bin in checks[selected]" :class="bin" />
              </div>
              <div class="labels">
                <span>{{ stamp(snapshot.now - 3600) }}</span><span>{{
                  stamp(snapshot.now - 1800)
                }}</span
                ><span>{{ stamp(snapshot.now) }}</span>
              </div>
              <div class="flex guide">
                <span><i />Passed</span><span><i class="bad" />Failed</span
                ><small class="right">One bar per minute</small>
              </div>
            </section>
            <section class="panel">
              <div class="heading">
                <h2>Recent events</h2>
                <button class="plain link right" @click="go('Activity')">
                  All activity <ArrowRight />
                </button>
              </div>
              <div
                class="log single"
                v-for="r in rows.filter((r) => r[2] === focus.id).slice(0, 4)"
              >
                <code>{{ r[0] }}</code>{{ r[3] }}
              </div>
              <p v-if="!rows.some((r) => r[2] === focus.id)" class="padded">
                No recent events for this exit.
              </p>
            </section>
          </div>
        </div>
      </template>
      <template v-if="page === 'Configuration'">
        <div class="sections">
          <button
            class="plain"
            v-for="s in ['Rotation', 'Warm pool', 'Health & limits', 'Review']"
            :aria-pressed="section === s"
            @click="switchSection(s)"
          >
            {{ s
            }}<span v-if="s === 'Review' && changes.length" class="num">{{
              changes.length
            }}</span>
          </button>
        </div>
        <div class="config" v-if="['Rotation', 'Warm pool'].includes(section)">
          <section class="panel padded" v-if="section === 'Rotation'">
            <h2>Rotation strategy</h2>
            <p>How should new connections be spread across warm exits?</p>
            <div class="choices">
              <template v-for="([name, icon, desc], i) in policies">
                <button
                  :aria-pressed="draft.policy === i"
                  :class="{ open: draft.policy === i && i > 0 }"
                  @click="choosePolicy(i)"
                >
                  <component :is="icon" /><span
                    ><b>{{ name }}</b
                    ><small>{{ desc }}</small></span
                  ><i class="right radio" />
                </button>
                <div class="nested" v-if="draft.policy === i && i === 1">
                  <div class="opt">
                    <button
                      class="plain toggle"
                      role="switch"
                      aria-label="Rotate on a schedule"
                      :aria-checked="draft.schedule"
                      @click="draft.schedule = !draft.schedule"
                    >
                      <i />
                    </button>
                    <div>
                      <b>Rotate on a schedule</b
                      ><small
                        >Close each connection after a random time in this
                        range. The client reconnects and gets a fresh random
                        exit, so long-lived sessions change IP too.</small
                      >
                    </div>
                  </div>
                  <template v-if="draft.schedule">
                    <div class="inputs range">
                      <label v-for="k in ['min', 'max']"
                        >{{ spans[k]
                        }}<span><input v-model.trim="draft[k]" /></span
                      ></label>
                    </div>
                    <div class="hint">
                      <Clock3 />Accepts 45s, 10m, 1h30m or 2h. Each connection
                      gets its own random time, so they don’t all reconnect at
                      once.
                    </div>
                  </template>
                </div>
                <div class="nested" v-if="draft.policy === i && i === 2">
                  <div class="opt">
                    <button
                      class="plain toggle"
                      role="switch"
                      aria-label="Also switch when degraded"
                      :aria-checked="draft.degraded"
                      @click="draft.degraded = !draft.degraded"
                    >
                      <i />
                    </button>
                    <div>
                      <b>Also switch when degraded</b
                      ><small
                        >Move new connections off the active exit as soon as it
                        degrades, without waiting for it to go down. This also
                        lets the warm pool replace degraded exits.</small
                      >
                    </div>
                  </div>
                  <div class="hint">
                    <Info />The active exit keeps its place after a switch. It
                    doesn’t move back on its own when the old exit recovers.
                  </div>
                </div>
              </template>
            </div>
            <div class="hint" v-if="large">
              <Info />Lists with more than {{ LARGE }} exits have a filter, move
              to top and bottom, and a position you can type.
            </div>
          </section>
          <section class="panel padded" v-else>
            <h2>Warm pool</h2>
            <p>
              Load many exits but keep only some tunnels running. Cold exits use
              no worker and send no probes.
            </p>
            <div class="inputs">
              <label
                >Max warm exits<span
                  ><input
                    type="number"
                    min="0"
                    v-model.number="draft.warm"
                  /><span class="unit">of {{ exits.length }}</span></span
                ></label
              >
              <label
                >Exits loaded<span
                  ><input :value="exits.length" disabled /><span class="unit"
                    >profiles</span
                  ></span
                ></label
              >
            </div>
            <div class="meter">
              <span class="wtier"><Flame />{{ pool.length }} warm</span>
              <div class="bar">
                <i
                  v-for="e in exits"
                  :class="
                    e.state === 'Cold'
                      ? ''
                      : ['Ready', 'Draining'].includes(e.state)
                        ? 'w'
                        : 'd'
                  "
                />
              </div>
              <span class="wtier"><Snowflake />{{ cold.length }} cold</span>
            </div>
            <div class="opt sub-opt">
              <button
                class="plain toggle"
                role="switch"
                aria-label="Replace degraded exits"
                :aria-checked="draft.degraded"
                @click="draft.degraded = !draft.degraded"
              >
                <i />
              </button>
              <div>
                <b>Replace degraded exits</b
                ><small
                  >Start a cold exit when a warm exit degrades, not only when it
                  goes down. Degraded means a failed probe that hasn’t yet
                  removed the exit, or probes slower than the limit under
                  Health. Failover uses the same setting.</small
                >
              </div>
            </div>
            <h3>When a warm exit fails</h3>
            <div class="flow">
              <div>
                <b>1 · Fails</b>It stops getting new connections. Open ones
                stay.
              </div>
              <ArrowRight />
              <div>
                <b>2 · Next cold starts</b>It warms up and joins once it passes
                its probes.
              </div>
              <ArrowRight />
              <div>
                <b>3 · Old one cools</b>It drains for up to the shutdown grace
                period, stops and goes to the end of the cold list.
              </div>
            </div>
            <div class="hint">
              <Info />If no cold exit is left, a failed exit stays warm and
              recovers in place. Set 0 to keep every exit warm.
            </div>
          </section>
          <section class="panel padded order-panel">
            <div class="flex">
              <h2>Exit order</h2>
              <span class="right sub" v-if="large"
                >{{ exits.length }} exits · {{ pool.length }} warm</span
              >
            </div>
            <p>
              {{
                draft.warm
                  ? "Warm exits take traffic. Cold exits start in this order when a warm exit fails."
                  : draft.policy === 2
                    ? "The first ready exit becomes active. On failure the next one takes over."
                    : "Toggle exits to change the pool. Order sets which exits start warm."
              }}
            </p>
            <div class="tools" v-if="large">
              <span class="search"
                ><Search /><input
                  v-model="query"
                  aria-label="Filter exits"
                  placeholder="Filter by ID, city or country"
              /></span>
              <div class="seg">
                <button
                  class="plain"
                  v-for="(n, t) in tiers"
                  :aria-pressed="tier === t"
                  @click="tier = t"
                >
                  {{ t }} {{ n }}
                </button>
              </div>
            </div>
            <div :class="{ scroller: large }">
              <template v-for="{ i, j, e } in rowsInOrder" :key="e.id">
                <div class="cut" v-if="j === standby">
                  <span
                    >Cold standby · started in this order when a warm exit
                    fails</span
                  >
                </div>
                <div class="order" :class="{ editing: position?.j === j }">
                  <span class="posedit" v-if="position?.j === j"
                    ><input
                      v-model="position.value"
                      :aria-label="'Position for ' + e.id"
                      @keydown.enter="placeAt"
                      @keydown.esc="position = null"
                      @blur="position = null"
                      v-focus
                    /><span class="pop"
                      >Move to 1–{{ draft.order.length }} <kbd>↵</kbd></span
                    ></span
                  >
                  <button
                    v-else-if="large"
                    class="plain pos"
                    :aria-label="'Position of ' + e.id"
                    @click="editPosition(j)"
                  >
                    {{ j + 1 }}
                  </button>
                  <code v-else>{{ j + 1 }}</code><b
                    :class="'flag ' + e.cc"
                    :data-cc="e.cc"
                  /><span class="who"
                    ><code>{{ e.id }}</code
                    ><small v-if="large">{{ e.city }}</small></span
                  ><span
                    class="badge Active"
                    v-if="live.policy === 2 && snapshot.active === e.id"
                    ><i />Active</span
                  ><span v-else class="badge" :class="state(e)"
                    ><Snowflake v-if="state(e) === 'Cold'" /><i v-else />{{
                      state(e)
                    }}</span
                  >
                  <span class="acts right">
                    <button
                      v-if="large"
                      :disabled="!j"
                      class="plain"
                      :aria-label="'Move ' + e.id + ' to top'"
                      @click="move(j, 0)"
                    >
                      <ArrowUpToLine />
                    </button>
                    <button
                      :disabled="!j"
                      class="plain"
                      :aria-label="'Move ' + e.id + ' up'"
                      @click="move(j, j - 1)"
                    >
                      <ArrowUp />
                    </button>
                    <button
                      :disabled="j === draft.order.length - 1"
                      class="plain"
                      :aria-label="'Move ' + e.id + ' down'"
                      @click="move(j, j + 1)"
                    >
                      <ArrowDown />
                    </button>
                    <button
                      v-if="large"
                      :disabled="j === draft.order.length - 1"
                      class="plain"
                      :aria-label="'Move ' + e.id + ' to bottom'"
                      @click="move(j, draft.order.length - 1)"
                    >
                      <ArrowDownToLine />
                    </button>
                  </span>
                  <button
                    class="plain toggle"
                    role="switch"
                    :aria-label="'Enable ' + e.id"
                    :aria-checked="draft.enabled[i]"
                    @click="draft.enabled[i] = !draft.enabled[i]"
                  >
                    <i />
                  </button>
                </div>
              </template>
              <p v-if="!rowsInOrder.length" class="none">No exits match.</p>
            </div>
            <div class="hint">
              <Lock />Worker addresses and WireGuard keys are managed on the
              host.
            </div>
          </section>
        </div>
        <div class="config" v-if="section === 'Health & limits'">
          <section
            class="panel padded"
            v-for="(set, i) in [
              ['interval', 'timeout', 'passes', 'failures', 'slow'],
              ['total', 'limit', 'budget', 'idle'],
            ]"
          >
            <h2>{{ i ? "Connection limits" : "Tunnel health" }}</h2>
            <p>
              {{
                i
                  ? "Bound the work accepted by the gateway."
                  : "Check each route through its WireGuard tunnel."
              }}
            </p>
            <div class="inputs">
              <label v-for="k in set"
                >{{ fields[k]
                }}<span
                  ><input
                    type="number"
                    :min="optional.includes(k) ? 0 : 1"
                    v-model.number="draft[k]"
                  />{{ units[k] || "" }}</span
                ></label
              >
            </div>
            <div class="hint">
              <Info />{{
                i
                  ? "When an exit reaches capacity, new connections use a ready spare."
                  : "Consecutive failed checks remove a ready exit. A stopped worker is removed at once. A failed check below the limit, or a probe slower than the degraded limit (0 is off), marks an exit degraded."
              }}
            </div>
          </section>
        </div>
        <section class="panel padded" v-if="section === 'Review'">
          <h2>
            {{
              changes.length
                ? "Review revision " + (rev + 1)
                : "No pending changes"
            }}
          </h2>
          <p>
            Current revision {{ rev }} · {{ changes.length }} changed
            {{ changes.length === 1 ? "setting" : "settings" }}
          </p>
          <template v-if="changes.length">
            <div class="diff cap">
              <span>Setting</span><span>Current</span><span>Proposed</span>
            </div>
            <div class="diff" v-for="r in changes">
              <b>{{ r[0] }}</b><code>{{ r[1] }}</code
              ><code>{{ r[2] }}</code>
            </div>
            <div class="alert ok" v-if="!validation">
              <ShieldCheck />
              <div>
                <b>Validation passed</b>
                <p>
                  {{ decimal(total) }} existing connections keep their current
                  route. You can roll back to revision {{ rev }}.
                </p>
              </div>
            </div>
          </template>
        </section>
        <div class="alert error" v-if="validation" role="alert">
          <AlertTriangle />{{ validation }}
        </div>
        <div class="save">
          <span>{{
            changes.length
              ? changes.length +
                " unsaved " +
                (changes.length === 1 ? "change" : "changes")
              : "No unsaved changes"
          }}</span>
          <button class="right" @click="reset" :disabled="!changes.length">
            Discard
          </button>
          <button
            class="primary"
            :disabled="!changes.length || !!validation"
            @click="section === 'Review' ? save() : review()"
          >
            {{
              section === "Review"
                ? "Apply revision " + (rev + 1)
                : "Review changes"
            }}
            <ArrowRight />
          </button>
        </div>
      </template>
      <template v-if="page === 'Activity'">
        <section class="panel">
          <div class="heading">
            <div class="seg">
              <button
                class="plain"
                v-for="f in ['All', 'Health', 'Routing', 'Configuration']"
                :aria-pressed="filter === f"
                @click="filter = f"
              >
                {{ f }}
              </button>
            </div>
            <span class="right sub">Time in UTC</span>
          </div>
          <div class="log cap">
            <span>Time</span><span>Category</span><span>Source</span
            ><span>Event</span>
          </div>
          <div
            class="log"
            v-for="r in rows.filter((r) => filter === 'All' || r[1] === filter)"
          >
            <code>{{ r[0] }}</code><span class="category">{{ r[1] }}</span
            ><code>{{ r[2] }}</code
            ><span>{{ r[3] }}</span>
          </div>
        </section>
        <div class="hint">
          <Lock />Client addresses, destinations and credentials are omitted.
        </div>
      </template>
    </main>
    <!-- Last, so it never shifts the order of the visible inputs. -->
    <input
      ref="picker"
      type="file"
      multiple
      accept=".conf,.zip"
      hidden
      @change="choose"
    />
  </template>
</template>
