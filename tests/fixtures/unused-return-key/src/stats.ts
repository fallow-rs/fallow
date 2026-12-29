export const getStats = (values: number[]) => {
  const total = values.reduce((sum, value) => sum + value, 0);
  return {
    total,
    average: total / values.length,
    sorted: values.toSorted((a, b) => a - b), // never read
  };
};
