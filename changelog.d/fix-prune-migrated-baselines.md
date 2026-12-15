### Fixed

- `fallow baselines prune` reads the baseline files that
  `fallow migrate v4 --write` writes. Before, it refused them with
  `not-this-kind`. A pruned file keeps the v4 format, its settings and the
  sections of the other analyses, so v4 still reads it.
