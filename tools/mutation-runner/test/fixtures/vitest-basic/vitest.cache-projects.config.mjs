// An inline project with its own transform cache folder on both majors. The
// companion must use the cache folder of the run directory in each project.
export default {
  test: {
    projects: [
      {
        test: {
          name: "unit",
          include: ["test/math.test.ts"],
          setupFiles: ["./test/user-setup.ts"],
          fsModuleCache: true,
          fsModuleCachePath: "./user-cache",
          experimental: { fsModuleCache: true, fsModuleCachePath: "./user-cache" },
        },
      },
    ],
  },
};
