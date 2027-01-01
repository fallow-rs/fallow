<script setup lang="ts">
defineEmits(['update:modelValue']);
const model = defineModel<string>();
</script>

<template>
  <input v-model="model" />
</template>
