### Performance

- **`fallow health` skips unrelated files when it checks CSS-in-JS theme usage.**
  It parses library tokens and theme definitions together. It also avoids a second read of files that cannot use the tokens.
