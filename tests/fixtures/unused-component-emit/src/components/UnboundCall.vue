<script setup lang="ts">
defineEmits<{ (e: 'reset'): void; (e: 'pick', id: string): void }>();
</script>

<template>
  <button @click="$emit('pick', 'a')">Pick</button>
</template>
