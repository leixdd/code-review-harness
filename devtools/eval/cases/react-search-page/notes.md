# react-search-page

A React (Next.js client) search page written with three planted bugs, recreated from the sample Next.js change of 2026-12-21: the query parameter goes into `dangerouslySetInnerHTML` (XSS from a link), the fetching effect has no dependency list so every result sets state and fetches again (a loop), and the list is keyed by index.
