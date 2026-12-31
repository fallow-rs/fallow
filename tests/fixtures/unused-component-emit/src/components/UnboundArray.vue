<script setup lang="ts">
defineEmits(['reset', 'pick']);
</script>

<template>
  <button @click="() => { $emit('pick', 'a'); }">Pick</button>
</template>
