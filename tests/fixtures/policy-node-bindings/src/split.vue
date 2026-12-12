<script lang="ts">
import { exec as run } from "node:child_process";

export function real(cmd: string): void {
  run(cmd);
}
</script>

<script setup lang="ts">
function viaParameter(run: (cmd: string) => void, cmd: string): void {
  run(cmd);
}

defineExpose({ viaParameter });
</script>

<template>
  <div />
</template>
