-- Batteries, readings and events (docs/adr/0003-storage.md). Times are UTC Unix ms.

CREATE TABLE batteries (
    id                INTEGER PRIMARY KEY,
    fingerprint       TEXT    NOT NULL UNIQUE CHECK (length(fingerprint) = 16),
    manufacturer      TEXT    CHECK (length(manufacturer) <= 128),
    device_name       TEXT    CHECK (length(device_name) <= 128),
    chemistry         TEXT    CHECK (length(chemistry) <= 16),
    relative          INTEGER NOT NULL CHECK (relative IN (0, 1)),
    designed_capacity INTEGER CHECK (designed_capacity > 0),
    first_seen_ms     INTEGER NOT NULL,
    last_seen_ms      INTEGER NOT NULL
) STRICT;

-- Capacities in mWh and rates in mW, or relative units when batteries.relative = 1.
-- NULL: the driver did not report the value.
CREATE TABLE samples (
    battery_id   INTEGER NOT NULL REFERENCES batteries (id),
    at_ms        INTEGER NOT NULL,
    trigger      TEXT    NOT NULL
                 CHECK (trigger IN ('start', 'wait', 'poll', 'resume', 'power_change')),
    power_online INTEGER NOT NULL CHECK (power_online IN (0, 1)),
    state        TEXT    NOT NULL
                 CHECK (state IN ('charging', 'discharging', 'plugged_not_charging', 'full',
                                  'unknown')),
    remaining    INTEGER CHECK (remaining BETWEEN 0 AND 4294967295),
    full_charged INTEGER CHECK (full_charged BETWEEN 1 AND 4294967295),
    rate         INTEGER CHECK (rate BETWEEN -2147483648 AND 2147483647),
    voltage_mv   INTEGER CHECK (voltage_mv BETWEEN 1 AND 4294967295),
    cycle_count  INTEGER CHECK (cycle_count BETWEEN 1 AND 4294967295),
    PRIMARY KEY (battery_id, at_ms)
) STRICT, WITHOUT ROWID;

CREATE TABLE events (
    id         INTEGER PRIMARY KEY,
    at_ms      INTEGER NOT NULL,
    kind       TEXT    NOT NULL
               CHECK (kind IN ('started', 'stopped', 'suspend', 'resume', 'on_ac', 'on_battery',
                               'saver_on', 'saver_off', 'battery_added', 'battery_removed',
                               'scheme_changed', 'samples_dropped')),
    battery_id INTEGER REFERENCES batteries (id),
    detail     TEXT    CHECK (length(detail) <= 64)
) STRICT;

CREATE INDEX events_by_time ON events (at_ms);
