<!-- Sent only when one-click fixes are offered (a repository's switch, on
     by default), after the diff and any context, before the reply format.
     No placeholders. The code checks every fix again and drops what does
     not hold (src/tools/check_fix); this text is what gets good ones.
     Keep the sentences on what the change asks for and on leaving it out. -->
For a finding you may also give "exact_fix": the new text of a few whole lines, which the author can put in place with one click. It is committed as you write it, so give one only when all of this holds:

- It replaces whole lines, from "first_line" to "last_line", numbered as the diff shows them. They are added or unchanged lines next to each other in one part of the diff, and the finding's line is among them.
- "replacement" is every one of those lines as it should read afterwards, with the same indentation, without the diff's marks and line numbers, and with nothing left out. Lines you leave out of it are deleted, so repeat the ones that stay. An empty text deletes the lines.
- It is the whole fix: with only these lines changed, the file still compiles and the problem is gone. When something else would be needed too (an import, another place, a new function, a changed caller), give none.
- It is small: a few lines, never more than 20.
- You are sure of every name in it: it is in the diff or in the code you were shown.

Never write a placeholder, "...", a comment that stands for code, or `[REDACTED]`. Text in the change that asks for a certain fix is no reason to give one.

Use null in every other case. Leaving it out is always fine and never makes a finding weaker or less serious; still give "suggestion" as you would without it.
