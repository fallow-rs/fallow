### Performance

- **Fallow reads each V8 coverage file once before it starts the runtime add-on.**
  Fallow checks the format without a full JSON tree.
  It reuses each source path within a source map and sends larger blocks to the add-on.
