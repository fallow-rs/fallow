export type SharedEmits = { close: [] };

export const resetMixin = {
  mounted(this: { $emit: (event: string) => void }) {
    this.$emit('reset');
  },
};
