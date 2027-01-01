<script setup lang="ts">
defineEmits(['reset']);
</script>

<script lang="ts">
export default {
  mounted() {
    this.$emit('reset');
  },
};
</script>

<template>
  <button>Clear</button>
</template>
