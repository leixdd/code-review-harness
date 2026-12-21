<!-- Added for React code. -->
- Hooks called conditionally or in loops; effect and memo dependency lists that leave out a value the callback reads (stale state) or include one that changes every render (a loop).
- Effects that subscribe, set timers or fetch without cleaning up or ignoring a late reply after unmount or a changed input.
- State that copies a prop or another state and can drift from it; state updated from its old value without the updater form.
- List items keyed by index when the list can reorder, insert or delete.
- `dangerouslySetInnerHTML` with content that is not sanitised.
- Interactive elements that cannot be reached or used from the keyboard, images without `alt`, form fields without a label.
- New objects, arrays or functions created each render and passed to memoised children or used as dependencies, where it causes real re-renders or refetches.
