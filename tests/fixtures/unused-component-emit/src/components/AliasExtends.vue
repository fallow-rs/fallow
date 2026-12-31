<script setup lang="ts">
import type { SharedEmits } from "../emits";

interface Emits extends SharedEmits {
  reset: [];
}

defineEmits<Emits>();
</script>

<template>
  <button>Clear</button>
</template>
