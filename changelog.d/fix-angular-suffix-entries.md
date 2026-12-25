### Fixed

- **Fallow now reports dead Angular services, components, guards and pipes.** Before, each file below `src/app` with a known suffix, such as `*.service.ts`, was an entry point, so fallow never reported it. Now `angular.json` and imports decide. An existing project can get new `unused-file` and `unused-export` findings. To keep a file, add it to `entry`.
