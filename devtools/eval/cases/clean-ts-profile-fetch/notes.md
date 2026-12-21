# clean-ts-profile-fetch

A clean TypeScript change written for the set, aimed at what reviewers tend to report on code like it: the profile fetch already handles a blank id, a network error, a non-OK status, a body that is not JSON and a body missing fields, validates the untrusted JSON field by field, encodes the id in the URL, and the initials helper handles a blank name and characters outside the BMP. Anything at minor or above is a false alarm.
