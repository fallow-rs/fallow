export default {
  test: {
    root: 'app',
    dir: 'app/tests',
    include: ['**/*.check.ts'],
    setupFiles: ['./setup.ts'],
  },
};
