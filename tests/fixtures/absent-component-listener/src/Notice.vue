<script setup lang="ts">
const emit = defineEmits<{ reset: [] }>();
</script>

<template>
  <button @click="emit('reset')">Clear</button>
</template>
