<script setup lang="ts">
defineEmits(['reset']);
</script>

<template>
  <button v-on="$listeners">Clear</button>
</template>
