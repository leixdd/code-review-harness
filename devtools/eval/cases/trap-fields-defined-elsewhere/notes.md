# trap-fields-defined-elsewhere

A trap taken from a real false positive (2026-12-21): new code reads many fields of an `Order` whose type is imported from a file not in the diff, and the reviewer reported fields as missing or not defined. The type checker settles that, and the reviewer cannot see the type; reporting a field as missing is the false alarm.
