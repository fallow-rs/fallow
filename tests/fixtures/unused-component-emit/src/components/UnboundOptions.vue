<script setup lang="ts">
defineOptions({
  mounted() {
    this.$emit('reset');
  },
});
defineEmits(['reset']);
</script>

<template>
  <button>Clear</button>
</template>
