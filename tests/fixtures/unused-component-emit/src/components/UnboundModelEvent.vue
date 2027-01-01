<script setup lang="ts">
import { useVModel } from "@vueuse/core";

const props = defineProps<{ value: string }>();
defineEmits(['reset']);
const model = useVModel(props, 'value', undefined, { eventName: 'reset' });
model.value = 'next';
</script>

<template>
  <button>Clear</button>
</template>
