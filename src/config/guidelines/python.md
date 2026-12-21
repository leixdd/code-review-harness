<!-- Added for Python code. -->
- Mutable default arguments; names shadowed or rebound in a way that changes behaviour; bare `except:` or `except Exception` that hides failures.
- SQL, shell commands or file paths built with string formatting from input; `pickle`, `yaml.load` or `eval` on data that is not trusted.
- Files, connections and locks opened without `with`.
- Blocking calls inside `async` functions; coroutines never awaited.
- Timezone-naive datetimes compared with aware ones; floats used for money.
- Type hints that do not match what the function returns or accepts.
