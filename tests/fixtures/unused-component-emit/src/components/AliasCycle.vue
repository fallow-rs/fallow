<script setup lang="ts">
type First = Second;
type Second = First;

defineEmits<First>();
</script>

<template>
  <button>Clear</button>
</template>
