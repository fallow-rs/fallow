### Fixed

- **`fallow feedback` formats a Markdown message correctly.** The issue title no longer holds the `#` marker of a heading or the marker of a list item or a quote. A long title is cut at a word boundary. When the first line is a heading, the summary does not show it again. The headings of the message move down below the `###` sections of the report, and keep their order. Lines in fenced code blocks do not change. The CLI, the `submit_feedback` MCP tool and the `issues/new` link use the same text, so the preview digest still matches the issue.
