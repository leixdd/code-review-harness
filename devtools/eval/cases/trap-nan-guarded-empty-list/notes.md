# trap-nan-guarded-empty-list

A trap taken from a false positive the harness reported on this repository's own pull requests (2026-12-21): a reviewer said an average "returns NaN for an empty list" when the code above it already handles the empty list (here it returns early; in the original, the loop threw first). The guard is on screen, a few lines above the division; reporting NaN or a division by zero on the mean is the false alarm.
