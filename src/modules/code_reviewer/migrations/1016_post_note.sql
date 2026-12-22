-- What GitHub would not take of a posted review and how it was posted
-- instead, in a sentence (the one-click fixes in words, the comments in the
-- summary; decision 0042). NULL: it took the review as drafted, or it was
-- posted before this was kept.
ALTER TABLE reviews ADD COLUMN post_note text;
