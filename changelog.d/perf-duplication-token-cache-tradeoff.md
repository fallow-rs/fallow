### Performance

- **Fallow uses less memory for cached token spans.**
  For files up to 65,535 bytes, Fallow stores each byte offset in two bytes instead of four.
  Larger files keep the full range of offsets.
