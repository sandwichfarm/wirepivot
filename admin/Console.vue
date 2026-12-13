<script setup>
import { ref, computed, onUnmounted } from "vue";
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
  Timer,
  GitFork,
  RotateCcw,
  Lock,
  Info,
  Copy,
  LogOut,
} from "lucide-vue-next";
const page = ref("Overview");
const tabs = [
  ["Overview", LayoutDashboard],
  ["Exits", Network],
  ["Configuration", SlidersHorizontal],
  ["Activity", ScrollText],
];
const policies = [
  ["Round robin", ArrowLeftRight, "Cycle through ready exits in order."],
  ["Failover", GitFork, "Prefer the first ready exit in the list."],
  ["Random", Shuffle, "Avoid the last exit when possible."],
  ["Random time", Timer, "Share an exit for a random time window."],
];
const modes = ["round_robin", "failover", "random", "random_time"];
const fields = {
  min: "Minimum duration",
  max: "Maximum duration",
  interval: "Probe interval",
  timeout: "Probe timeout",
  passes: "Passes to recover",
  failures: "Failures to remove",
  hold: "Failback delay",
  total: "Total connections",
  limit: "Connections per exit",
  budget: "Connect budget",
  idle: "Idle timeout",
};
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
    ({ worker, state, health, web_socks, has_credentials }) => ({
      has_credentials,
      web_socks,
      ...worker,
      health,
      state,
      cc: worker.country.toLowerCase(),
    }),
  ),
);
const focus = computed(() => exits.value[selected.value]);
const ready = computed(() => exits.value.filter((e) => e.state === "Ready"));
const total = computed(() => exits.value.reduce((n, e) => n + e.count, 0));
const status = computed(() =>
  !ready.value.length
    ? "Offline"
    : ready.value.length < exits.value.length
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
    policy: modes.indexOf(p.policy),
    order: p.order.map((id) => list.findIndex((e) => e.id === id)),
    enabled: list.map((e) => !p.disabled.includes(e.id)),
  };
}
function pack() {
  const { policy, order, enabled, ...tuning } = draft.value;
  return {
    revision: rev.value,
    policy: modes[policy],
    tuning,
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
function signOut() {
  endpointDraft.value = null;
  editor.value = null;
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
      "Check the exit ID, SOCKS address and credentials or profile. IDs, addresses and WireGuard keys must be unique.",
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
      (e, i) => d.enabled[i] && e.health === "Ready" && e.state !== "Draining",
    )
  )
    return "Keep at least one ready exit enabled.";
  if (
    Object.keys(fields).some(
      (k) => !Number.isInteger(d[k]) || d[k] < (k === "hold" ? 0 : 1),
    )
  )
    return "Enter a positive whole number in each field.";
  if (d.policy === 3 && d.min > d.max)
    return "The minimum duration exceeds the maximum.";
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
    out.push(["Policy", policies[l.policy][0], policies[d.policy][0]]);
  for (const key in fields)
    if (l[key] !== d[key]) out.push([fields[key], l[key], d[key]]);
  const order = (s) =>
    s.order
      .map((i) => exits.value[i].id + (s.enabled[i] ? "" : " (off)"))
      .join(" → ");
  if (order(l) !== order(d)) out.push(["Exit order", order(l), order(d)]);
  return out;
});
function move(i, dir) {
  const a = draft.value.order;
  [a[i], a[i + dir]] = [a[i + dir], a[i]];
}
function choosePolicy(i) {
  if (draft.value.policy === 3 && i !== 3) {
    draft.value.min = live.value.min;
    draft.value.max = live.value.max;
  }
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
    <main class="wrap">
      <div class="alert error" v-if="error" role="alert">{{ error }}</div>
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
        <button
          class="primary"
          :disabled="checking || changes.length > 0"
          @click="editExit('add')"
        >
          <Plus /> Add exit
        </button>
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
              ? exits.length -
                ready.length +
                " of " +
                exits.length +
                " exits unavailable"
              : "No healthy exits"
          }}</b>
          <p>
            {{
              ready.length
                ? "New connections use the remaining ready exits."
                : "New connections are refused. Direct fallback is disabled. Probes continue automatically."
            }}
          </p>
        </div>
        <button
          class="plain right"
          @click="inspect(exits.findIndex((e) => state(e) !== 'Ready'))"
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
                >{{ ready.length }} <small>/ {{ exits.length }}</small></strong
              >
            </div>
            <div>
              <span>Throughput</span
              ><strong
                >{{ snapshot.mbps.toFixed(1) }} <small>Mbps</small></strong
              >
            </div>
            <div>
              <span
                >Rotation policy
                {{
                  live.policy === 3
                    ? "· " + (snapshot.remaining ?? 0) + "s left"
                    : ""
                }}</span
              ><button class="plain policyLink" @click="configure">
                {{ policies[live.policy][0] }} <ChevronRight />
              </button>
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
          <button class="row plain" v-for="(e, i) in exits" @click="inspect(i)">
            <span class="identity"
              ><b :class="'flag ' + e.cc" /><span
                ><code>{{ e.id }}</code
                ><small>{{ e.city }}</small></span
              ></span
            >
            <span class="badge" :class="state(e)"><i />{{ state(e) }}</span>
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
              <b :class="'flag ' + e.cc" /><span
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
                <b :class="'flag big ' + focus.cc" />
                <h2>{{ focus.city || focus.id }}</h2>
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
              <div class="flex">
                <button
                  class="primary"
                  :disabled="
                    checking || ['Disabled', 'Draining'].includes(state(focus))
                  "
                  @click="probe([focus])"
                >
                  <RefreshCw :class="{ spin: checking }" />{{
                    checking ? "Checking…" : "Check now"
                  }}
                </button>
                <button
                  :disabled="
                    !['Draining', 'Ready'].includes(state(focus)) ||
                    (state(focus) === 'Ready' && ready.length === 1)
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
            v-for="s in ['Rotation', 'Health & limits', 'Review']"
            :aria-pressed="section === s"
            @click="switchSection(s)"
          >
            {{ s
            }}<span v-if="s === 'Review' && changes.length" class="num">{{
              changes.length
            }}</span>
          </button>
        </div>
        <div class="config" v-if="section === 'Rotation'">
          <section class="panel padded">
            <h2>Rotation policy</h2>
            <p>How should the gateway choose an exit?</p>
            <div class="choices">
              <button
                v-for="([name, icon, desc], i) in policies"
                :aria-pressed="draft.policy === i"
                @click="choosePolicy(i)"
              >
                <component :is="icon" /><span
                  ><b>{{ name }}</b
                  ><small>{{ desc }}</small></span
                ><i class="right radio" />
              </button>
            </div>
            <template v-if="draft.policy === 3"
              ><h3>Rotation window</h3>
              <div class="inputs">
                <label v-for="k in ['min', 'max']"
                  >{{ fields[k]
                  }}<span
                    ><input
                      type="number"
                      min="1"
                      v-model.number="draft[k]"
                    />s</span
                  ></label
                >
              </div></template
            >
          </section>
          <section class="panel padded">
            <h2>Exit order</h2>
            <p>
              {{
                draft.policy < 2
                  ? "Higher exits are selected first."
                  : "Random selection ignores priority. Toggle exits to change the pool."
              }}
            </p>
            <div v-for="(i, j) in draft.order" class="order">
              <code>{{ j + 1 }}</code><b
                :class="'flag ' + exits[i].cc"
              /><code>{{ exits[i].id }}</code>
              <button
                :disabled="!j"
                class="plain right"
                :aria-label="'Move ' + exits[i].id + ' up'"
                @click="move(j, -1)"
              >
                <ArrowUp />
              </button>
              <button
                :disabled="j === draft.order.length - 1"
                class="plain"
                :aria-label="'Move ' + exits[i].id + ' down'"
                @click="move(j, 1)"
              >
                <ArrowDown />
              </button>
              <button
                class="plain toggle"
                role="switch"
                :aria-label="'Enable ' + exits[i].id"
                :aria-checked="draft.enabled[i]"
                @click="draft.enabled[i] = !draft.enabled[i]"
              >
                <i />
              </button>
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
              ['interval', 'timeout', 'passes', 'failures', 'hold'],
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
                  ><input type="number" min="1" v-model.number="draft[k]" />{{
                    ["passes", "failures", "total", "limit"].includes(k)
                      ? ""
                      : "s"
                  }}</span
                ></label
              >
            </div>
            <div class="hint">
              <Info />{{
                i
                  ? "When an exit reaches capacity, new connections use a ready spare."
                  : "Consecutive failed checks remove a ready exit. A stopped worker is removed at once. Failback delay applies to priority routing."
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
  </template>
</template>
