<script>
// Browse Mullvad's WireGuard relays and add a selection as exits. The account
// number lives only in this component, so closing the dialog forgets it. A
// plain setup() keeps the props visible to Vue when tests instrument this script.
import { ref, reactive, computed, onMounted } from "vue";
import Suggest from "./Suggest.vue";
import {
  accountDigits,
  defaults,
  filterRelays,
  facets,
  sortRelays,
  selectRange,
  onePerCity,
  picks,
  devices,
  paidUntil,
  ownKey,
  readKey,
} from "./mullvad.js";
import {
  X,
  Lock,
  Eye,
  EyeOff,
  Search,
  Info,
  RotateCcw,
  ArrowUp,
  ArrowDown,
  KeyRound,
  CheckCircle2,
  AlertTriangle,
  FileUp,
} from "lucide-vue-next";

const common = {
  400: "Enter the 16-digit account number.",
  401: "Invalid token.",
  404: "Mullvad browsing is turned off on this gateway.",
  409: "Exits changed elsewhere. Close this dialog and try again.",
  412: "Mullvad does not recognise that account number.",
  422: "The gateway refused these exits. An exit ID may already be taken.",
  429: "Too many requests. Wait a minute and try again.",
  502: "Mullvad could not be reached. Check the gateway's internet access.",
  507: "This account has no free device slot. Remove a device at mullvad.net, or use a key you already have.",
};
const keyed = {
  400: "The gateway refused this key. Check the private key and address.",
};
export default {
  components: {
    Suggest,
    X,
    Lock,
    Eye,
    EyeOff,
    Search,
    Info,
    RotateCcw,
    ArrowUp,
    ArrowDown,
    KeyRound,
    CheckCircle2,
    AlertTriangle,
    FileUp,
  },
  props: {
    token: { type: String, required: true },
    revision: { type: Number, required: true },
    exits: { type: Array, required: true },
    room: { type: Number, required: true },
  },
  emits: ["close", "imported"],
  setup(props, { emit }) {
    const relays = ref(null),
      error = ref(""),
      busy = ref(false);
    const f = reactive(defaults());
    const sort = reactive({ key: "location", desc: false });
    const selected = ref(new Set());
    const anchor = ref(""),
      cursor = ref(0);
    const groups = devices(props.exits);
    const mode = ref(groups.length ? "reuse" : "new"),
      from = ref(groups.length ? groups[0].id : "");
    // In memory only: never in storage, the URL or a submitted form.
    const account = ref(""),
      reveal = ref(false),
      info = ref(null);
    // A key from a device the account already has. Also in memory only.
    const privateKey = ref(""),
      address = ref(""),
      showKey = ref(false),
      keyFile = ref(null),
      keyNote = ref("");

    async function call(path, body) {
      const r = await fetch("/api/mullvad/" + path, {
        method: body ? "POST" : "GET",
        headers: {
          Authorization: "Bearer " + props.token,
          "Content-Type": "application/json",
        },
        body: body && JSON.stringify(body),
      });
      if (r.ok) return r.json();
      const messages = mode.value === "key" ? { ...common, ...keyed } : common;
      throw Error(messages[r.status] || "Request failed. Check the gateway.");
    }
    async function run(task) {
      error.value = "";
      busy.value = true;
      try {
        await task();
      } catch (e) {
        error.value = e.message;
      } finally {
        busy.value = false;
      }
    }
    const load = () =>
      run(async () => {
        relays.value = await call("relays");
      });
    onMounted(load);

    const added = computed(() => new Set(props.exits.map((e) => e.id)));
    const available = (r) => r.active && !added.value.has(r.hostname);
    const options = computed(() => facets(relays.value));
    const countryOptions = computed(() =>
      options.value.countries.map((c) => ({
        value: c.code,
        label: c.name,
        hint: c.count + "",
        cc: c.code,
      })),
    );
    const cityOptions = computed(() =>
      options.value.cities
        .filter((c) => !f.country || c.cc === f.country)
        .map((c) => ({ value: c.name, label: c.name, hint: c.count + "" })),
    );
    const shown = computed(() =>
      sortRelays(
        filterRelays(relays.value || [], f, added.value, selected.value),
        sort.key,
        sort.desc,
      ),
    );
    const choosable = computed(() =>
      shown.value.filter(available).map((r) => r.hostname),
    );
    const picked = computed(() =>
      choosable.value.filter((h) => selected.value.has(h)),
    );
    const hidden = computed(() => selected.value.size - picked.value.length);
    const all = computed(
      () =>
        choosable.value.length > 0 &&
        picked.value.length === choosable.value.length,
    );
    const filtered = computed(() =>
      Object.entries(defaults()).some(([k, v]) => f[k] !== v),
    );

    function setSelection(next) {
      selected.value = next;
    }
    function selectShown(on) {
      setSelection(
        selectRange(
          selected.value,
          choosable.value,
          choosable.value[0],
          choosable.value.at(-1),
          on,
        ),
      );
    }
    function toggle(r, shift) {
      if (!available(r)) return;
      const on = !selected.value.has(r.hostname);
      const start = shift ? anchor.value : r.hostname;
      setSelection(
        selectRange(selected.value, choosable.value, start, r.hostname, on),
      );
      anchor.value = r.hostname;
    }
    function click(r, i, event) {
      cursor.value = i;
      toggle(r, event.shiftKey);
    }
    // Arrows move, Space toggles, Shift extends, Ctrl/Cmd+A takes every row shown.
    function key(event) {
      const rows = shown.value;
      const k = event.key;
      const step = k === "ArrowDown" ? 1 : k === "ArrowUp" ? -1 : 0;
      if (!rows.length) return;
      if ((event.ctrlKey || event.metaKey) && k === "a") selectShown(true);
      else if (step || k === " ") {
        const at = Math.max(0, Math.min(rows.length - 1, cursor.value + step));
        const r = rows[at];
        cursor.value = at;
        if (k === " ") toggle(r, event.shiftKey);
        else if (event.shiftKey && !selected.value.has(r.hostname))
          toggle(r, true);
        document.getElementById("relay-" + at).scrollIntoView({
          block: "nearest",
        });
      } else return;
      event.preventDefault();
    }
    function sortBy(k) {
      sort.desc = sort.key === k && !sort.desc;
      sort.key = k;
    }
    function reset() {
      Object.assign(f, defaults());
    }
    function chooseCountry(code) {
      f.country = code;
      f.city = "";
    }

    const digits = computed(() => accountDigits(account.value));
    const full = computed(
      () => info.value && info.value.devices.length >= info.value.max_devices,
    );
    const check = () =>
      run(async () => {
        info.value = null;
        info.value = await call("account", { account: digits.value });
      });
    function typed() {
      info.value = null;
    }
    // A full account still has its devices. Point at a key that needs no slot.
    const alternative = computed(() => (groups.length ? "reuse" : "key"));
    async function loadKey(event) {
      const file = event.target.files[0];
      event.target.value = "";
      if (!file) return;
      const found = readKey(await file.text());
      mode.value = "key";
      privateKey.value = found.key;
      address.value = found.address;
      keyNote.value =
        found.key && found.address
          ? ""
          : "That file has no PrivateKey and Address. Use a WireGuard config from mullvad.net.";
    }
    const keyReady = computed(() => ownKey(privateKey.value, address.value));
    const blocked = computed(
      () =>
        busy.value ||
        !picked.value.length ||
        picked.value.length > props.room ||
        (mode.value === "new" && (!digits.value || full.value)) ||
        (mode.value === "key" && !keyReady.value),
    );
    const add = () =>
      run(async () => {
        const body = {
          revision: props.revision,
          exits: picks(relays.value, new Set(picked.value)),
        };
        if (mode.value === "reuse") body.from = from.value;
        else if (mode.value === "key") {
          body.key = privateKey.value.trim();
          body.address = address.value;
        } else body.account = digits.value;
        const result = await call("import", body);
        account.value = "";
        privateKey.value = "";
        emit("imported", {
          count: body.exits.length,
          first: body.exits[0].id,
          device: result.device,
        });
      });
    return {
      relays,
      error,
      busy,
      f,
      sort,
      selected,
      cursor,
      groups,
      mode,
      from,
      account,
      reveal,
      info,
      load,
      added,
      available,
      countryOptions,
      cityOptions,
      providers: computed(() => options.value.providers),
      shown,
      choosable,
      picked,
      hidden,
      all,
      filtered,
      selectShown,
      setSelection,
      click,
      key,
      sortBy,
      reset,
      chooseCountry,
      digits,
      full,
      check,
      typed,
      alternative,
      privateKey,
      address,
      showKey,
      keyFile,
      keyNote,
      loadKey,
      keyReady,
      blocked,
      add,
      paidUntil,
      onePerCity: () =>
        setSelection(
          new Set([
            ...selected.value,
            ...onePerCity(shown.value.filter(available)),
          ]),
        ),
      invert: () =>
        setSelection(
          new Set([
            ...[...selected.value].filter((h) => !choosable.value.includes(h)),
            ...choosable.value.filter((h) => !selected.value.has(h)),
          ]),
        ),
    };
  },
};
</script>

<template>
  <div class="modal-back">
    <section
      class="panel modal mullvad"
      role="dialog"
      aria-modal="true"
      aria-labelledby="mullvad-title"
    >
      <div class="heading">
        <h2 id="mullvad-title">Add Mullvad exits</h2>
        <button
          type="button"
          class="plain right"
          aria-label="Close"
          @click="$emit('close')"
        >
          <X />
        </button>
      </div>
      <p>
        Browse Mullvad's WireGuard relays, select the ones you want, and add
        them as exits in one step. Browsing needs no account.
      </p>

      <fieldset class="device">
        <legend><KeyRound /> WireGuard key</legend>
        <div v-if="groups.length" class="choice">
          <label
            ><input type="radio" value="reuse" v-model="mode" /><span
              ><b>Reuse the key of an existing Mullvad exit</b
              ><small>No account number and no new device.</small></span
            ></label
          >
          <select
            v-model="from"
            aria-label="Exit whose key to reuse"
            @focus="mode = 'reuse'"
          >
            <option v-for="g in groups" :key="g.id" :value="g.id">
              {{ g.label }}
            </option>
          </select>
        </div>
        <div class="choice">
          <label
            ><input type="radio" value="key" v-model="mode" /><span
              ><b>Use a key you already have</b
              ><small
                >A device on your account. Paste its private key and address, or
                load a WireGuard config from mullvad.net.</small
              ></span
            ></label
          >
          <span class="own">
            <span class="account">
              <input
                v-model="privateKey"
                class="secret"
                :class="{ shown: showKey }"
                type="text"
                autocomplete="off"
                autocapitalize="off"
                spellcheck="false"
                data-1p-ignore
                data-lpignore="true"
                data-bwignore
                data-form-type="other"
                maxlength="64"
                placeholder="Private key"
                aria-label="WireGuard private key"
                @focus="mode = 'key'"
                @input="keyNote = ''"
              />
              <button
                type="button"
                class="plain"
                :aria-label="showKey ? 'Hide private key' : 'Show private key'"
                @click="showKey = !showKey"
              >
                <EyeOff v-if="showKey" /><Eye v-else />
              </button>
              <button type="button" @click="keyFile.click()">
                <FileUp /> Load config
              </button>
              <input
                ref="keyFile"
                type="file"
                accept=".conf,text/plain"
                hidden
                aria-label="WireGuard config file"
                @change="loadKey"
              />
            </span>
            <span class="account">
              <input
                v-model="address"
                type="text"
                autocomplete="off"
                spellcheck="false"
                maxlength="120"
                placeholder="Address, e.g. 10.64.12.34/32,fc00:…/128"
                aria-label="Tunnel address"
                @focus="mode = 'key'"
                @input="keyNote = ''"
              />
            </span>
            <small v-if="keyNote" class="problem" role="alert">{{
              keyNote
            }}</small>
          </span>
        </div>
        <div class="choice">
          <label
            ><input type="radio" value="new" v-model="mode" /><span
              ><b>Register a new device</b
              ><small>Uses one of the account's device slots.</small></span
            ></label
          >
          <span class="account">
            <input
              v-model="account"
              class="secret"
              :class="{ shown: reveal }"
              type="text"
              inputmode="numeric"
              autocomplete="off"
              autocapitalize="off"
              spellcheck="false"
              data-1p-ignore
              data-lpignore="true"
              data-bwignore
              data-form-type="other"
              maxlength="24"
              placeholder="Mullvad account number"
              aria-label="Mullvad account number"
              @focus="mode = 'new'"
              @input="typed"
              @keydown.enter="digits && check()"
            />
            <button
              type="button"
              class="plain"
              :aria-label="
                reveal ? 'Hide account number' : 'Show account number'
              "
              @click="reveal = !reveal"
            >
              <EyeOff v-if="reveal" /><Eye v-else />
            </button>
            <button type="button" :disabled="!digits || busy" @click="check">
              Check
            </button>
          </span>
        </div>
        <p
          v-if="mode === 'new' && info"
          class="account-info"
          :class="{ problem: full }"
        >
          <AlertTriangle v-if="full" /><CheckCircle2 v-else /><span
            >{{ paidUntil(info.expiry) }} · {{ info.devices.length }} of
            {{ info.max_devices }} devices used<template v-if="full"
              >. Remove one at mullvad.net, or
              <button
                type="button"
                class="plain link"
                @click="mode = alternative"
              >
                {{
                  alternative === "reuse"
                    ? "reuse an exit's key"
                    : "use a key you already have"
                }}</button>.</template
            ></span
          >
        </p>
        <p v-if="mode === 'key'" class="privacy">
          <Lock />The key goes to the gateway once and is saved in each new
          exit's profile, like an imported profile. It is never sent back to the
          browser. The exits only connect if the key belongs to a device on your
          account.
        </p>
        <p v-else class="privacy">
          <Lock />The account number stays in this dialog's memory and is
          forgotten when it closes. The gateway passes it to Mullvad and never
          saves or logs it.
        </p>
      </fieldset>

      <div class="alert error" role="alert" v-if="error">
        {{ error }}
        <button v-if="!relays" type="button" class="link" @click="load">
          Try again
        </button>
      </div>
      <p v-if="!relays && !error" class="loading">
        Loading Mullvad's relay list…
      </p>

      <template v-if="relays">
        <div class="filters">
          <label class="search"
            ><Search /><input
              v-model="f.query"
              placeholder="Search relays, cities, providers"
              aria-label="Search relays"
          /></label>
          <Suggest
            :model-value="f.country"
            :options="countryOptions"
            placeholder="Any country"
            label="Country"
            @update:model-value="chooseCountry"
          />
          <Suggest
            v-model="f.city"
            :options="cityOptions"
            placeholder="Any city"
            label="City"
          />
          <select v-model="f.provider" aria-label="Provider">
            <option value="">Any provider</option>
            <option v-for="p in providers" :key="p.name" :value="p.name">
              {{ p.name }} ({{ p.count }})
            </option>
          </select>
          <div class="segmented" role="group" aria-label="Ownership">
            <button
              v-for="[v, label] in [
                ['all', 'All'],
                ['owned', 'Mullvad-owned'],
                ['rented', 'Rented'],
              ]"
              :key="v"
              type="button"
              :aria-pressed="f.ownership === v"
              @click="f.ownership = v"
            >
              {{ label }}
            </button>
          </div>
          <label class="check"
            ><input type="checkbox" v-model="f.daita" />DAITA</label
          >
          <label class="check"
            ><input type="checkbox" v-model="f.fast" />10 Gbps+</label
          >
          <label class="check"
            ><input type="checkbox" v-model="f.online" />Online only</label
          >
          <label class="check"
            ><input type="checkbox" v-model="f.hideAdded" />Hide added</label
          >
          <button
            v-if="filtered"
            type="button"
            class="link reset"
            @click="reset"
          >
            <RotateCcw /> Reset filters
          </button>
        </div>

        <div class="selection">
          <span
            >Showing <b>{{ shown.length }}</b> of {{ relays.length }} ·
            <b>{{ picked.length }}</b> selected<template v-if="hidden">
              ({{ hidden }} more hidden by filters)</template
            ></span
          >
          <button
            type="button"
            :disabled="!choosable.length"
            @click="selectShown(true)"
          >
            Select all shown
          </button>
          <button
            type="button"
            :disabled="!choosable.length"
            @click="onePerCity"
          >
            One per city
          </button>
          <button type="button" :disabled="!choosable.length" @click="invert">
            Invert
          </button>
          <button
            type="button"
            :disabled="!selected.size"
            @click="setSelection(new Set())"
          >
            Clear
          </button>
          <label class="check"
            ><input type="checkbox" v-model="f.selectedOnly" />Selected
            only</label
          >
        </div>

        <div
          class="relays"
          tabindex="0"
          role="grid"
          aria-multiselectable="true"
          aria-label="Mullvad relays"
          :aria-activedescendant="shown.length ? 'relay-' + cursor : undefined"
          @keydown="key"
        >
          <div class="relay head" role="row">
            <span
              ><input
                type="checkbox"
                aria-label="Select every relay shown"
                :checked="all"
                :indeterminate="picked.length > 0 && !all"
                :disabled="!choosable.length"
                @change="selectShown(!all)"
            /></span>
            <button
              v-for="[k, label] in [
                ['hostname', 'Relay'],
                ['location', 'Location'],
                ['provider', 'Provider'],
                ['speed', 'Speed'],
              ]"
              :key="k"
              type="button"
              class="plain sort"
              :aria-sort="
                sort.key === k
                  ? sort.desc
                    ? 'descending'
                    : 'ascending'
                  : undefined
              "
              @click="sortBy(k)"
            >
              {{ label
              }}<template v-if="sort.key === k"
                ><ArrowDown v-if="sort.desc" /><ArrowUp v-else
              /></template>
            </button>
            <span>Features</span>
          </div>
          <div
            v-for="(r, i) in shown"
            :id="'relay-' + i"
            :key="r.hostname"
            class="relay"
            role="row"
            :aria-selected="selected.has(r.hostname)"
            :aria-disabled="!available(r) || undefined"
            :class="{
              on: selected.has(r.hostname),
              focused: i === cursor,
              off: !available(r),
            }"
            @mousedown.shift.prevent
            @click="click(r, i, $event)"
          >
            <span
              ><input
                type="checkbox"
                tabindex="-1"
                :aria-label="'Select ' + r.hostname"
                :checked="selected.has(r.hostname)"
                :disabled="!available(r)"
            /></span>
            <code>{{ r.hostname }}</code>
            <span class="where"
              ><b :class="'flag ' + r.country_code" :data-cc="r.country_code" />
              {{ r.city_name }}, {{ r.country_name }}</span
            >
            <span
              >{{ r.provider
              }}<small v-if="r.owned" class="tag">Owned</small></span
            >
            <span>{{ r.speed ? r.speed + " Gbps" : "–" }}</span>
            <span>
              <small v-if="added.has(r.hostname)" class="tag added"
                >Added</small
              >
              <small v-else-if="!r.active" class="tag">Offline</small>
              <small v-if="r.daita" class="tag">DAITA</small>
            </span>
          </div>
          <p v-if="!shown.length" class="empty">
            No relays match these filters.
            <button type="button" class="link" @click="reset">
              Reset filters
            </button>
          </p>
        </div>
        <p class="keys">
          Click to select. Shift-click selects a range. With the list focused,
          use the arrow keys, Space, Shift and Ctrl or ⌘+A.
        </p>
      </template>

      <div class="alert">
        <Info />Each relay becomes an exit named after its hostname, with a free
        loopback port. Other exits keep running. A new device can take a minute
        to reach every relay, so new exits may show as down at first.
      </div>
      <div class="flex">
        <small v-if="picked.length > room" class="problem"
          >The pool has room for {{ room }} more
          {{ room === 1 ? "exit" : "exits" }}.</small
        >
        <button
          type="button"
          class="right"
          :disabled="busy"
          @click="$emit('close')"
        >
          Cancel
        </button>
        <button type="button" class="primary" :disabled="blocked" @click="add">
          Add {{ picked.length }} {{ picked.length === 1 ? "exit" : "exits" }}
        </button>
      </div>
    </section>
  </div>
</template>
