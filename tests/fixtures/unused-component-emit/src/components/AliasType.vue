<script setup lang="ts">
type Emits = { reset: []; pick: [id: string] };
type LocalEmits = Emits;

const emit = defineEmits<LocalEmits>();
emit('pick', 'a');
</script>

<template>
  <button>Clear</button>
</template>
