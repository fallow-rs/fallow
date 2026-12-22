<!-- <script>const nope = () => 1;</script> -->
<script module lang="ts">
  export function shared<T extends string>(value: T): T {
    return value;
  }
  const table = {
    alpha(input: number) {
      return input + 1;
    },
    beta: (input: number) =>
      input * 2,
  };
</script>

<script lang="ts">
  import { onMount } from "svelte";
  const { data } = $props();
  let count = $state(0);
  const doubled = $derived(count * 2);
  const listed = $derived.by(() => {
    return [1, 2].map((n) => n + doubled);
  });
  class Counter {
    value = $state(0);
    bump() { this.value += 1; }
    get twice() { return this.value * 2; }
  }
  const counter = new Counter();
  $effect(() => { count; });
  onMount(() => { count = 1; });
  function click(event: MouseEvent) { count += event.detail; }
  const cast = ((x: number) => x) as (x: number) => number;
  (() => { table.alpha(1); })();
</script>

<button onclick={click}>{shared("a")}{table.beta(cast(count))}{counter.twice}</button>
<button onclick={() => counter.bump()}>b</button>
{#each listed as item}<p>{item}</p>{/each}
{#snippet row(x: number)}<i>{x}</i>{/snippet}
{@render row(1)}
