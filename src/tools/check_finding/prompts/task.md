<!-- {{finding}} and {{diff}} are required. The reply format is added after
     this text by the code. -->
A reviewer reported the finding below on this change. Is it a real problem in the code shown?

- "confirmed": the code shown has this problem.
- "rejected": the code shown does not have this problem (the reviewer misread it, or the code already handles it).
- "unsure": it depends on code that is not shown.

<finding>
{{finding}}
</finding>

Each line of the diff starts with "+" (added), "-" (removed) or a space (unchanged), then the line's number in the new file, then "|".

<diff>
{{diff}}
</diff>
