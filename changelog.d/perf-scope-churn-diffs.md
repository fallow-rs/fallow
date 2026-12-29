### Performance

- **Cold health checks skip Git line counts for unrelated files.** Large, frequently changed fixtures and snapshots no longer need a line diff for hotspot scoring. Audit still reads the history of those files for reviewer suggestions.
  (Closes [#7921](https://github.com/fallow-rs/fallow/issues/7921))
