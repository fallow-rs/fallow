<script setup lang="ts">
type Emits = (e: 'reset') => void;

const emit = defineEmits<Emits>();
</script>

<template>
  <button>Clear</button>
</template>
