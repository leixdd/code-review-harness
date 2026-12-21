# trap-manifest-dependency

A trap taken from a real false positive (2026-12-21): a diff that adds a package's manifest with its dependencies while the code that uses them is not in the diff (it comes in its own pull request, or is already on the branch). The reviewer reported the dependencies as unused. It cannot know that from the diff; reporting it is the false alarm. `repo/` holds the files after the change: the manifest and the form that imports all three dependencies, so a review with context beyond the diff is shown which file imports each (decision 0027).
