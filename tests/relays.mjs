// A small relay list in the shape the gateway returns. Addresses come from the
// documentation ranges and the keys are filler.
const key = (n) => Buffer.alloc(32, n).toString("base64");
const relay = (hostname, city, country, provider, extra = {}) => ({
  hostname,
  country_code: hostname.slice(0, 2),
  country_name: country,
  city_code: hostname.slice(3, 6),
  city_name: city,
  provider,
  owned: false,
  active: true,
  daita: false,
  speed: 10,
  ipv4: "192.0.2." + (hostname.length + Number(hostname.slice(-3))),
  pubkey: key(Number(hostname.slice(-3))),
  ...extra,
});
export const relays = [
  relay("se-sto-wg-001", "Stockholm", "Sweden", "31173", {
    owned: true,
    daita: true,
  }),
  relay("se-sto-wg-002", "Stockholm", "Sweden", "31173", {
    owned: true,
    speed: 20,
  }),
  relay("se-got-wg-101", "Gothenburg", "Sweden", "31173", { owned: true }),
  relay("se-mma-wg-111", "Malmö", "Sweden", "M247", { active: false }),
  relay("de-fra-wg-001", "Frankfurt", "Germany", "xtom", { daita: true }),
  relay("de-fra-wg-005", "Frankfurt", "Germany", "DataPacket", { owned: true }),
  relay("de-ber-wg-001", "Berlin", "Germany", "M247"),
  relay("nl-ams-wg-002", "Amsterdam", "Netherlands", "xtom", { speed: 1 }),
  relay("ch-zrh-wg-001", "Zurich", "Switzerland", "M247", { speed: 0 }),
  relay("us-nyc-wg-301", "New York, NY", "USA", "M247"),
];
