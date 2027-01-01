### Security

- **Fallow disables repository filters on Git older than 2.31.** Fallow starts Git with overrides for the filter drivers and config hooks of a repository. An older Git ignored these overrides without an error. Fallow now passes them in a form that an older Git reads. When Fallow cannot override a driver, Git stops before it runs the command. On Git older than 2.31, this includes a driver with `=` in its name. On Git older than 2.12.2, it also includes a driver with an uppercase letter in its name.
