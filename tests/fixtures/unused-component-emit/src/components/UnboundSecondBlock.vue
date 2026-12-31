<script lang="ts">
import { getCurrentInstance } from "vue";

function emitReset() {
  getCurrentInstance()?.emit('reset');
}
</script>

<script setup lang="ts">
defineEmits(['reset']);
emitReset();
</script>

<template>
  <button>Clear</button>
</template>
