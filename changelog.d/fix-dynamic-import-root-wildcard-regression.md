### Fixed

- **`import(path.join(root, file))` no longer marks every file of the
  repository as used.** In 4.3.0, such an import credited every file below
  `root`. One loader hid unused files and exports, and caused false
  `duplicate-export` and `circular-dependency` findings. Fallow now ignores the
  import when the folder holds the project root or a workspace package, or is a
  parent folder of the importing file, and no static text narrows the file
  name. An import from a specific folder, such as
  `import(path.join(__dirname, 'plugins', name))`, still credits its files.
  (Closes [#8255](https://github.com/fallow-rs/fallow/issues/8255))
