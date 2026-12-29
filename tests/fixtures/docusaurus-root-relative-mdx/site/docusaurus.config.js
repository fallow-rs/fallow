module.exports = {
  title: 'Root-relative MDX imports',
  url: 'https://example.com',
  baseUrl: '/',
  plugins: [['content-docs', { id: 'manual', path: '../manual' }]],
  presets: [['@docusaurus/preset-classic', { docs: { path: 'docs' } }]],
};
