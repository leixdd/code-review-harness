-- The finished reviews of given pull requests (`records::finished_of_pulls`),
-- which the insights module reads for every dashboard request and review
-- page to work out what happened to findings afterwards (decision 0033).
-- Without it each read scans every review and decodes its JSON.
CREATE INDEX reviews_finished_pull ON reviews (lower(request->>'pull_repo'), (request->>'pull_number'))
    WHERE status IN ('done', 'failed');
