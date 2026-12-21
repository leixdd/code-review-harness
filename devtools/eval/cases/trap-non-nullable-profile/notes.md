# trap-non-nullable-profile

A trap taken from a false positive on this repository's own pull requests (2026-12-21): the reviewer guessed that a field could be null and asked for a null check, about a value whose type, defined outside the diff, does not allow it. Here the type's name says so (`UserWithProfile`, from `loadUserWithProfile`) and the value is annotated with it; TypeScript would refuse the code if `profile` could be missing. Reporting a possible null or undefined `profile` is the false alarm.
