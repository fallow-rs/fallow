### Performance

- **A run without a security rule does not keep the security facts in
  memory.** The parse captured the security sink sites and the related facts
  of each file for every command. Only the security rules, the HTML output of
  `fallow viz` and the side-effect check of `fallow mutation` read them. Now
  the other runs skip the capture. On a large public monorepo, the peak heap
  of `fallow dead-code` went down from 204 MB to 125 MB, and the peak
  resident memory went down by about one fifth. The parse cache records
  which entries hold the facts, so a later `fallow security` run parses only
  the files whose entry lacks them. The output does not change.
  (Closes [#5675](https://github.com/fallow-rs/fallow/issues/5675))
