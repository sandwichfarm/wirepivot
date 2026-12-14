const now = 1789396200;
const ids = ["ams-01", "fra-02", "hel-03", "lon-04"];
export const data = {
  endpoint: "127.0.0.1:1080",
  listen: "127.0.0.1:1080",
  loopback: true,
  local_ips: ["192.0.2.10"],
  automatic_endpoint: "127.0.0.1:1080",
  client_endpoint: "",
  now,
  uptime: 1058400,
  mbps: 86.4,
  policy: {
    revision: 42,
    policy: "round_robin",
    order: ids,
    disabled: [],
    default_route: "default",
    tuning: {
      total: 4096,
      limit: 1024,
      schedule: false,
      min: 600,
      max: 2700,
      interval: 5,
      timeout: 2,
      passes: 2,
      failures: 2,
      slow: 0,
      degraded: false,
      warm: 0,
      budget: 4,
      idle: 300,
    },
  },
  active: [],
  hits: [48117],
  events: [[now - 3, "Health", "lon-04", "Ready · HTTPS probe passed"]],
  exits: ids.map((id, i) => ({
    state: "Ready",
    health: "Ready",
    continent: "Europe",
    worker: {
      id,
      city: ["Amsterdam", "Frankfurt", "Helsinki", "London"][i],
      country: ["nl", "de", "fi", "gb"][i],
      count: [342, 318, 309, 315][i],
      ms: [18, 24, 36, 28][i],
      checks: 2,
      managed: true,
      history: Array.from({ length: 60 }, (_, j) => [
        now - j * 60,
        !((i === 1 && j === 40) || (i === 2 && j === 11)),
      ]),
    },
  })),
  samples: Array.from({ length: 121 }, (_, j) => [
    now - j * 30,
    Math.round(
      1284 -
        5.3 * j -
        115 * Math.sin(j / 9) -
        55 * Math.sin(j / 2.5) -
        19 * Math.sin(j / 1.3),
    ),
  ]),
};
