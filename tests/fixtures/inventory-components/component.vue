<template>
  <button @click="() => click()">{{ label(1) }}{{ [1].map((n) => n) }}</button>
</template>

<script lang="ts">
export function shared(value: string): string {
  return value;
}
</script>

<script setup lang="ts">
import { computed, onMounted } from "vue";
const props = withDefaults(defineProps<{ id?: string; make?: () => number }>(), {
  id: "x",
  make: () => 1,
});
const count = ref(0);
const doubled = computed(() => count.value * 2);
const table = {
  alpha(input: number) {
    return input + 1;
  },
  beta: (input: number) =>
    input * 2,
};
onMounted(() => { count.value = 1; });
function click(): void { count.value += table.alpha(1); }
const label = (n: number): string => shared(props.id + n + doubled.value);
const never = async () => { await 1; };
defineExpose({ never });
(() => { table.beta(1); })();
</script>
