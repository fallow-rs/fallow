### Performance

- **Workspace discovery copies less data.** Each lookup of a workspace manifest
  made a temporary copy of the whole parsed `package.json`. A lookup now reads
  the name, the dependency names and the local link targets without a copy.
  Warm sessions also sort and copy report rows faster.
