export const createTable = (rows: string[]) => {
  const getRow = (index: number) => rows[index];
  return {
    getRow,
    getRows: (indexes: number[]) => indexes.map(getRow), // never read
  };
};
