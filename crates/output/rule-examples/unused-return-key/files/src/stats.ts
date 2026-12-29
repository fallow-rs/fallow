export const getStats = (values: number[]) => ({
  total: values.reduce((sum, value) => sum + value, 0),
  sorted: values.toSorted((a, b) => a - b),
});
