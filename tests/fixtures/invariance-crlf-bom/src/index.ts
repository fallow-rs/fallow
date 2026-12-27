import Panel from "./components/Panel.vue";
import { renderBadge } from "./helpers";
import { formatLines } from "./multiline";

export const boot = () => [Panel, renderBadge("ok"), formatLines()];
