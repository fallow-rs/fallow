### Performance

- **Fallow uses less memory for imports, exports and re-exports.** A named
  import or export can share its local name with its public name. Re-exports
  share names with the module graph. The first run rebuilds the parse and
  graph caches.
