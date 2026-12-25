<script>
  import A, { load } from "./A.svelte";
  import B, { load as loadB } from "./B.svelte";
  import { title } from "./title.ts";

  load();
  loadB();
</script>

<A {title} />
<B {title} />
