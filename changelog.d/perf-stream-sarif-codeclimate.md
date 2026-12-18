### Performance

- **SARIF reports and full CodeClimate reports use less memory.** Fallow
  writes each SARIF result directly to the output and keeps no list of all
  results. CodeClimate findings go to the output without a second JSON tree.
  The gain is largest in projects with many findings. The CodeClimate report
  of `fallow dead-code` uses the same memory as before, because the analysis
  sets its peak. The report bytes do not change.
