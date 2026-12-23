import Card from "./Card.svelte";
import Panel from "./Panel.svelte";

new Card({ target: document.body, props: { title: "card" } });
new Panel({ target: document.body, props: { title: "panel" } });
