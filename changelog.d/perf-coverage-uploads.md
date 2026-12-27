### Performance

- **`fallow coverage upload-inventory` parses source files in parallel.** The command keeps the order of functions and warnings.
- **`fallow coverage upload-source-maps` uses less memory for large batches.** Each worker prepares and uploads one map at a time.
  The command reports successes in file order and warns about missing sources after the batch.
  With `--fail-fast`, it still checks all maps and warns about missing sources before the first upload.
