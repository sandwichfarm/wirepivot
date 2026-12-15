import { defineConfig } from "vitepress";
const pages = [
  ["Overview", "/"],
  ["Run a gateway", "/start"],
  ["Rotation & recovery", "/routing"],
  ["Configuration", "/config"],
  ["Admin console", "/admin"],
  ["Containers", "/docker"],
  ["Route a whole app", "/tunpivot"],
  ["Tor, I2P & other networks", "/networks"],
  ["Security & troubleshooting", "/security"],
].map(([text, link]) => ({ text, link }));
export default defineConfig({
  base: "/docs/",
  title: "wirepivot",
  description: "Operate a self-hosted wireproxy pool",
  head: [["link", { rel: "icon", href: "/docs/mark.svg" }]],
  themeConfig: {
    logo: "/mark.svg",
    siteTitle: "wirepivot",
    nav: [
      { text: "Website", link: "https://wirepivot.sandwich.farm/" },
      {
        text: "GitHub · private",
        link: "https://github.com/sandwichfarm/wirepivot",
      },
    ],
    sidebar: pages,
    search: { provider: "local" },
  },
});
