<script setup lang="ts">
defineEmits<{ reset: [] }>();
</script>

<template>
  <slot :emit="$emit" />
</template>
