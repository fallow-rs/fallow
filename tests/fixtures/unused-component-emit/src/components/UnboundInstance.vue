<script setup lang="ts">
import { getCurrentInstance as instance } from "vue";

defineEmits(['reset']);
instance()?.emit('reset');
</script>

<template>
  <button>Clear</button>
</template>
