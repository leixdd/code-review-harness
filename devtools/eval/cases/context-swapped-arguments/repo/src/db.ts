export const db = {
  async transaction<T>(fn: (tx: any) => Promise<T>): Promise<T> {
    return fn({});
  },
};
