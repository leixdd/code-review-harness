<!-- Added for JavaScript and TypeScript code. -->
- Promises that are neither awaited nor handled; `async` callbacks passed where their rejection is lost (`forEach`, event handlers).
- `any`, non-null `!` and type casts that hide a real possibility of `undefined` or a wrong shape, especially on data from the network or storage.
- `==` where types can differ; truthiness checks that wrongly drop `0`, `""` or `false`.
- Mutating arguments, props or shared module state.
- Untrusted input used in `eval`, `new Function`, `innerHTML`, a dynamic `import()` or a regular expression built from it.
- Dependencies added for something a few lines would do, or added without being used.
