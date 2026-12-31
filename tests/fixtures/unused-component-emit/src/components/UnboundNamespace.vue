<script setup lang="ts">
import * as Vue from "vue";

defineEmits(['reset']);
Vue.getCurrentInstance()?.emit('reset');
</script>

<template>
  <button>Clear</button>
</template>
