<script setup lang="ts">
export interface Emits {
  (e: 'reset'): void;
  (e: 'pick', id: string): void;
}

defineEmits<Emits>();
</script>

<template>
  <button @click="$emit('pick', 'a')">Pick</button>
</template>
