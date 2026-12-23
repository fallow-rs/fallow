<script context="module" lang="ts">
  export const defaultSize = 1;
</script>

<script lang="ts">
  export let title: string;
  let className = "";
  export { className as class };
  export function focus() {}
</script>

<p class={className}>{title}{defaultSize}</p>
