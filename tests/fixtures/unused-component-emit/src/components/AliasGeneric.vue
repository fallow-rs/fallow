<script setup lang="ts">
type Emits<T> = { reset: [value: T] };

defineEmits<Emits<string>>();
</script>

<template>
  <button>Clear</button>
</template>
