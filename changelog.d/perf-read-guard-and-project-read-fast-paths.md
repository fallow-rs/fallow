### Performance

- Pre-allocate bounded project file reads, skip duplicate stat calls in checked directories, and share directory listings across worker threads during plugin, script, and entry-point discovery.
