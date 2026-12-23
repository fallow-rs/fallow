### Security

- **`fallow audit --brief` no longer shows the exports of a file outside the
  project.** A change can add a link to a file outside the project. The JSON
  report and the walkthrough guide showed the names and types that this file
  exports. The brief now lists the link as `incomplete`, without content.
