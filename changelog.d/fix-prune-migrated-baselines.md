### Fixed

- `fallow baselines prune` reads the baseline files that
  `fallow migrate v4 --write` writes. Before, it refused them with
  `not-this-kind`. A pruned file keeps the v4 format, its settings, the full
  clone keys and the sections of the other analyses, so v4 still reads it.
  Several analyses can share one v4 file. Prune refuses a v4 file whose
  recorded duplication or health settings differ from the config, with the
  new reason code `settings-mismatch`.
