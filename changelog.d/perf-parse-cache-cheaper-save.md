### Performance

- **A save of the parse cache uses less memory and does less work.** The save no longer copies the encoded cache into a second buffer. When the files of the run fit in the cap, a save above 80 percent of the cap no longer encodes each entry again to estimate its size. The cache format is unchanged.
