<script setup lang="ts">
defineEmits({ reset: null, pick: (id: string) => id.length > 0 });
</script>

<template>
  <button @click="$emit('pick', 'a')">Pick</button>
</template>
