<!-- The task. {{files}} (every file of the change, with its lines added and
     removed) and {{diff}} (the changes shown) are required. The reply
     format is added after this text by the code. -->
Summarise the change below: an overview of two to four sentences, then one short line for each file, or for each group of files changed for the same reason. Put them in the order a person should read them, the heart of the change first. Use plain words and short sentences.

The files of the change. Where it says that the contents are not shown, or shown only in part, do not guess at what is in the rest. Write no line for a file whose contents are not shown, unless it was deleted or renamed: the reader gets a list of those.

<files>
{{files}}
</files>

Each line of the diff starts with "+" (added), "-" (removed) or a space (unchanged), then the line's number in the new file, then "|".

<diff>
{{diff}}
</diff>
