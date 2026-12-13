import vue from "@vitejs/plugin-vue";
export default {
  plugins: [vue()],
  build: {
    assetsInlineLimit: 100000,
    rollupOptions: {
      output: { entryFileNames: "app.js", assetFileNames: "app.[ext]" },
    },
  },
};
