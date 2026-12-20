### Performance

- **Workspace discovery copies less data.** It kept a full copy of each parsed
  `package.json` for each lookup. It now keeps the name, the dependency names
  and the local link targets. Warm sessions also sort and copy report rows
  faster.
