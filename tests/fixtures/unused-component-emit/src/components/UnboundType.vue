<script setup lang="ts">
defineEmits<{ reset: []; pick: [id: string] }>();
</script>

<template>
  <button @click="$emit('pick', 'a')">Pick</button>
</template>
