export function runFormula(formula: string, row: Record<string, number>) {
  // the formula comes from the request's query string
  return eval(formula.replace(/\w+/g, (name) => String(row[name] ?? name)));
}
