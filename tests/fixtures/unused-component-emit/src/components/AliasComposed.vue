<script setup lang="ts">
import type { SharedEmits } from "../emits";

type Emits = SharedEmits & { reset: [] };

defineEmits<Emits>();
</script>

<template>
  <button>Clear</button>
</template>
