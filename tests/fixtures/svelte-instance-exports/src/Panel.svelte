<script module lang="ts">
  export const defaultSize = 2;
</script>

<script lang="ts">
  export let title: string;
  let className = "";
  export { className as class };
  export function focus() {}
</script>

<div class={className}>{title}{defaultSize}</div>
