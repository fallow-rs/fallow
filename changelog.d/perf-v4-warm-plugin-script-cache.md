### Performance

- **Cache the plugin and script prelude stage across warm runs (`plugin-script-cache.bin`, format `4002`).**
  Warm `dead-code` and bare runs reuse the aggregated plugin result, script analysis outputs, and plugin config diagnostics when the input manifest matches.
  The manifest records watched files, directories, existence probes, negative probes, manifests, and lockfiles, and validates payload integrity with an `xxh3_64` checksum.
