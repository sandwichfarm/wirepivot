<script setup>
import { ref, computed, onUnmounted } from "vue";
import Suggest from "./Suggest.vue";
import Chips from "./Chips.vue";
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
  Layers,
  Ban,
  Server,
  CornerDownRight,
  Globe,
  Route,
  Users,
  ListOrdered,
  Gauge,
} from "lucide-vue-next";
const page = ref("Overview");
const tabs = [
  ["Overview", LayoutDashboard],
  ["Exits", Network],
  ["Pools", Layers],
  ["Rules", Route],
  ["Clients", Users],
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
// What a strategy prefers among the exits it may use.
const selections = [
  [
    "order",
    "Exit order",
    ListOrdered,
    "Use exits in their order on the Exits tab.",
  ],
  [
    "spread",
    "Location diversity",
    Globe,
    "Prefer an exit in a different place from the last one.",
  ],
  [
    "speed",
    "Speed",
    Gauge,
    "Test each exit's download speed on a schedule and prefer faster exits.",
  ],
];
// Diversity levels, coarsest first. Each is good enough at its own level.
const levels = {
  continent: "A different continent",
  country: "A different country",
  city: "A different city",
};
const SPEED = {
  url: "https://speed.cloudflare.com/__down?bytes=10000000",
  every: 1800,
  size: 10,
  prefer: "weighted",
  floor: 0,
};
// Selection settings are left out of the policy while at their defaults.
function readSpeed(s) {
  const out = { ...SPEED, ...s };
  return { ...out, every: format(out.every) };
}
const writeSpeed = (s) => ({ ...s, every: parse(s.every) });
// Speed settings only count while speed is selected. Otherwise send the
// defaults, so a field left half-edited cannot fail the save.
const speedOf = (p) => writeSpeed(p.select === "speed" ? p.speed : readSpeed());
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
  handover: "Seamless exit changes",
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
  section = ref("Health & limits");
const live = computed(() => saved.value);
// Pools, Rules and Configuration share one draft and its save bar.
const drafting = computed(() =>
  ["Pools", "Rules", "Configuration"].includes(page.value),
);
// The Configuration section in view, or none on the Pools and Rules pages.
const config = computed(() => page.value === "Configuration" && section.value);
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
      handover,
      continent,
      isolate,
    }) => ({
      continent,
      isolate: isolate || "off",
      has_credentials,
      mullvad_device,
      handover,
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
// Drained by hand, whether or not its last streams have closed yet.
const held = (e) => ["Draining", "Drained"].includes(e.state);
// Not running: cold, or drained once its last stream closed.
const asleep = (e) => ["Cold", "Drained"].includes(e.state);
const ready = computed(() => exits.value.filter(routable));
// Cold, drained and disabled exits are not expected to carry traffic.
const pool = computed(() =>
  exits.value.filter((e) => !["Cold", "Drained", "Disabled"].includes(e.state)),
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
// A pool's rotation and health keys, shared with the gateway's own tuning.
const own = [
  "schedule",
  "warm",
  "interval",
  "timeout",
  "passes",
  "failures",
  "slow",
];
const pick = (o, keys) => Object.fromEntries(keys.map((k) => [k, o[k]]));
function unpack(p, list) {
  const at = (id) => list.findIndex((e) => e.id === id);
  return {
    select: "order",
    spread: "country",
    ...p.tuning,
    speed: readSpeed(p.tuning.speed),
    // Left out of the policy while off.
    handover: !!p.tuning.handover,
    min: format(p.tuning.min),
    max: format(p.tuning.max),
    policy: modes.indexOf(p.policy),
    order: p.order.map(at),
    enabled: list.map((e) => !p.disabled.includes(e.id)),
    pools: (p.pools || []).map((pool) => ({
      name: pool.name,
      policy: modes.indexOf(pool.policy),
      select: "order",
      spread: "country",
      budget: 0,
      ...pool.rotation,
      speed: readSpeed(pool.rotation.speed),
      min: format(pool.rotation.min),
      max: format(pool.rotation.max),
      probes: pool.probes,
      order: pool.exits.map(at),
    })),
    rules: p.rules || [],
    route: p.default_route,
  };
}
function pack() {
  const { policy, order, enabled, min, max, pools, rules, route, ...tuning } =
    draft.value;
  return {
    revision: rev.value,
    policy: modes[policy],
    tuning: {
      ...tuning,
      min: parse(min),
      max: parse(max),
      speed: speedOf(tuning),
    },
    order: order.map((i) => exits.value[i].id),
    disabled: exits.value.filter((_, i) => !enabled[i]).map((e) => e.id),
    pools: pools.map((p) => ({
      name: p.name,
      policy: modes[p.policy],
      rotation: {
        ...pick(p, [...own, "select", "spread", "budget"]),
        speed: speedOf(p),
        min: parse(p.min),
        max: parse(p.max),
      },
      probes: p.probes,
      exits: p.order.map((i) => exits.value[i].id),
    })),
    rules,
    default_route: route,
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
// Proxies to networks with names of their own. A preset fills the usual local
// address and a rule for the network's names, and everything stays editable.
const networks = {
  other: { label: "Other SOCKS5", socks: "", pool: "", hosts: [], probes: [] },
  tor: {
    label: "Tor",
    socks: "127.0.0.1:9050",
    pool: "Tor",
    hosts: ["*.onion"],
    probes: [],
    isolate: "client",
  },
  i2p: {
    label: "I2P",
    socks: "127.0.0.1:4447",
    pool: "I2P",
    hosts: ["*.i2p"],
    probes: ["reg.i2p:80"],
  },
  fips: {
    label: "FIPS",
    socks: "",
    pool: "FIPS",
    hosts: ["*.fips"],
    probes: [],
  },
};
// Overlay networks connect slowly. A dedicated pool waits longer than the gateway.
const overlay = { budget: 60, timeout: 30, interval: 60 };
const isolations = {
  off: "Off",
  client: "Per client",
  host: "Per destination",
  connection: "Per connection",
};
function editExit(
  action,
  source = {
    id: "",
    city: "",
    country: "",
    managed: snapshot.value.wireproxy,
    web_socks: "",
    isolate: "off",
  },
) {
  go("Exits");
  editor.value = {
    action,
    clearCredentials: false,
    network: "other",
    dedicated: false,
    pool: "",
    hosts: [],
    probes: [],
    exit: {
      id: source.id,
      city: source.city,
      country: source.country,
      managed: source.managed,
      socks: source.web_socks,
      isolate: source.isolate,
      secret: "",
    },
  };
}
// Values the previous preset filled are replaced. Typed ones stay.
function preset(key) {
  const x = editor.value;
  const [was, next] = [networks[x.network], networks[key]];
  if ([was.socks, ""].includes(x.exit.socks)) x.exit.socks = next.socks;
  if ([was.pool.toLowerCase(), ""].includes(x.exit.id))
    x.exit.id = next.pool.toLowerCase();
  Object.assign(x, {
    network: key,
    dedicated: next.hosts.length > 0,
    pool: next.pool,
    hosts: [...next.hosts],
    probes: [...next.probes],
  });
  x.exit.isolate = next.isolate || "off";
}
async function applyExit() {
  const { action, exit, dedicated, pool, hosts, probes } = editor.value;
  const change =
    action === "remove" ? { action, id: exit.id } : { action, exit };
  if (editor.value.clearCredentials) change.clear_credentials = true;
  const route = action === "add" && !exit.managed && dedicated;
  if (route) change.route = { pool, hosts, probes, rotation: overlay };
  if (await sync("exits", { revision: rev.value, change })) {
    selected.value = Math.max(
      0,
      exits.value.findIndex((e) => e.id === exit.id),
    );
    notice.value = route
      ? "Proxy added. Connections to " +
        hosts.join(", ") +
        " now use the " +
        pool +
        " pool."
      : "Exit pool updated. Changed exits are restarting.";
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
    isolate: e.isolate,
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
  section.value = "Health & limits";
  poolTab.value = "Rotation";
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
        : "Check the exit ID, SOCKS address and credentials or profile. IDs and addresses must be unique, and so must each WireGuard key and peer pair. Isolation works only without credentials.",
    );
  if (path === "route" && r.status === 422)
    throw Error(
      "Check the destination, port and client IP, and the problems listed below.",
    );
  if (path === "clients" && r.status === 422)
    throw Error("Use a label of up to 32 characters that no other client has.");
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
      ruleEdit.value = renaming.value = null;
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
  labelling.value = null;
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
  go("Pools");
}
function gatewayHealth() {
  section.value = "Health & limits";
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
  const action = held(e) ? "resume" : "drain";
  if (await sync("change", { action, id: e.id }))
    notice.value =
      action === "drain"
        ? "Draining " +
          e.id +
          ". It takes no new streams, and open ones close after the drain window."
        : e.id + " resumed.";
}
// Rotation and health problems, for the gateway or one pool.
function rotationProblem(d, keys) {
  if (
    keys.some(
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
  if (d.select === "speed") {
    const every = parse(d.speed.every);
    if (!(every >= 60 && every <= 604800))
      return "Test speed between every 1m and every 7d.";
    if (!(d.speed.size >= 1 && d.speed.size <= 1000))
      return "Download between 1 and 1000 MB per speed test.";
    if (!d.speed.url.startsWith("https://"))
      return "Enter an https:// URL for the speed test.";
  }
  return "";
}
const validation = computed(() => {
  const d = draft.value;
  if (!d.enabled.includes(true)) return "Enable at least one exit.";
  if (
    !exits.value.some(
      (e, i) =>
        d.enabled[i] && ["Ready", "Degraded"].includes(e.health) && !held(e),
    )
  )
    return "Keep at least one ready exit enabled.";
  for (const p of d.pools) {
    const problem = rotationProblem(p, own.slice(1));
    if (problem) return p.name + ": " + problem;
  }
  if (d.rules.some((r) => !r.name.trim())) return "Give each rule a name.";
  const gone = d.rules.findIndex(
    (r) => r.to.pool && !d.pools.some((p) => p.name === r.to.pool),
  );
  if (gone >= 0)
    return "Rule " + (gone + 1) + " sends to a pool that no longer exists.";
  const problem = rotationProblem(d, Object.keys(fields));
  if (problem) return problem;
  if (d.limit > d.total) return "The per-exit limit exceeds the gateway limit.";
  return "";
});
const strategy = (p) =>
  policies[p.policy][0] +
  (p.policy === 1 && p.schedule ? ", " + p.min + "–" + p.max : "") +
  {
    order: "",
    spread: " · different " + p.spread,
    speed: p.speed.prefer === "fastest" ? " · fastest" : " · by speed",
  }[p.select];
// The selection settings in full, for the review.
const selectionLine = (p) =>
  p.select === "speed"
    ? [
        p.speed.prefer === "fastest" ? "Fastest exit" : "Shared by speed",
        "test every " + p.speed.every,
        p.speed.size + " MB",
        p.speed.floor ? "skip below " + p.speed.floor + " Mbps" : "no floor",
        p.speed.url,
      ].join(" · ")
    : p.select === "spread"
      ? levels[p.spread]
      : "Exit order";
// A pool's settings and members, one line each, for the review.
const poolLines = (p) => [
  selectionLine(p) +
    " · " +
    strategy(p) +
    " · warm " +
    (p.warm || "all") +
    " · checks " +
    [
      p.interval + "s",
      p.timeout + "s",
      p.passes,
      p.failures,
      p.slow || "off",
    ].join("/") +
    (p.probes.length ? " · " + p.probes.join(", ") : "") +
    (p.budget ? " · connect " + p.budget + "s" : ""),
  p.order.map((i) => exits.value[i].id).join(", ") || "No exits",
];
const routeName = (to) =>
  to === "default"
    ? "Default route"
    : to === "block"
      ? "Block"
      : (to.pool ?? to.exit);
function ruleLine(r) {
  const where = [
    r.hosts.join(", "),
    r.ports.length ? "port " + r.ports.join(", ") : "",
    r.clients.length ? "client " + r.clients.map(clientLabel).join(", ") : "",
  ].filter(Boolean);
  return (
    r.name +
    ": " +
    (where.join(" · ") || "anything") +
    " → " +
    routeName(r.to) +
    (r.countries.length
      ? " (" + r.countries.join(", ").toUpperCase() + ")"
      : "") +
    (r.fallback ? " · default route if down" : "") +
    (r.off ? " · off" : "")
  );
}
const changes = computed(() => {
  const d = draft.value,
    l = live.value,
    out = [];
  if (l.policy !== d.policy)
    out.push(["Strategy", policies[l.policy][0], policies[d.policy][0]]);
  if (selectionLine(l) !== selectionLine(d))
    out.push(["Exit selection", selectionLine(l), selectionLine(d)]);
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
  const pools = new Set([...l.pools, ...d.pools].map((p) => p.name));
  for (const name of pools) {
    const [a, b] = [l, d].map((s) => s.pools.find((p) => p.name === name));
    if (!a) out.push(["New pool " + name, "—", poolLines(b).join(" · ")]);
    else if (!b)
      out.push(["Removed pool " + name, poolLines(a).join(" · "), "—"]);
    else
      poolLines(a).forEach((x, k) => {
        const y = poolLines(b)[k];
        if (x !== y) out.push([(k ? "Members of " : "Pool ") + name, x, y]);
      });
  }
  for (let i = 0; i < Math.max(l.rules.length, d.rules.length); i++) {
    const [x, y] = [l, d].map((s) => (s.rules[i] ? ruleLine(s.rules[i]) : "—"));
    if (x !== y) out.push(["Rule " + (i + 1), x, y]);
  }
  const fallback = (to) => (to === "default" ? "All exits" : routeName(to));
  if (fallback(l.route) !== fallback(d.route))
    out.push(["Default route", fallback(l.route), fallback(d.route)]);
  return out;
});
// The pool being edited, or the gateway itself when there are no pools.
const poolSel = ref(0),
  poolTab = ref("Rotation");
const pi = computed(() =>
  draft.value.pools.length
    ? Math.min(poolSel.value, draft.value.pools.length - 1)
    : -1,
);
const cur = computed(() =>
  pi.value < 0 ? draft.value : draft.value.pools[pi.value],
);
// Move the exit at position `from` to position `to` in the current order.
function move(from, to) {
  const a = cur.value.order;
  a.splice(Math.max(0, Math.min(to, a.length - 1)), 0, ...a.splice(from, 1));
}
const large = computed(() => cur.value.order.length > LARGE);
// Where an exit is at one level, as the gateway reads its profile.
const scale = ["city", "country", "continent"];
const placeOf = (e, level) =>
  level === "city"
    ? e.city.trim() && e.cc + "/" + e.city.trim().toLowerCase()
    : level === "country"
      ? e.cc
      : e.continent;
// Known to be apart at this level or a coarser one, as in the gateway.
const apart = (a, b, level) =>
  scale.slice(scale.indexOf(level)).some((l) => {
    const [x, y] = [placeOf(a, l), placeOf(b, l)];
    return x && y && x !== y;
  });
// Why location diversity may not work as chosen for the current exits.
const placeNotes = computed(() => {
  const list = members(cur.value),
    level = cur.value.spread,
    out = [];
  if (list.length < 2) return ["Diversity needs at least two exits."];
  const who = pi.value < 0 ? "your exits" : "the exits in this pool";
  const lack = (field, name) => {
    const n = list.filter((e) => !e[field].trim()).length;
    if (n === list.length)
      out.push("None of " + who + " have a " + name + " defined.");
    else if (n)
      out.push(
        "Not all of " +
          who +
          " have a " +
          name +
          " defined: " +
          n +
          " of " +
          list.length +
          (n === 1 ? " is" : " are") +
          " missing one.",
      );
  };
  if (level === "city") lack("city", "city");
  lack("country", "country");
  const unknown = list.filter((e) => e.cc && !e.continent).length;
  if (level === "continent" && unknown)
    out.push(
      "Some of " +
        who +
        " have a country code with no known continent: " +
        unknown +
        " of " +
        list.length +
        ".",
    );
  const pairs = (l) => list.some((a) => list.some((b) => apart(a, b, l)));
  if (!pairs(level)) {
    const finer = scale.slice(0, scale.indexOf(level)).reverse().find(pairs);
    out.push(
      (list.some((e) => placeOf(e, level))
        ? "All of " +
          who +
          (level === "continent" ? " are on" : " are in") +
          " one " +
          level +
          ". "
        : "") +
        (finer
          ? "A different " + finer + " is used instead."
          : "Any exit may follow any other."),
    );
  }
  return out;
});
// Measured download speeds, relative to the fastest exit shown.
const mbps = (e) =>
  e.speed == null ? "Untested" : Math.round(e.speed) + " Mbps";
const fastest = computed(() =>
  Math.max(1, ...members(cur.value).map((e) => e.speed || 0)),
);
const tested = (e) =>
  e.tested
    ? "tested " + format(Math.max(1, snapshot.value.now - e.tested)) + " ago"
    : "";
// How each strategy uses a selection, by policy index.
const spreadHints = [
  "Round robin takes the least recently used exit that is far enough from the last one.",
  "Random draws among the exits that are far enough from the last one.",
  "When the active exit fails, the next exit far enough from it takes over.",
];
const speedHints = {
  weighted: [
    "Faster exits come round more often, in proportion to their speed.",
    "Faster exits are drawn more often, in proportion to their speed.",
    "When the active exit fails, the fastest usable exit takes over.",
  ],
  fastest: [
    "Every new connection goes to the fastest usable exit.",
    "Every new connection goes to the fastest usable exit.",
    "When the active exit fails, the fastest usable exit takes over.",
  ],
};
const query = ref(""),
  tier = ref("All"),
  position = ref(null);
const tiers = computed(() => {
  const d = draft.value,
    o = cur.value.order,
    e = exits.value;
  return {
    All: o.length,
    Warm: o.filter((i) => d.enabled[i] && !asleep(e[i])).length,
    Cold: o.filter((i) => d.enabled[i] && asleep(e[i])).length,
    Off: o.filter((i) => !d.enabled[i]).length,
  };
});
const rowsInOrder = computed(() => {
  const d = draft.value,
    q = query.value.trim().toLowerCase();
  return cur.value.order
    .map((i, j) => ({ i, j, e: exits.value[i] }))
    .filter(
      ({ i, e }) =>
        (!q ||
          [e.id, e.city, e.country].some((v) => v.toLowerCase().includes(q))) &&
        (tier.value === "All" ||
          (tier.value === "Off"
            ? !d.enabled[i]
            : d.enabled[i] && asleep(e) === (tier.value === "Cold"))),
    );
});
// With a warm limit, the first enabled exits in order start warm.
const standby = computed(() => {
  const c = cur.value;
  if (!c.warm || query.value || tier.value !== "All") return -1;
  let seen = 0;
  return c.order.findIndex((i) => draft.value.enabled[i] && ++seen > c.warm);
});
// Overview rows, grouped by pool when there are pools.
const groups = computed(() =>
  live.value.pools.length
    ? live.value.pools.map((p) => [
        p,
        shown.value.filter(([, i]) => p.order.includes(i)),
      ])
    : [[null, shown.value]],
);
// Pools: which pool holds an exit, who uses a pool, and edits to the set.
const poolOf = (s, i) => s.pools.find((p) => p.order.includes(i));
function usedBy(s, name) {
  const out = s.rules
    .map((r, i) => (r.to.pool === name ? "Rule " + (i + 1) : ""))
    .filter(Boolean);
  if (s.route.pool === name) out.unshift("Default route");
  return out;
}
const members = (p) => p.order.map((i) => exits.value[i]);
function health(list) {
  const warm = list.filter(
    (e) => !["Cold", "Drained", "Disabled"].includes(e.state),
  );
  return !list.some(routable)
    ? "Offline"
    : warm.some((e) => e.state !== "Ready")
      ? "Degraded"
      : "Healthy";
}
function newPool() {
  const d = draft.value;
  const keys = [...own, "policy", "min", "max", "select", "spread", "speed"];
  let name = "New pool",
    n = 1;
  while (d.pools.some((p) => p.name === name)) name = "New pool " + ++n;
  d.pools.push({
    name,
    ...clone(pick(d, keys)),
    budget: 0,
    probes: [],
    order: d.pools.length ? [] : [...d.order],
  });
  if (d.pools.length === 1) d.route = { pool: name };
  poolSel.value = d.pools.length - 1;
  if (page.value !== "Pools") go("Pools");
  renaming.value = { value: name };
}
const renaming = ref(null);
// Pool names stay unique, so rules keep pointing at the pool they named.
const nameTaken = computed(() => {
  const v = renaming.value.value.trim();
  return draft.value.pools.some((p) => p !== cur.value && p.name === v);
});
function rename() {
  const d = draft.value,
    p = cur.value,
    name = renaming.value.value.trim();
  renaming.value = null;
  for (const r of d.rules) if (r.to.pool === p.name) r.to = { pool: name };
  if (d.route.pool === p.name) d.route = { pool: name };
  p.name = name;
}
const canDelete = computed(() => {
  const d = draft.value,
    p = cur.value;
  return (
    !usedBy({ ...d, route: "block" }, p.name).length &&
    (d.pools.length === 1 || (!p.order.length && d.route.pool !== p.name))
  );
});
function deletePool() {
  const d = draft.value;
  const [p] = d.pools.splice(pi.value, 1);
  if (!d.pools.length) {
    Object.assign(
      d,
      pick(p, [...own, "policy", "min", "max", "select", "spread", "speed"]),
    );
    d.order = [...p.order];
    d.route = "default";
  }
}
// Move exit `i` from its pool to the end of pool `to`.
function moveExit(i, to) {
  const d = draft.value,
    from = poolOf(d, i);
  from.order.splice(from.order.indexOf(i), 1);
  d.pools[to].order.push(i);
}
const outsiders = computed(() =>
  draft.value.order.filter((i) => !cur.value.order.includes(i)),
);
// Rules: one draft rule is edited at a time and written back on Done.
const ruleEdit = ref(null);
function editRule(i) {
  const d = draft.value;
  ruleEdit.value = {
    at: i,
    position: i < 0 ? d.rules.length : i,
    rule:
      i < 0
        ? {
            name: "",
            off: false,
            hosts: [],
            ports: [],
            clients: [],
            countries: [],
            to: d.pools.length ? { pool: d.pools[0].name } : "block",
            fallback: false,
          }
        : clone(d.rules[i]),
  };
  window.scrollTo(0, 0);
}
const icons = {
  pool: Layers,
  exit: Server,
  default: CornerDownRight,
  block: Ban,
};
const kind = (to) => (to.pool ? "pool" : to.exit ? "exit" : to);
function sendTo(k) {
  const r = ruleEdit.value.rule;
  r.to =
    k === "pool"
      ? { pool: draft.value.pools[0].name }
      : k === "exit"
        ? { exit: exits.value[0].id }
        : k;
  if (k !== "pool") r.countries = [];
  if (!["pool", "exit"].includes(k)) r.fallback = false;
}
function doneRule() {
  const { at, position, rule } = ruleEdit.value;
  const list = draft.value.rules;
  rule.name = rule.name.trim();
  if (at >= 0) list.splice(at, 1);
  list.splice(position, 0, rule);
  ruleEdit.value = null;
}
function deleteRule() {
  draft.value.rules.splice(ruleEdit.value.at, 1);
  ruleEdit.value = null;
}
function moveRule(i, to) {
  const list = draft.value.rules;
  list.splice(to, 0, ...list.splice(i, 1));
}
// Hits count only for a rule unchanged since it was applied.
function hits(r) {
  const k = live.value.rules.findIndex(
    (x) => JSON.stringify(x) === JSON.stringify(r),
  );
  return k < 0 ? "—" : decimal(snapshot.value.hits[k]);
}
// Clients the gateway has seen or labelled, open sessions first.
const clients = computed(() => snapshot.value.clients);
const clientNames = computed(() =>
  Object.fromEntries(clients.value.map((c) => [c.address, c.name])),
);
const activeClients = computed(() => clients.value.filter((c) => c.sessions));
const v4 = (ip) => ip.split(".").reduce((n, x) => n * 256 + Number(x), 0);
// Whether a rule's client pattern takes in this address. IPv6 networks match
// only their exact address here; the gateway applies the full CIDR.
function covers(net, ip) {
  const [base, bits] = net.split("/");
  if (!bits || !base.includes(".") || !ip.includes(".")) return base === ip;
  const size = 2 ** (32 - Number(bits));
  return Math.floor(v4(base) / size) === Math.floor(v4(ip) / size);
}
const clientRules = (c) =>
  draft.value.rules.filter((r) => r.clients.some((n) => covers(n, c.address)));
const clientLabel = (h) =>
  clientNames.value[h] ? clientNames.value[h] + " (" + h + ")" : h;
function ago(t) {
  const s = snapshot.value.now - t;
  if (s < 60) return "Just now";
  const [unit, n] = steps.find(([, n]) => s >= n);
  return Math.floor(s / n) + unit + " ago";
}
function size(n) {
  const i = Math.min(4, Math.floor(Math.log10(Math.max(n, 1)) / 3));
  return (
    (n / 1000 ** i).toFixed(i ? 1 : 0) + " " + ["B", "kB", "MB", "GB", "TB"][i]
  );
}
const labelling = ref(null);
function editLabel(c) {
  labelling.value = { address: c.address, name: c.name };
}
async function saveLabel() {
  const address = labelling.value.address,
    name = labelling.value.name.trim();
  if (await sync("clients", { address, name })) {
    labelling.value = null;
    notice.value = name
      ? address + " is now labelled " + name + "."
      : "Removed the label from " + address + ".";
  }
}
// A new rule that matches one client, ready for a destination and target.
function ruleFor(c) {
  go("Rules");
  editRule(-1);
  Object.assign(ruleEdit.value.rule, {
    name: c.name || c.address,
    clients: [c.address],
  });
}
// Known clients the rule being edited does not name yet.
const pickable = computed(() =>
  clients.value
    .filter((c) => !ruleEdit.value.rule.clients.includes(c.address))
    .slice(0, 8),
);
const targets = [
  ["pool", Layers, "A pool", "Rotate inside a group of exits"],
  ["exit", Server, "One exit", "Pin to a single exit"],
  [
    "default",
    CornerDownRight,
    "Default route",
    "Stop here and skip later rules",
  ],
  ["block", Ban, "Block", "Refuse the connection"],
];
// Test a destination against the draft. The gateway matches; nothing is sent.
const tester = ref({ host: "", port: 443, client: "", result: null });
async function testRoute() {
  const t = tester.value;
  try {
    const { rule } = await request("route", {
      policy: pack(),
      host: t.host.trim(),
      port: t.port,
      client: t.client.trim() || null,
    });
    t.result = { rule };
  } catch (e) {
    t.result = { error: e.message };
  }
}
function editPosition(j) {
  position.value = { j, value: String(j + 1) };
}
function placeAt() {
  const { j, value } = position.value;
  position.value = null;
  if (/^\d+$/.test(value.trim())) move(j, Number(value) - 1);
}
function choosePolicy(i) {
  cur.value.policy = i;
}
function reset() {
  draft.value = clone(live.value);
  ruleEdit.value = renaming.value = null;
  section.value = "Health & limits";
  notice.value = "";
}
async function save() {
  const old = clone(live.value);
  if (await sync("policy", pack())) {
    previous.value = old;
    section.value = "Health & limits";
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
  go("Configuration");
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
            <component :is="icon" />{{ title
            }}<span
              v-if="title === 'Configuration' && changes.length"
              class="num"
              aria-hidden="true"
              >{{ changes.length }}</span
            >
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
                : page === "Pools"
                  ? "Group exits and choose how each group rotates, warms up and checks its health."
                  : page === "Rules"
                    ? "Send each destination to a pool, a single exit or nowhere. The first matching rule wins."
                    : page === "Clients"
                      ? "Who connects through the gateway, active clients first. Label an address to find it in rules."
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
        <code v-if="drafting" class="sub">Revision {{ rev }}</code>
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
              <span>{{
                live.pools.length ? "Routing" : "Rotation strategy"
              }}</span><button class="plain policyLink" @click="configure">
                {{
                  live.pools.length
                    ? live.pools.length +
                      (live.pools.length === 1 ? " pool · " : " pools · ") +
                      live.rules.length +
                      (live.rules.length === 1 ? " rule" : " rules")
                    : policies[live.policy][0]
                }}
                <ChevronRight />
              </button>
              <small
                v-if="!live.pools.length && live.policy === 1 && live.schedule"
                class="schedule"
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
        <div class="ptiles" v-if="live.pools.length">
          <div class="panel ptile" v-for="p in live.pools">
            <div class="flex">
              <span class="ic"><Layers /></span><b>{{ p.name }}</b
              ><span class="badge right" :class="health(members(p))"
                ><i />{{ health(members(p)) }}</span
              >
            </div>
            <div class="meta">
              <span
                >Connections<strong>{{
                  decimal(members(p).reduce((n, e) => n + e.count, 0))
                }}</strong></span
              ><span
                >Ready<strong
                  >{{ members(p).filter(routable).length }} /
                  {{ p.order.length }}</strong
                ></span
              >
            </div>
            <div class="bar">
              <i
                v-for="e in members(p)"
                :class="
                  asleep(e)
                    ? ''
                    : ['Ready', 'Draining'].includes(e.state)
                      ? 'w'
                      : 'd'
                "
              />
            </div>
            <div class="meta">
              <small>{{ strategy(p) }}</small><small>{{
                usedBy(live, p.name).join(", ") || "Unused"
              }}</small>
            </div>
          </div>
        </div>
        <section class="panel">
          <div class="heading">
            <h2>{{ live.pools.length ? "Exits by pool" : "Exit pool" }}</h2>
            <span class="sub">Updated {{ stamp(snapshot.now) }} UTC</span
            ><button class="plain right link" @click="go('Exits')">
              Manage exits <ArrowRight />
            </button>
          </div>
          <div class="row cap">
            <span>Exit</span><span>Status</span><span>Connections</span
            ><span>Latency</span><span>Health · 1h</span>
          </div>
          <template v-for="[g, list] in groups">
            <div class="grouprow" v-if="g">
              <span class="pchip pool"><Layers />{{ g.name }}</span
              ><b
                >{{ g.order.length }}
                {{ g.order.length === 1 ? "exit" : "exits" }}</b
              >{{ strategy(g)
              }}<span class="right">{{ usedBy(live, g.name).join(", ") }}</span>
            </div>
            <button
              class="row plain"
              v-for="[e, i] in list"
              @click="inspect(i)"
            >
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
          </template>
          <button
            v-if="exits.length > LARGE && cold.length"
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
                    editor.exit.isolate = 'off';
                    editor.network = 'other';
                    editor.dedicated = false;
                  "
                >
                  <option :value="true" :disabled="!snapshot.wireproxy">
                    WireGuard
                  </option>
                  <option :value="false">External SOCKS5</option>
                </select></label
              >
              <template v-if="!editor.exit.managed">
                <label v-if="editor.action === 'add'"
                  >Network<select
                    :value="editor.network"
                    @change="preset($event.target.value)"
                  >
                    <option v-for="(n, k) in networks" :value="k">
                      {{ n.label }}
                    </option>
                  </select></label
                >
                <label
                  >Stream isolation<select v-model="editor.exit.isolate">
                    <option v-for="(label, k) in isolations" :value="k">
                      {{ label }}
                    </option>
                  </select></label
                >
              </template>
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
            <p v-if="editor.exit.isolate !== 'off'" class="sub">
              Each {{ isolations[editor.exit.isolate].slice(4) }} gets its own
              made-up SOCKS login. Tor keeps streams with different logins on
              different circuits.
            </p>
            <div
              class="dedicate"
              v-if="editor.action === 'add' && !editor.exit.managed"
            >
              <label class="clear-credentials"
                ><input type="checkbox" v-model="editor.dedicated" />Use only
                for some destinations</label
              >
              <small v-if="!editor.dedicated"
                >The exit joins the default route's pool and takes general
                traffic, like any other exit.{{
                  editor.network === "other"
                    ? ""
                    : " Tor and I2P connect slowly: give that pool a connect budget and probe timeout of 30 s or more under Pools."
                }}</small
              >
              <template v-else>
                <small
                  >The exit gets a pool of its own, and a rule at the top sends
                  these destinations there. When the pool is down they are
                  refused, never sent elsewhere.{{
                    snapshot.policy.pools?.length
                      ? ""
                      : " Your other exits move to a new pool named Main, which becomes the default route."
                  }}</small
                >
                <div class="inputs">
                  <label
                    >Pool<input
                      v-model.trim="editor.pool"
                      required
                      maxlength="32"
                      placeholder="Tor"
                  /></label>
                  <label class="full"
                    >Destinations<Chips
                      v-model="editor.hosts"
                      :max="16"
                      lower
                      label="Destinations"
                      placeholder="*.onion"
                  /></label>
                  <label class="full"
                    >Health checks <small>Optional</small
                    ><Chips
                      v-model="editor.probes"
                      :max="8"
                      label="Health check targets"
                      placeholder="host:port or https:// URL"
                  /></label>
                </div>
                <small
                  >Leave health checks empty to use the gateway's HTTPS probes.
                  Add a <code>host:port</code> inside the network when the proxy
                  can't reach the public internet. A new pool allows
                  {{ overlay.budget }} s to connect and {{ overlay.timeout }} s
                  per check. Change them under Pools.</small
                >
                <div class="alert error" v-if="!snapshot.allow_domains">
                  <AlertTriangle />The gateway refuses host names, so this rule
                  can't match. Set allow_domains = true in its configuration.
                </div>
              </template>
            </div>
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
              :disabled="
                checking ||
                (editor.dedicated &&
                  !editor.exit.managed &&
                  !editor.hosts.length)
              "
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
              <div class="hint" v-if="focus.handover">
                <Info />Changing tunnels. The previous tunnel takes new
                connections until this one passes its checks.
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
                <div v-if="!focus.managed">
                  Stream isolation<strong>{{
                    isolations[focus.isolate]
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
              <div class="alert cold" v-if="held(focus)">
                <Pause />
                <div>
                  <b>{{
                    focus.state === "Draining" ? "Draining" : "Drained"
                  }}</b>
                  <p>
                    {{
                      focus.state === "Draining"
                        ? "It takes no new streams. Open streams close when the drain window ends."
                        : "No worker runs and no streams are open."
                    }}
                    It stays out of rotation until you resume it.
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
                    ['Disabled', 'Draining', 'Drained', 'Cold'].includes(
                      state(focus),
                    )
                  "
                  @click="probe([focus])"
                >
                  <RefreshCw :class="{ spin: checking }" />{{
                    checking ? "Checking…" : "Check now"
                  }}
                </button>
                <button
                  :disabled="
                    !['Draining', 'Drained', 'Ready', 'Degraded'].includes(
                      state(focus),
                    ) ||
                    (routable(focus) && ready.length === 1)
                  "
                  @click="drain(focus)"
                >
                  <component :is="held(focus) ? Play : Pause" />{{
                    held(focus) ? "Resume" : "Drain exit"
                  }}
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
      <template v-if="drafting">
        <div class="sections" v-if="page === 'Configuration'">
          <button
            class="plain"
            v-for="s in ['Health & limits', 'Review']"
            :aria-pressed="section === s"
            @click="switchSection(s)"
          >
            {{ s
            }}<span v-if="s === 'Review' && changes.length" class="num">{{
              changes.length
            }}</span>
          </button>
        </div>
        <div class="split pools" v-if="page === 'Pools'">
          <aside class="panel">
            <div class="heading">
              <h2>Pools</h2>
              <small class="right">{{ exits.length }} exits</small>
            </div>
            <button
              v-if="!draft.pools.length"
              class="plain side"
              aria-pressed="true"
            >
              <span class="ic"><Layers /></span
              ><span
                ><b>All exits</b
                ><small>{{ strategy(draft) }} · no pools</small></span
              >
            </button>
            <button
              v-for="(p, k) in draft.pools"
              class="plain side"
              :aria-pressed="pi === k"
              @click="
                poolSel = k;
                renaming = null;
              "
            >
              <span class="ic"><Layers /></span
              ><span
                ><b>{{ p.name }}</b
                ><small
                  >{{ p.order.length }}
                  {{ p.order.length === 1 ? "exit" : "exits" }} ·
                  {{ strategy(p) }}</small
                ></span
              ><span class="badge right" :class="health(members(p))"
                ><i />{{ members(p).filter(routable).length }} ready</span
              >
            </button>
            <div class="newp">
              <button @click="newPool"><Plus /> New pool</button>
            </div>
          </aside>
          <section class="panel pool-panel">
            <div class="flex pool-head padded">
              <span class="ic"><Layers /></span>
              <h2 v-if="pi < 0">All exits</h2>
              <form
                v-else-if="renaming"
                class="flex rename"
                @submit.prevent="rename"
              >
                <input
                  v-model="renaming.value"
                  aria-label="Pool name"
                  maxlength="32"
                  v-focus
                  @keydown.esc="renaming = null"
                /><button
                  class="primary"
                  :disabled="!renaming.value.trim() || nameTaken"
                >
                  Save name
                </button>
                <small class="taken" v-if="nameTaken"
                  >Another pool has this name</small
                >
              </form>
              <template v-else>
                <h2>{{ cur.name }}</h2>
                <span class="tag" v-for="u in usedBy(draft, cur.name)">{{
                  u
                }}</span>
                <button
                  class="plain link right"
                  @click="renaming = { value: cur.name }"
                >
                  <Pencil />Rename
                </button>
                <button
                  class="plain remove-exit"
                  :disabled="!canDelete"
                  :title="
                    canDelete
                      ? ''
                      : 'Move its exits out and remove the rules that use it first'
                  "
                  @click="deletePool"
                >
                  <Trash2 />Delete
                </button>
              </template>
            </div>
            <div class="sections pool-tabs">
              <button
                class="plain"
                v-for="t in [
                  'Rotation',
                  'Selection',
                  'Warm pool',
                  'Health checks',
                  'Exits',
                ]"
                :aria-pressed="poolTab === t"
                @click="poolTab = t"
              >
                {{ t
                }}<span
                  class="num warn"
                  v-if="
                    t === 'Selection' &&
                    cur.select === 'spread' &&
                    placeNotes.length
                  "
                  :title="placeNotes.join(' ')"
                  ><AlertTriangle /></span
                ><span
                  v-if="
                    t === 'Exits' ||
                    (t === 'Health checks' && pi >= 0 && cur.probes.length)
                  "
                  class="num"
                  >{{
                    t === "Exits" ? cur.order.length : cur.probes.length
                  }}</span
                >
              </button>
            </div>
            <div class="padded pool-body" v-if="poolTab === 'Rotation'">
              <p>
                How should new connections be spread across warm exits{{
                  pi >= 0 ? " in this pool" : ""
                }}?
              </p>
              <div class="choices">
                <template v-for="([name, icon, desc], i) in policies">
                  <button
                    :aria-pressed="cur.policy === i"
                    :class="{ open: cur.policy === i && i > 0 }"
                    @click="choosePolicy(i)"
                  >
                    <component :is="icon" /><span
                      ><b>{{ name }}</b
                      ><small>{{ desc }}</small></span
                    ><i class="right radio" />
                  </button>
                  <div class="nested" v-if="cur.policy === i && i === 1">
                    <div class="opt">
                      <button
                        class="plain toggle"
                        role="switch"
                        aria-label="Rotate on a schedule"
                        :aria-checked="cur.schedule"
                        @click="cur.schedule = !cur.schedule"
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
                    <template v-if="cur.schedule">
                      <div class="inputs range">
                        <label v-for="k in ['min', 'max']"
                          >{{ spans[k]
                          }}<span><input v-model.trim="cur[k]" /></span
                        ></label>
                      </div>
                      <div class="hint">
                        <Clock3 />Accepts 45s, 10m, 1h30m or 2h. Each connection
                        gets its own random time, so they don’t all reconnect at
                        once.
                      </div>
                    </template>
                  </div>
                  <div class="nested" v-if="cur.policy === i && i === 2">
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
                          >Move new connections off the active exit as soon as
                          it degrades, without waiting for it to go down. This
                          also lets the warm pool replace degraded exits.</small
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
            </div>
            <div class="padded pool-body" v-if="poolTab === 'Selection'">
              <p>
                Which exits should
                {{ policies[cur.policy][0].toLowerCase() }} prefer{{
                  pi >= 0 ? " in this pool" : ""
                }}? A preference never refuses a connection. When no exit fits
                it, any usable exit serves.
              </p>
              <div class="choices">
                <template v-for="[key, name, icon, desc] in selections">
                  <button
                    :aria-pressed="cur.select === key"
                    :class="{ open: cur.select === key && key !== 'order' }"
                    @click="cur.select = key"
                  >
                    <component :is="icon" /><span
                      ><b>{{ name }}</b
                      ><small>{{ desc }}</small></span
                    ><i class="right radio" />
                  </button>
                  <div
                    class="nested"
                    v-if="cur.select === key && key === 'spread'"
                  >
                    <div class="seg levels">
                      <button
                        class="plain"
                        v-for="(label, l) in levels"
                        :aria-pressed="cur.spread === l"
                        @click="cur.spread = l"
                      >
                        {{ label }}
                      </button>
                    </div>
                    <div class="hint">
                      <Info />{{ spreadHints[cur.policy] }} Without one, a finer
                      level is tried, then any exit.
                    </div>
                    <div class="alert note" v-for="n in placeNotes">
                      <AlertTriangle />{{ n }}
                    </div>
                    <div class="alert ok note" v-if="!placeNotes.length">
                      <CheckCircle2 />Every exit has the location this level
                      needs.
                    </div>
                  </div>
                  <div
                    class="nested"
                    v-if="cur.select === key && key === 'speed'"
                  >
                    <div class="seg levels">
                      <button
                        class="plain"
                        v-for="[v, label] in [
                          ['weighted', 'Share by speed'],
                          ['fastest', 'Fastest only'],
                        ]"
                        :aria-pressed="cur.speed.prefer === v"
                        @click="cur.speed.prefer = v"
                      >
                        {{ label }}
                      </button>
                    </div>
                    <div class="hint">
                      <Info />{{ speedHints[cur.speed.prefer][cur.policy] }}
                    </div>
                    <div class="inputs">
                      <label
                        >Test every<span
                          ><input
                            v-model.trim="cur.speed.every"
                            class="mono" /></span
                      ></label>
                      <label
                        >Download up to<span
                          ><input
                            type="number"
                            min="1"
                            v-model.number="cur.speed.size"
                          /><span class="unit">MB</span></span
                        ></label
                      >
                      <label
                        >Skip exits below<span
                          ><input
                            type="number"
                            min="0"
                            v-model.number="cur.speed.floor"
                          /><span class="unit">Mbps</span></span
                        ></label
                      >
                      <label
                        >Speed test URL<span
                          ><input
                            v-model.trim="cur.speed.url"
                            class="mono" /></span
                      ></label>
                    </div>
                    <div class="speeds">
                      <div class="speed" v-for="e in members(cur)">
                        <b :class="'flag ' + e.cc" :data-cc="e.cc" /><code>{{
                          e.id
                        }}</code
                        ><span class="track"
                          ><i
                            :style="{
                              width: ((e.speed || 0) / fastest) * 100 + '%',
                            }"
                        /></span>
                        <b class="rate">{{ mbps(e) }}</b>
                        <small>{{ tested(e) }}</small>
                      </div>
                    </div>
                    <div class="hint">
                      <Clock3 />Warm exits are tested one at a time through
                      their tunnel. The warm pool starts the fastest measured
                      exits first. Cold exits keep their last result.
                    </div>
                  </div>
                </template>
              </div>
            </div>
            <div class="padded pool-body" v-if="poolTab === 'Warm pool'">
              <p>
                Load many exits but keep only some tunnels running. Cold exits
                use no worker and send no probes.
              </p>
              <div class="inputs">
                <label
                  >Max warm exits<span
                    ><input
                      type="number"
                      min="0"
                      v-model.number="cur.warm"
                    /><span class="unit">of {{ cur.order.length }}</span></span
                  ></label
                >
                <label
                  >Exits loaded<span
                    ><input :value="cur.order.length" disabled /><span
                      class="unit"
                      >profiles</span
                    ></span
                  ></label
                >
              </div>
              <div class="meter">
                <span class="wtier"
                  ><Flame />{{
                    members(cur).filter((e) => !asleep(e)).length
                  }}
                  warm</span
                >
                <div class="bar">
                  <i
                    v-for="e in members(cur)"
                    :class="
                      asleep(e)
                        ? ''
                        : ['Ready', 'Draining'].includes(e.state)
                          ? 'w'
                          : 'd'
                    "
                  />
                </div>
                <span class="wtier"
                  ><Snowflake />{{
                    members(cur).filter(asleep).length
                  }}
                  cold</span
                >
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
                    >Start a cold exit when a warm exit degrades, not only when
                    it goes down. Degraded means a failed probe that hasn’t yet
                    removed the exit, or probes slower than the limit under
                    Health. Failover uses the same setting.</small
                  >
                </div>
              </div>
              <template v-if="pi < 0">
                <h3>When a warm exit fails</h3>
                <div class="flow">
                  <div>
                    <b>1 · Fails</b>It stops getting new connections. Open ones
                    stay.
                  </div>
                  <ArrowRight />
                  <div>
                    <b>2 · Next cold starts</b>It warms up and joins once it
                    passes its probes.
                  </div>
                  <ArrowRight />
                  <div>
                    <b>3 · Old one cools</b>It drains for up to the shutdown
                    grace period, stops and goes to the end of the cold list.
                  </div>
                </div>
              </template>
              <div class="hint">
                <Info />If no cold exit is left, a failed exit stays warm and
                recovers in place. Set 0 to keep every exit warm.
              </div>
            </div>
            <div
              class="padded pool-body"
              v-if="poolTab === 'Health checks' && pi < 0"
            >
              <p>
                Without pools, every exit uses the gateway's tunnel health
                checks and probe targets.
              </p>
              <button class="plain link" @click="gatewayHealth">
                Edit them under Health &amp; limits<ArrowRight />
              </button>
            </div>
            <div
              class="padded pool-body"
              v-if="poolTab === 'Health checks' && pi >= 0"
            >
              <p>
                Probe each exit in this pool through its tunnel. Leave targets
                empty to use the gateway's probes.
              </p>
              <Chips
                v-model="cur.probes"
                :max="8"
                label="Health check targets"
                placeholder="https:// URL or host:port"
              />
              <div class="hint">
                <Info /><span
                  >An <code>https://</code> URL passes on a response.
                  <code>host:port</code> passes when the exit opens a connection
                  to it, for networks that can't reach the gateway's
                  probes.</span
                >
              </div>
              <div class="inputs">
                <label v-for="k in own.slice(2)"
                  >{{ fields[k]
                  }}<span
                    ><input
                      type="number"
                      :min="optional.includes(k) ? 0 : 1"
                      v-model.number="cur[k]"
                    />{{ units[k] || "" }}</span
                  ></label
                >
                <label
                  >Connect budget<span
                    ><input
                      type="number"
                      min="0"
                      max="120"
                      v-model.number="cur.budget"
                    />s</span
                  ><small
                    >0 uses the gateway's {{ draft.budget }} s. Tor and I2P need
                    longer.</small
                  ></label
                >
              </div>
            </div>
            <div class="padded pool-body" v-if="poolTab === 'Exits'">
              <div class="flex" v-if="large">
                <span class="sub"
                  >{{ cur.order.length }} exits · {{ tiers.Warm }} warm</span
                >
              </div>
              <p>
                {{
                  cur.warm
                    ? "Warm exits take traffic. Cold exits start in this order when a warm exit fails."
                    : cur.policy === 2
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
                        >Move to 1–{{ cur.order.length }} <kbd>↵</kbd></span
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
                    ><small class="rate" v-if="cur.select === 'speed'">{{
                      mbps(e)
                    }}</small
                    ><span
                      class="badge Active"
                      v-if="snapshot.active.includes(e.id)"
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
                        :disabled="j === cur.order.length - 1"
                        class="plain"
                        :aria-label="'Move ' + e.id + ' down'"
                        @click="move(j, j + 1)"
                      >
                        <ArrowDown />
                      </button>
                      <button
                        v-if="large"
                        :disabled="j === cur.order.length - 1"
                        class="plain"
                        :aria-label="'Move ' + e.id + ' to bottom'"
                        @click="move(j, cur.order.length - 1)"
                      >
                        <ArrowDownToLine />
                      </button>
                    </span>
                    <select
                      v-if="draft.pools.length > 1"
                      class="move-pool"
                      :aria-label="'Move ' + e.id + ' to another pool'"
                      :value="pi"
                      @change="moveExit(i, Number($event.target.value))"
                    >
                      <option v-for="(p, k) in draft.pools" :value="k">
                        {{ k === pi ? "In " + p.name : "Move to " + p.name }}
                      </option>
                    </select>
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
                <p v-if="!rowsInOrder.length" class="none">
                  {{
                    cur.order.length
                      ? "No exits match."
                      : "No exits in this pool yet."
                  }}
                </p>
              </div>
              <label class="move-here" v-if="pi >= 0 && outsiders.length"
                >Move an exit here<select
                  :value="-1"
                  @change="
                    moveExit(Number($event.target.value), pi);
                    $event.target.value = -1;
                  "
                >
                  <option :value="-1" disabled>Choose an exit</option>
                  <option v-for="i in outsiders" :value="i">
                    {{ exits[i].id }} · from {{ poolOf(draft, i).name }}
                  </option>
                </select></label
              >
              <div class="hint">
                <Lock v-if="pi < 0" /><Info v-else />{{
                  pi < 0
                    ? "Worker addresses and WireGuard keys are managed on the host."
                    : "An exit belongs to one pool. Moving it here takes it out of its current pool."
                }}
              </div>
            </div>
          </section>
        </div>
        <template v-if="page === 'Rules'">
          <form
            v-if="ruleEdit"
            class="panel padded rule-editor"
            autocomplete="off"
            @submit.prevent="doneRule"
          >
            <div class="flex">
              <h2>
                {{
                  ruleEdit.at < 0
                    ? "New rule"
                    : "Edit rule " + (ruleEdit.at + 1)
                }}
              </h2>
              <button
                type="button"
                class="plain right"
                aria-label="Close"
                @click="ruleEdit = null"
              >
                <X />
              </button>
            </div>
            <p>
              A connection matches when its destination matches any pattern, and
              its port and client match if set. Empty fields match anything.
            </p>
            <h3><span class="st">1</span>Match destinations</h3>
            <Chips
              v-model="ruleEdit.rule.hosts"
              label="Destinations"
              placeholder="Add a name, *.suffix, IP or CIDR"
            />
            <div class="hint">
              <Info /><span
                ><code>example.com</code> matches that name only.
                <code>*.example.com</code> matches its subdomains.
                <code>203.0.113.0/24</code> matches IP destinations.</span
              >
            </div>
            <div class="inputs">
              <label
                >Ports <small>Optional</small
                ><Chips
                  v-model="ruleEdit.rule.ports"
                  :max="16"
                  label="Ports"
                  placeholder="Any port, or 443 or 9100-9199"
              /></label>
              <label
                >Clients <small>Optional</small
                ><Chips
                  v-model="ruleEdit.rule.clients"
                  :max="16"
                  :names="clientNames"
                  label="Clients"
                  placeholder="Any client, or 10.0.0.0/8"
              /></label>
            </div>
            <div class="known" v-if="pickable.length">
              <span>Known clients</span>
              <button
                type="button"
                class="plain"
                v-for="c in pickable"
                :key="c.address"
                :aria-label="'Match client ' + c.address"
                @click="ruleEdit.rule.clients.push(c.address)"
              >
                <i v-if="c.sessions" class="live" /><Plus />{{
                  c.name || c.address
                }}<small v-if="c.name">{{ c.address }}</small>
              </button>
            </div>
            <h3><span class="st">2</span>Send to</h3>
            <div class="targets">
              <template v-for="[k, icon, name, desc] in targets">
                <button
                  type="button"
                  v-if="
                    (k !== 'pool' || draft.pools.length) &&
                    (k !== 'exit' || exits.length)
                  "
                  :aria-pressed="kind(ruleEdit.rule.to) === k"
                  @click="sendTo(k)"
                >
                  <b><component :is="icon" />{{ name }}</b
                  ><small>{{ desc }}</small>
                </button>
              </template>
            </div>
            <template v-if="kind(ruleEdit.rule.to) === 'pool'">
              <div class="picklist">
                <button
                  type="button"
                  v-for="p in draft.pools"
                  :aria-pressed="ruleEdit.rule.to.pool === p.name"
                  @click="ruleEdit.rule.to = { pool: p.name }"
                >
                  <Layers />{{ p.name }}
                  <small
                    >{{ p.order.length }}
                    {{ p.order.length === 1 ? "exit" : "exits" }}</small
                  >
                </button>
              </div>
              <label class="lbl"
                >Countries <small>Optional</small
                ><Chips
                  v-model="ruleEdit.rule.countries"
                  lower
                  label="Countries"
                  placeholder="Any country, or two-letter codes such as nl or de"
              /></label>
            </template>
            <div class="picklist" v-if="kind(ruleEdit.rule.to) === 'exit'">
              <button
                type="button"
                v-for="e in exits"
                :aria-pressed="ruleEdit.rule.to.exit === e.id"
                @click="ruleEdit.rule.to = { exit: e.id }"
              >
                <b :class="'flag ' + e.cc" :data-cc="e.cc" /><code>{{
                  e.id
                }}</code
                ><small>{{ e.city }}</small>
              </button>
            </div>
            <template v-if="['pool', 'exit'].includes(kind(ruleEdit.rule.to))">
              <h3>
                <span class="st">3</span>When
                {{ routeName(ruleEdit.rule.to) }} is unavailable
              </h3>
              <div class="radios">
                <label :class="{ on: !ruleEdit.rule.fallback }"
                  ><input
                    type="radio"
                    :value="false"
                    v-model="ruleEdit.rule.fallback"
                  /><span
                    ><b>Refuse the connection</b
                    ><small
                      >Nothing leaves through another exit. Safest for
                      privacy.</small
                    ></span
                  ></label
                >
                <label :class="{ on: ruleEdit.rule.fallback }"
                  ><input
                    type="radio"
                    :value="true"
                    v-model="ruleEdit.rule.fallback"
                  /><span
                    ><b>Use the default route</b
                    ><small
                      >Fall through while {{ routeName(ruleEdit.rule.to) }} has
                      no ready exit.</small
                    ></span
                  ></label
                >
              </div>
            </template>
            <div class="edfoot">
              <label
                >Name<input
                  v-model="ruleEdit.rule.name"
                  required
                  maxlength="64"
                  placeholder="Onion services"
              /></label>
              <label
                >Position<select v-model.number="ruleEdit.position">
                  <option
                    v-for="n in draft.rules.length + (ruleEdit.at < 0 ? 1 : 0)"
                    :value="n - 1"
                  >
                    {{ n }}
                  </option>
                </select></label
              >
              <button
                type="button"
                class="plain toggle"
                role="switch"
                aria-label="Rule on"
                :aria-checked="!ruleEdit.rule.off"
                @click="ruleEdit.rule.off = !ruleEdit.rule.off"
              >
                <i />
              </button>
              <span>{{ ruleEdit.rule.off ? "Off" : "On" }}</span>
              <button
                v-if="ruleEdit.at >= 0"
                type="button"
                class="plain remove-exit right"
                @click="deleteRule"
              >
                <Trash2 />Delete rule
              </button>
              <button
                type="button"
                :class="{ right: ruleEdit.at < 0 }"
                @click="ruleEdit = null"
              >
                Cancel
              </button>
              <button class="primary">Done</button>
            </div>
          </form>
          <div class="rules-split" v-else>
            <div>
              <section class="panel rules">
                <div class="heading">
                  <h2>Rules</h2>
                  <span class="sub"
                    >First match wins · {{ draft.rules.length }}
                    {{ draft.rules.length === 1 ? "rule" : "rules" }}</span
                  ><button class="plain link right" @click="editRule(-1)">
                    <Plus />Add rule
                  </button>
                </div>
                <div class="rule head">
                  <span>#</span><span>Match</span><span /><span>Send to</span
                  ><span>When unavailable</span><span class="hits">Hits</span
                  ><span />
                </div>
                <div
                  class="rule"
                  v-for="(r, i) in draft.rules"
                  :class="{ off: r.off }"
                >
                  <span class="n">{{ i + 1 }}</span>
                  <span class="m"
                    ><b>{{ r.name }}<small v-if="r.off"> · Off</small></b
                    ><span class="pats"
                      ><code v-for="h in r.hosts">{{ h }}</code
                      ><template v-if="r.ports.length"
                        ><span class="k">port</span
                        ><code v-for="h in r.ports">{{ h }}</code></template
                      ><template v-if="r.clients.length"
                        ><span class="k">client</span
                        ><code
                          v-for="h in r.clients"
                          :title="h"
                          :class="{ named: clientNames[h] }"
                          >{{ clientNames[h] || h }}</code
                        ></template
                      ><span
                        class="k"
                        v-if="
                          !r.hosts.length &&
                          !r.ports.length &&
                          !r.clients.length
                        "
                        >Any destination</span
                      ></span
                    ></span
                  >
                  <ArrowRight class="arrowto" />
                  <span class="to"
                    ><span class="pchip" :class="kind(r.to)"
                      ><component :is="icons[kind(r.to)]" />{{
                        routeName(r.to)
                      }}</span
                    ><small v-if="r.countries.length">{{
                      r.countries.join(", ").toUpperCase()
                    }}</small></span
                  >
                  <span class="fb">{{
                    ["pool", "exit"].includes(kind(r.to))
                      ? r.fallback
                        ? "If down: default route"
                        : "If down: refuse"
                      : "—"
                  }}</span>
                  <span class="hits">{{ hits(r) }}</span>
                  <span class="acts">
                    <button
                      class="plain"
                      :disabled="!i"
                      :aria-label="'Move ' + r.name + ' up'"
                      @click="moveRule(i, i - 1)"
                    >
                      <ArrowUp /></button
                    ><button
                      class="plain"
                      :disabled="i === draft.rules.length - 1"
                      :aria-label="'Move ' + r.name + ' down'"
                      @click="moveRule(i, i + 1)"
                    >
                      <ArrowDown /></button
                    ><button
                      class="plain"
                      :aria-label="'Edit ' + r.name"
                      @click="editRule(i)"
                    >
                      <Pencil />
                    </button>
                  </span>
                </div>
                <div class="rule def">
                  <span class="n"><CornerDownRight /></span>
                  <span class="m"
                    ><b>Everything else</b><small>Default route</small></span
                  >
                  <ArrowRight class="arrowto" />
                  <span class="to">
                    <select
                      v-if="draft.pools.length"
                      aria-label="Default route"
                      :value="
                        draft.pools.findIndex(
                          (p) => p.name === draft.route.pool,
                        )
                      "
                      @change="
                        draft.route =
                          $event.target.value < 0
                            ? 'block'
                            : { pool: draft.pools[$event.target.value].name }
                      "
                    >
                      <option v-for="(p, k) in draft.pools" :value="k">
                        {{ p.name }}
                      </option>
                      <option :value="-1">Block</option>
                    </select>
                    <template v-else
                      ><span class="pchip pool"><Layers />All exits</span
                      ><small>{{ strategy(draft) }}</small></template
                    >
                  </span>
                  <span class="fb">{{
                    draft.pools.length && draft.route !== "block"
                      ? "If down: refuse"
                      : "—"
                  }}</span>
                  <span class="hits">{{
                    decimal(snapshot.hits.at(-1) ?? 0)
                  }}</span>
                  <span />
                </div>
              </section>
              <div class="callout" v-if="!draft.pools.length">
                <Layers />
                <div>
                  <b>Group exits into pools</b
                  ><small
                    >With no pools, rules send traffic to single exits and
                    everything else rotates across all exits. Pools let a rule
                    rotate inside a group, such as Tor, I2P or one provider,
                    each with its own strategy.</small
                  >
                </div>
                <button @click="newPool"><Plus /> Create a pool</button>
              </div>
            </div>
            <form class="panel padded tester" @submit.prevent="testRoute">
              <h2>Test a destination</h2>
              <p>
                See which rule of this draft a new connection would match.
                Nothing is sent.
              </p>
              <label
                >Destination<input
                  v-model="tester.host"
                  required
                  spellcheck="false"
                  placeholder="example.onion or 203.0.113.5"
              /></label>
              <div class="inputs">
                <label
                  >Port<input
                    type="number"
                    min="1"
                    max="65535"
                    required
                    v-model.number="tester.port"
                /></label>
                <label
                  >Client IP <small>Optional</small
                  ><input v-model="tester.client" placeholder="Any"
                /></label>
              </div>
              <button class="primary">Test</button>
              <div class="verdict" v-if="tester.result">
                <span v-if="tester.result.error" class="no"
                  ><AlertTriangle />{{ tester.result.error }}</span
                >
                <template v-else-if="tester.result.rule === null">
                  <b><CornerDownRight />No rule matches · default route</b>
                  <span
                    class="pchip"
                    :class="draft.pools.length ? kind(draft.route) : 'pool'"
                    ><Ban v-if="draft.route === 'block'" /><Layers v-else />{{
                      draft.pools.length ? routeName(draft.route) : "All exits"
                    }}</span
                  >
                </template>
                <template v-else>
                  <b
                    ><CheckCircle2 />Rule {{ tester.result.rule + 1 }} ·
                    {{ draft.rules[tester.result.rule]?.name }}</b
                  >
                  <span
                    class="pchip"
                    v-if="draft.rules[tester.result.rule]"
                    :class="kind(draft.rules[tester.result.rule].to)"
                    ><component
                      :is="icons[kind(draft.rules[tester.result.rule].to)]"
                    />{{ routeName(draft.rules[tester.result.rule].to) }}</span
                  >
                </template>
              </div>
              <div class="hint">
                <Info />Name rules only see names the client sends. A client
                that resolves names itself sends IP addresses, which only IP and
                CIDR patterns match.
              </div>
            </form>
          </div>
        </template>
        <div
          class="hint"
          v-if="config === 'Health & limits' && draft.pools.length"
        >
          <Info />Each pool has its own tunnel health checks under Pools.
        </div>
        <div class="config" v-if="config === 'Health & limits'">
          <section
            class="panel padded"
            v-for="set in [
              ['interval', 'timeout', 'passes', 'failures', 'slow'],
              ['total', 'limit', 'budget', 'idle'],
            ].slice(draft.pools.length ? 1 : 0)"
          >
            <h2>
              {{ set.length === 4 ? "Connection limits" : "Tunnel health" }}
            </h2>
            <p>
              {{
                set.length === 4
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
                set.length === 4
                  ? "When an exit reaches capacity, new connections use a ready spare."
                  : "Consecutive failed checks remove a ready exit. A stopped worker is removed at once. A failed check below the limit, or a probe slower than the degraded limit (0 is off), marks an exit degraded."
              }}
            </div>
          </section>
          <section class="panel padded">
            <h2>Exit changes <span class="experimental">Experimental</span></h2>
            <p>What new connections do while an exit's profile changes.</p>
            <div class="opt">
              <button
                class="plain toggle"
                role="switch"
                aria-label="Seamless exit changes"
                :aria-checked="draft.handover"
                @click="draft.handover = !draft.handover"
              >
                <i />
              </button>
              <div>
                <b>Seamless exit changes</b
                ><small
                  >When an exit moves to another server or key, run the old and
                  new tunnels side by side. The old tunnel keeps its open
                  connections and takes new ones until the new tunnel passes its
                  checks, then drains. When off, new connections to that exit
                  fail until the old tunnel has stopped. A change that keeps
                  both the key and the server still switches the old way.</small
                >
              </div>
            </div>
          </section>
        </div>
        <section class="panel padded" v-if="config === 'Review'">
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
            @click="config === 'Review' ? save() : review()"
          >
            {{
              config === "Review"
                ? "Apply revision " + (rev + 1)
                : "Review changes"
            }}
            <ArrowRight />
          </button>
        </div>
      </template>
      <template v-if="page === 'Clients'">
        <section class="panel clients" v-if="clients.length">
          <div class="heading">
            <h2>Clients</h2>
            <span class="sub"
              >{{ activeClients.length }} active ·
              {{ clients.length }} known</span
            >
          </div>
          <div class="client head">
            <span>Client</span><span>Status</span
            ><span class="count">Connections</span
            ><span class="count">Traffic</span><span>Last routed by</span
            ><span>Named in rules</span><span />
          </div>
          <div
            class="client"
            v-for="c in clients"
            :key="c.address"
            :class="{ idle: !c.sessions }"
          >
            <form
              v-if="labelling?.address === c.address"
              class="who labelform"
              @submit.prevent="saveLabel"
            >
              <input
                v-model="labelling.name"
                v-focus
                maxlength="32"
                aria-label="Client label"
                placeholder="Label, such as laptop"
                @keydown.esc="labelling = null"
              /><button class="primary">Save</button
              ><button type="button" @click="labelling = null">Cancel</button>
            </form>
            <span class="who" v-else
              ><b v-if="c.name">{{ c.name }}</b
              ><small v-else>No label</small><code>{{ c.address }}</code></span
            >
            <span class="state"
              ><span class="badge" :class="c.sessions ? 'Ready' : 'Cold'"
                ><i />{{
                  c.sessions ? "Active" : c.last ? "Idle" : "Not seen"
                }}</span
              ><small>{{
                c.sessions
                  ? c.sessions + " open"
                  : c.last
                    ? ago(c.last)
                    : "Since the gateway started"
              }}</small></span
            >
            <span class="count"
              >{{ decimal(c.connections)
              }}<small v-if="c.blocked"
                >{{ decimal(c.blocked) }} blocked</small
              ></span
            >
            <span class="count">{{ size(c.bytes) }}</span>
            <span class="route">{{
              c.connections ? c.route || "Default route" : "—"
            }}</span>
            <span class="pats"
              ><code class="named" v-for="r in clientRules(c)">{{
                r.name
              }}</code
              ><small v-if="!clientRules(c).length">None</small></span
            >
            <span class="acts">
              <button
                class="plain"
                :aria-label="'Label ' + c.address"
                @click="editLabel(c)"
              >
                <Pencil /></button
              ><button
                class="plain link"
                :aria-label="'Add a rule for ' + c.address"
                @click="ruleFor(c)"
              >
                <Plus />Rule
              </button>
            </span>
          </div>
        </section>
        <section class="panel empty-pool" v-else>
          <Users />
          <h2>No clients yet</h2>
          <p>
            Each address that connects through
            <code>{{ snapshot.endpoint || snapshot.listen }}</code> appears
            here.
          </p>
        </section>
        <div class="hint">
          <Info />Counts start again when the gateway restarts, and labels are
          kept. Clients behind NAT or a container bridge share one address.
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
