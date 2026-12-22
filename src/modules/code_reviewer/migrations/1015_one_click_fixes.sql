-- Whether a repository's reviews offer a small, exact fix as a block the
-- author applies with one click (decision 0042). On by default, for the
-- repositories already here too.
ALTER TABLE repositories ADD COLUMN one_click_fixes boolean NOT NULL DEFAULT true;
