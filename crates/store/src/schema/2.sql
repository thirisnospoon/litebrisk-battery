-- Programs' processor and graphics time on battery (docs/adr/0004-app-usage.md).
-- program: an executable file name, or '*others' / '*system'.

CREATE TABLE app_usage (
    at_ms   INTEGER NOT NULL,
    span_ms INTEGER NOT NULL CHECK (span_ms BETWEEN 1 AND 4294967295),
    program TEXT    NOT NULL CHECK (length(program) BETWEEN 1 AND 64),
    cpu_ms  INTEGER NOT NULL CHECK (cpu_ms BETWEEN 0 AND 4294967295),
    gpu_ms  INTEGER CHECK (gpu_ms BETWEEN 0 AND 4294967295),
    PRIMARY KEY (at_ms, program)
) STRICT, WITHOUT ROWID;

-- Programs the user asked not to be told about.
CREATE TABLE ignored_programs (
    program TEXT PRIMARY KEY CHECK (length(program) BETWEEN 1 AND 64)
) STRICT, WITHOUT ROWID;

-- When the user was last told about each program, so a restart does not repeat it.
CREATE TABLE notified_programs (
    program TEXT PRIMARY KEY CHECK (length(program) BETWEEN 1 AND 64),
    at_ms   INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
