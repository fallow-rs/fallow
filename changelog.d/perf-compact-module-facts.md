### Performance

- Fallow allocates space for optional module facts only when a file has those facts. The parse cache shares immutable data and stores other facts in separate blocks. Fallow rebuilds the parse cache once because its format changed.
