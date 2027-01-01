<script setup lang="ts">
import { resetMixin } from "../emits";

defineOptions({ mixins: [resetMixin] });
defineEmits(['reset']);
</script>

<template>
  <button>Clear</button>
</template>
