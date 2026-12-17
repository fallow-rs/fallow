### Breaking

- For Grok Build (formerly Cursor), use `--harness grok` instead of `--harness cursor`. In JSON, the `"harness": "cursor"` field now reads `"harness": "grok"`. Run `fallow migrate v4 --write` to update scripts.
