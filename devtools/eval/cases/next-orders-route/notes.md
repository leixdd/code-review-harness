# next-orders-route

A Next.js route handler written with three planted bugs, recreated from the two-file Next.js change of the first real Novita run (2026-12-21): the new DELETE builds its SQL from the route parameter, deletes the order's items without awaiting the query (the order can go first and the error is lost), and checks no session or ownership while GET and PATCH beside it do.
