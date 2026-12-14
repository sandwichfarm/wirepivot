// Mullvad relay browsing without Vue: account number checks, filters, sorting
// and selection helpers. Nothing here keeps the account number.

// Mullvad shows account numbers in groups of four. Only the digits are sent.
export function accountDigits(text) {
  const digits = String(text).replace(/[\s-]/g, "");
  return /^\d{16}$/.test(digits) ? digits : "";
}

export const fold = (s) =>
  s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

export const defaults = () => ({
  query: "",
  country: "",
  city: "",
  provider: "",
  ownership: "all",
  daita: false,
  fast: false,
  online: true,
  hideAdded: false,
  selectedOnly: false,
});

// Hostnames are also the exit IDs, so an exit with that ID means "added".
export function filterRelays(relays, f, added, selected) {
  const words = fold(f.query).split(/\s+/).filter(Boolean);
  return relays.filter((r) => {
    if (f.country && r.country_code !== f.country) return false;
    if (f.city && r.city_name !== f.city) return false;
    if (f.provider && r.provider !== f.provider) return false;
    if (f.ownership !== "all" && r.owned !== (f.ownership === "owned"))
      return false;
    if (f.daita && !r.daita) return false;
    if (f.fast && r.speed < 10) return false;
    if (f.online && !r.active) return false;
    if (f.hideAdded && added.has(r.hostname)) return false;
    if (f.selectedOnly && !selected.has(r.hostname)) return false;
    const text = fold(
      [r.hostname, r.city_name, r.country_name, r.provider].join(" "),
    );
    return words.every((w) => text.includes(w));
  });
}

const count = (map, key, make) => {
  const item = map.get(key) || make();
  item.count++;
  map.set(key, item);
};
// Filter choices with relay counts, in alphabetical order.
export function facets(relays) {
  const countries = new Map(),
    cities = new Map(),
    providers = new Map();
  for (const r of relays) {
    count(countries, r.country_code, () => ({
      code: r.country_code,
      name: r.country_name,
      count: 0,
    }));
    count(cities, r.city_name, () => ({
      name: r.city_name,
      cc: r.country_code,
      count: 0,
    }));
    count(providers, r.provider, () => ({ name: r.provider, count: 0 }));
  }
  const byName = (a, b) => a.name.localeCompare(b.name);
  return {
    countries: [...countries.values()].sort(byName),
    cities: [...cities.values()].sort(byName),
    providers: [...providers.values()].sort(byName),
  };
}

const keys = {
  hostname: (r) => r.hostname,
  location: (r) =>
    r.country_name + "\u0000" + r.city_name + "\u0000" + r.hostname,
  provider: (r) => r.provider + "\u0000" + r.hostname,
  speed: (r) => r.speed,
};
export function sortRelays(list, key, descending) {
  const k = keys[key];
  const sign = descending ? -1 : 1;
  return [...list].sort((a, b) => {
    const [x, y] = [k(a), k(b)];
    return sign * (typeof x === "number" ? x - y : x.localeCompare(y));
  });
}

// Shift-click: give every row between the anchor and the target, both
// included, the state the target is switching to.
export function selectRange(selected, rows, anchor, target, on) {
  const next = new Set(selected);
  let [a, b] = [rows.indexOf(anchor), rows.indexOf(target)];
  if (a < 0) a = b;
  const [from, to] = a < b ? [a, b] : [b, a];
  for (const h of rows.slice(from, to + 1))
    if (on) next.add(h);
    else next.delete(h);
  return next;
}

// One relay per city among the rows shown: Mullvad-owned first, then the
// fastest, then the lowest server number.
export function onePerCity(rows) {
  const best = new Map();
  const rank = (r) => [!r.owned, -r.speed, r.hostname];
  const before = (a, b) => {
    const [x, y] = [rank(a), rank(b)];
    for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] < y[i];
    return false;
  };
  for (const r of rows) {
    const key = r.country_code + "-" + r.city_name;
    if (!best.has(key) || before(r, best.get(key))) best.set(key, r);
  }
  return [...best.values()].map((r) => r.hostname);
}

// What the gateway needs to write each profile.
export function picks(relays, selected) {
  return relays
    .filter((r) => selected.has(r.hostname))
    .map((r) => ({
      id: r.hostname,
      city: r.city_name,
      country: r.country_code,
      pubkey: r.pubkey,
      ipv4: r.ipv4,
    }));
}

// Exits that share one Mullvad key, named after the first of them.
export function devices(exits) {
  const groups = new Map();
  for (const e of exits)
    if (e.mullvad_device) {
      const list = groups.get(e.mullvad_device) || [];
      list.push(e.id);
      groups.set(e.mullvad_device, list);
    }
  return [...groups].map(([id, members]) => ({
    id,
    label:
      members.length === 1
        ? id
        : id +
          " and " +
          (members.length - 1) +
          (members.length === 2 ? " other exit" : " other exits"),
  }));
}

export function paidUntil(iso, now = Date.now()) {
  const t = Date.parse(iso);
  if (!t) return "";
  const date = new Date(t).toLocaleDateString("en-GB", {
    day: "numeric",
    month: "short",
    year: "numeric",
  });
  if (t < now) return "Expired " + date;
  const days = Math.floor((t - now) / 86400000);
  return "Paid until " + date + " (" + days + (days === 1 ? " day)" : " days)");
}
