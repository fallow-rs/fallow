<template>
  <UPageAside />
  <!-- <UIcon name="i-simple-twitter" /> -->
  <UIcon :name="flagIcon('nl')" />
  <UIcon name="i-lucide-arrow-right" />
</template>

<script setup lang="ts">
import { flagIcon } from '../utils/flags'

const links = [
  {
    id: 'source',
    label: 'View page source',
    icon: 'i-simple-icons-github',
    to: 'https://github.com/fallow-rs/fallow'
  },
  {
    id: 'plain-string',
    label: 'i-simple-twitter',
    to: '/plain'
  }
]
</script>
