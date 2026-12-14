// Reads uploaded WireGuard profiles in the browser and guesses where each exit is.
// Nothing here sends a profile anywhere. The console posts it only on import.

// ISO 3166-1 alpha-2 codes. Names come from Intl.DisplayNames.
const CODES = (
  "ad ae af ag ai al am ao aq ar as at au aw ax az ba bb bd be bf bg bh bi bj bl bm bn bo bq br bs bt bv bw by bz " +
  "ca cc cd cf cg ch ci ck cl cm cn co cr cu cv cw cx cy cz de dj dk dm do dz ec ee eg eh er es et fi fj fk fm fo fr " +
  "ga gb gd ge gf gg gh gi gl gm gn gp gq gr gs gt gu gw gy hk hm hn hr ht hu id ie il im in io iq ir is it je jm jo jp " +
  "ke kg kh ki km kn kp kr kw ky kz la lb lc li lk lr ls lt lu lv ly ma mc md me mf mg mh mk ml mm mn mo mp mq mr ms mt " +
  "mu mv mw mx my mz na nc ne nf ng ni nl no np nr nu nz om pa pe pf pg ph pk pl pm pn pr ps pt pw py qa re ro rs ru rw " +
  "sa sb sc sd se sg sh si sj sk sl sm sn so sr ss st sv sx sy sz tc td tf tg th tj tk tl tm tn to tr tt tv tw tz ua ug " +
  "um us uy uz va vc ve vg vi vn vu wf ws ye yt za zm zw"
).split(" ");
const VALID = new Set(CODES);
const names = new Intl.DisplayNames(["en"], { type: "region" });

/** Every country as { code, name }, sorted by name. */
export const countries = CODES.map((code) => ({
  code,
  name: names.of(code.toUpperCase()),
})).sort((a, b) => a.name.localeCompare(b.name));

export function countryName(code) {
  return VALID.has(code) ? names.of(code.toUpperCase()) : "";
}

const squash = (s) =>
  s
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/[^a-z]/g, "");

// Spelled-out names as they appear in file names, such as "UnitedStates".
const NAMED = new Map(countries.map((c) => [squash(c.name), c.code]));
for (const [alias, code] of Object.entries({
  uk: "gb",
  greatbritain: "gb",
  england: "gb",
  usa: "us",
  america: "us",
  unitedstatesofamerica: "us",
  holland: "nl",
  thenetherlands: "nl",
  korea: "kr",
  southkorea: "kr",
  czechrepublic: "cz",
  turkey: "tr",
  russia: "ru",
  uae: "ae",
  emirates: "ae",
  hongkong: "hk",
  bosnia: "ba",
  macedonia: "mk",
  moldova: "md",
  vietnam: "vn",
}))
  NAMED.set(alias, code);

// Cities that VPN providers commonly use, with the short codes in their server
// names (Mullvad, Surfshark, IVPN and others mostly use IATA-style codes).
const CITY_TABLE = `
ad leu Andorra la Vella|ae dub Dubai|al tia Tirana|am evn Yerevan
ar bua Buenos Aires|ar bue Buenos Aires|at vie Vienna|au adl Adelaide
au bne Brisbane|au mel Melbourne|au per Perth|au syd Sydney|az bak Baku
ba sjj Sarajevo|bd dac Dhaka|be anr Antwerp|be bru Brussels|bg sof Sofia
bn bwn Bandar Seri Begawan|bo sre Sucre|br for Fortaleza
br rio Rio de Janeiro|br sao São Paulo|bs nas Nassau|bt pbh Thimphu
bz blp Belmopan|ca cal Calgary|ca yyc Calgary|ca mon Montreal
ca mtr Montreal|ca tor Toronto|ca van Vancouver|ch zrh Zurich|ch zur Zurich
cl san Santiago|cl scl Santiago|co bog Bogotá|cr sjn San José
cr sjo San José|cy nic Nicosia|cz prg Prague|de ber Berlin|de dus Düsseldorf
de fra Frankfurt|de ham Hamburg|de muc Munich|dk cph Copenhagen
dz alg Algiers|ec uio Quito|ee tll Tallinn|eg cai Cairo|es bcn Barcelona
es mad Madrid|es vlc Valencia|fi hel Helsinki|fr bod Bordeaux|fr lyo Lyon
fr mrs Marseille|fr par Paris|gb edi Edinburgh|gb gla Glasgow|gb glw Glasgow
gb lon London|gb man Manchester|gb mnc Manchester|ge tbs Tbilisi
gh acc Accra|gl goh Nuuk|gr ath Athens|hk hkg Hong Kong|hr zag Zagreb
hu bud Budapest|id jak Jakarta|id jpu Jakarta|ie dub Dublin|il tlv Tel Aviv
im iom Douglas|in del Delhi|in mum Mumbai|is rkv Reykjavik|it mil Milan
it pmo Palermo|it rom Rome|jp osa Osaka|jp tok Tokyo|jp tyo Tokyo
kh pnh Phnom Penh|kr seo Seoul|kz ura Oral|la vte Vientiane|li qvu Vaduz
lk cmb Colombo|lt vno Vilnius|lu lux Luxembourg|lu ste Luxembourg
lv rig Riga|lv rix Riga|ma rab Rabat|mc mcm Monte Carlo|md chi Chisinau
md kiv Chisinau|me tgd Podgorica|mk skp Skopje|mm nyt Naypyidaw
mn uln Ulaanbaatar|mo mfm Macao|mt mla Valletta|mx mex Mexico City
mx qro Querétaro|my kul Kuala Lumpur|ng lag Lagos|nl ams Amsterdam
nl rtm Rotterdam|no osl Oslo|no svg Stavanger|np ktm Kathmandu
nz akl Auckland|pa pac Panama|pe lim Lima|ph mnl Manila|pk khi Karachi
pl gdn Gdansk|pl waw Warsaw|pr sju San Juan|pt lis Lisbon|pt opo Porto
py asu Asunción|ro buc Bucharest|ro buh Bucharest|rs beg Belgrade
sa ruh Riyadh|se got Gothenburg|se mma Malmö|se sto Stockholm
sg sin Singapore|sg sng Singapore|si lju Ljubljana|sk bts Bratislava
th bkk Bangkok|tr ist Istanbul|tw tai Taipei|tw tpe Taipei|ua iev Kyiv
us ash Ashburn|us qas Ashburn|us atl Atlanta|us bdn Bend|us bos Boston
us buf Buffalo|us clt Charlotte|us chi Chicago|us dal Dallas|us den Denver
us det Detroit|us dtw Detroit|us hou Houston|us kan Kansas City|us mkc Kansas City
us las Las Vegas|us ltm Latham|us lax Los Angeles|us txc McAllen
us mia Miami|us bna Nashville|us nyc New York|us okc Oklahoma City
us oma Omaha|us phx Phoenix|us pdx Portland|us rag Raleigh
us slc Salt Lake City|us sfo San Francisco|us sjc San Jose|us sea Seattle
us uyk Secaucus|us was Washington|uy mvd Montevideo|uz tas Tashkent
ve car Caracas|vn hcm Ho Chi Minh City|za jnb Johannesburg
ch gva Geneva|ng los Lagos|in maa Chennai|us orl Orlando|us tpa Tampa
us stl St. Louis|us msp Minneapolis|us phl Philadelphia
`
  .trim()
  .split(/\||\n/)
  .map((entry) => {
    const [cc, code, ...name] = entry.trim().split(" ");
    return { cc, code, name: name.join(" ") };
  });

/** Known cities as { name, cc }, one entry per city. */
export const cities = [
  ...new Map(CITY_TABLE.map((c) => [c.cc + c.name, c])).values(),
]
  .map(({ cc, name }) => ({ name, cc }))
  .sort((a, b) => a.name.localeCompare(b.name));

// Spelled-out city names. A name such as "San Jose" can be in several
// countries; the first code listed for a city is the one used in new IDs.
const CITY_NAMES = new Map();
for (const c of CITY_TABLE) {
  const all = CITY_NAMES.get(squash(c.name)) || [];
  if (!all.some((o) => o.cc === c.cc)) all.push(c);
  CITY_NAMES.set(squash(c.name), all);
}
// Spellings that differ from the display name.
for (const [alias, name] of [
  ["newyorkcity", "New York"],
  ["frankfurtammain", "Frankfurt"],
  ["kiev", "Kyiv"],
  ["zuerich", "Zurich"],
  ["duesseldorf", "Düsseldorf"],
  ["goteborg", "Gothenburg"],
  ["washingtondc", "Washington"],
  ["hochiminh", "Ho Chi Minh City"],
])
  CITY_NAMES.set(alias, CITY_NAMES.get(squash(name)));

const CITY_CODES = new Map();
// Codes that belong to one city only, for hosts that omit the country.
const ONLY_CODE = new Map();
for (const c of CITY_TABLE) {
  CITY_CODES.set(c.cc + "-" + c.code, c);
  ONLY_CODE.set(c.code, ONLY_CODE.has(c.code) ? null : c);
}

const settings = {
  "[Interface]": ["PrivateKey", "Address", "DNS", "MTU", "ListenPort"],
  "[Peer]": [
    "PublicKey",
    "Endpoint",
    "PresharedKey",
    "PersistentKeepalive",
    "AllowedIPs",
  ],
};
const canonical = (section, name) =>
  settings[section].find((k) => k.toLowerCase() === name.toLowerCase());
const ip = (v) =>
  /^(\d{1,3}\.){3}\d{1,3}$/.test(v) ||
  (v.includes(":") && /^[\da-f:.]+$/i.test(v));

/**
 * Checks a profile against the same rules the gateway applies, so a bad file is
 * flagged before it is sent. Errors never quote the file's contents.
 */
export function readProfile(text) {
  const out = {
    error: "",
    identity: "",
    endpoint: "",
    comments: [],
    text: "",
  };
  const lines = [];
  let section = "",
    key = "",
    peer = "",
    dns = false,
    full = false,
    peers = 0;
  const fail = (error) => ({ ...out, error });
  for (const raw of text.split(/\r?\n/)) {
    lines.push(raw);
    const [line, ...rest] = raw.split("#");
    if (rest.length) out.comments.push(rest.join("#").trim());
    const t = line.trim();
    if (!t) continue;
    if (t.startsWith("[")) {
      if (!settings[t]) return fail("Unsupported section " + t.slice(0, 24));
      section = t;
      if (t === "[Peer]") peers++;
      continue;
    }
    const at = t.indexOf("=");
    if (at < 0 || !section) return fail("Not a WireGuard profile");
    const given = t.slice(0, at).trim(),
      value = t.slice(at + 1).trim();
    // Some providers write "PreSharedKey". The gateway expects WireGuard's own
    // spelling, so the profile is sent with that.
    const name = canonical(section, given);
    if (!name) return fail("Unsupported setting " + given.slice(0, 24));
    lines[lines.length - 1] = name + " = " + value;
    if (!value || value.includes("$")) return fail("Missing value for " + name);
    if (name === "PrivateKey") {
      if (key) return fail("More than one private key");
      key = value;
    }
    if (name === "PublicKey") peer = value;
    if (name === "DNS") dns = value.split(",").every((a) => ip(a.trim()));
    if (name === "AllowedIPs")
      full = value
        .split(",")
        .some((a) => ["0.0.0.0/0", "::/0"].includes(a.trim()));
    if (name === "Endpoint") out.endpoint = value;
  }
  if (!key) return fail("No private key");
  if (peers !== 1) return fail("Needs exactly one peer");
  if (!dns) return fail("Needs a numeric DNS server");
  if (!full) return fail("AllowedIPs needs a default route");
  out.identity = key + "\0" + peer;
  out.text = lines.join("\n");
  return out;
}

// Splits "mullvad-se-sto-wg-001" or "nl123.nordvpn.com" into lowercase words
// and numbers.
function words(s) {
  return s
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .replace(/([a-z])([A-Z])/g, "$1 $2")
    .split(/[^A-Za-z0-9]+|(?<=[A-Za-z])(?=\d)|(?<=\d)(?=[A-Za-z])/)
    .filter(Boolean);
}

// Looks for a place in one source. Returns what it found, if anything. In a
// host name, the first word is a country even in lower case: "us-tx1.wg…".
function place(source, host = false) {
  const raw = words(source);
  const w = raw.map((t) => t.toLowerCase());
  let country = "",
    city = null,
    named = [],
    number = "";
  // Spelled-out names, longest run first: "los angeles", "united states".
  for (let n = 4; n > 0; n--)
    for (let i = 0; i + n <= w.length; i++) {
      const run = w.slice(i, i + n).join("");
      if (!/[a-z]{4,}/.test(run)) continue;
      if (!named.length && CITY_NAMES.has(run)) named = CITY_NAMES.get(run);
      if (!country && NAMED.has(run)) country = NAMED.get(run);
    }
  // Codes: "se-sto", "us-nyc", "nl1", "de-fra".
  for (let i = 0; i < w.length; i++) {
    const cc = w[i] === "uk" ? "gb" : w[i];
    if (cc.length !== 2 || !VALID.has(cc)) continue;
    const next = CITY_CODES.get(cc + "-" + w[i + 1]);
    // Lower-case words such as "my" or "it" count only before a city code or
    // a server number.
    if (
      !next &&
      !/^\d/.test(w[i + 1]) &&
      raw[i] !== raw[i].toUpperCase() &&
      !(host && i === 0)
    )
      continue;
    if (next && !city) city = next;
    if (!country) country = cc;
    if (next) break;
  }
  // Windscribe hosts start with a city code alone: "lim-367-wg.…".
  if (host && !country && !city) city = ONLY_CODE.get(w[0]) || null;
  if (!city && named.length)
    city = named.find((c) => c.cc === country) || (!country && named[0]);
  if (city && !country) country = city.cc;
  // The last number names the server. Ports ("UDP-1637"), AirVPN entry IPs
  // ("Entry3") and timestamps are not server numbers.
  w.forEach((t, i) => {
    if (
      /^\d{1,6}$/.test(t) &&
      !["udp", "tcp", "port", "entry"].includes(w[i - 1])
    )
      number = t;
  });
  return { country, city: city && city.cc === country ? city : null, number };
}

/** Lower-case exit ID from what is known about a profile. */
function idFor(stem, { country, city, number }) {
  if (country) {
    const code = city?.code || "";
    return [country, code, number].filter(Boolean).join("-");
  }
  const id = stem
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return id.slice(0, 48) || "exit";
}

/** Returns `id`, or `id-2`, `id-3` … if `taken` already has it. */
export function unique(id, taken) {
  let next = id;
  for (let n = 2; taken.has(next); n++)
    next = id.slice(0, 48 - String(n).length - 1) + "-" + n;
  return next;
}

/**
 * Guesses an exit ID, country and city for one profile. Each field records where
 * it came from: "file" (a comment or the endpoint host) or "name".
 */
export function guess(filename, profile) {
  const stem = filename.replace(/^.*[\\/]/, "").replace(/\.[a-z]+$/i, "");
  const host = profile.endpoint.replace(/:\d+$/, "").replace(/^\[|\]$/g, "");
  const sources = [];
  // Proton writes the server under [Peer], such as "NL#12", "US-CA#45" or the
  // Secure Core route "CH-NL#1".
  for (const c of profile.comments) {
    const m = /^([A-Z]{2})(?:-([A-Z]{2}|FREE))?#(\d+)\b/.exec(c);
    if (!m) continue;
    let cc = m[1].toLowerCase();
    if (
      ["ch", "is", "se"].includes(cc) &&
      m[2] &&
      VALID.has(m[2].toLowerCase())
    )
      cc = m[2].toLowerCase();
    if (cc === "uk") cc = "gb";
    if (VALID.has(cc))
      sources.push(["file", { country: cc, city: null, number: m[3] }]);
  }
  sources.push(["name", place(stem)]);
  // Folders in an archive, such as "United States/New York/us9591.conf".
  const folders = filename.split(/[\\/]/).slice(0, -1).join(" ");
  if (folders) sources.push(["name", place(folders)]);
  if (host && !ip(host)) sources.push(["file", place(host, true)]);
  const found = { country: "", city: "", from: {} };
  let best = { country: "", city: null, number: "" };
  for (const [from, p] of sources) {
    if (!found.country && p.country) {
      found.country = p.country;
      found.from.country = from;
      best = { ...p, city: null };
    }
    if (!found.city && p.city && p.city.cc === found.country) {
      found.city = p.city.name;
      found.from.city = from;
      best.city = p.city;
    }
    if (!best.number && p.number && p.country === found.country)
      best.number = p.number;
  }
  return { ...found, id: idFor(stem, best), stem };
}

/** Lists the files in a .zip archive as { name, data } with data as Uint8Array. */
export async function unzip(buffer) {
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);
  let end = bytes.length - 22;
  while (end >= 0 && view.getUint32(end, true) !== 0x06054b50) end--;
  if (end < 0) throw Error("Not a zip archive");
  const count = view.getUint16(end + 10, true);
  let at = view.getUint32(end + 16, true);
  const files = [];
  for (let i = 0; i < count; i++) {
    if (view.getUint32(at, true) !== 0x02014b50)
      throw Error("Damaged zip archive");
    const method = view.getUint16(at + 10, true);
    const size = view.getUint32(at + 20, true);
    const nameLength = view.getUint16(at + 28, true);
    const extra = view.getUint16(at + 30, true);
    const note = view.getUint16(at + 32, true);
    const offset = view.getUint32(at + 42, true);
    const name = new TextDecoder().decode(
      bytes.subarray(at + 46, at + 46 + nameLength),
    );
    at += 46 + nameLength + extra + note;
    if (name.endsWith("/")) continue;
    const local =
      offset +
      30 +
      view.getUint16(offset + 26, true) +
      view.getUint16(offset + 28, true);
    const raw = bytes.subarray(local, local + size);
    if (method === 0) files.push({ name, data: raw });
    else if (method === 8) {
      const stream = new Blob([raw])
        .stream()
        .pipeThrough(new DecompressionStream("deflate-raw"));
      files.push({
        name,
        data: new Uint8Array(await new Response(stream).arrayBuffer()),
      });
    } else files.push({ name, data: null });
  }
  return files;
}
