import { html } from "hono/html";

export const layout = () =>
  html`<link rel="stylesheet" href="/template-runtime.css" /><link rel="stylesheet" href="./template-missing.css" />`;
