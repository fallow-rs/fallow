<template>
  <section class="panel">
    <h1>{{ heading }}</h1>
    <p>{{ subtitle }}</p>
  </section>
</template>

<script setup lang="ts">
import { formatLines } from "../multiline";

const heading = "Panel";
const subtitle = formatLines();
</script>
