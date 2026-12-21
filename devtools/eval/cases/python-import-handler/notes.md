# python-import-handler

A Python (Flask) import handler written with three planted bugs, recreated from the sample Python change of 2026-12-21: `collect_tags` has a mutable default argument, so tags pile up across items and requests; the request body is passed to `pickle.loads` (code execution for whoever can post); and a bare `except:` hides every error, a failed commit included.
