module.exports = {
  presets: ["@nx/react/babel", "@acme"],
  plugins: [
    "@emotion",
    ["@acme/strip", { level: 1 }],
    ["module:@acme/tools/plugin", {}],
    "./local-plugin",
  ],
};
