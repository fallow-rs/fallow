### Fixed

- **`duplicate-export` no longer reports a name that a framework reads through
  another file.** A Next.js route file with `export { GET } from "@/modules/a/route"`
  makes `GET` a fixed name in that module too. Fallow now skips it there, as it
  does in the route file.
  (Closes [#8065](https://github.com/fallow-rs/fallow/issues/8065))
