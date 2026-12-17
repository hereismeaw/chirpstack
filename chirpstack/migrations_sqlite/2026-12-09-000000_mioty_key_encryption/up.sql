-- Foreign keys are disabled while migrations run, so the rebuild keeps
-- mioty_downlink rows.
CREATE TABLE mioty_device_new (
    dev_eui BLOB PRIMARY KEY NOT NULL REFERENCES device(dev_eui) ON DELETE CASCADE,
    ep_class TEXT NOT NULL CHECK (ep_class IN ('A', 'Z')),
    short_address INTEGER NOT NULL CHECK (short_address BETWEEN 0 AND 65535),
    network_key BLOB NOT NULL CHECK (length(network_key) IN (16, 49)),
    application_key BLOB NOT NULL CHECK (length(application_key) IN (0, 16, 49)),
    session_key BLOB NOT NULL CHECK (length(session_key) IN (16, 49)),
    application_crypto SMALLINT NOT NULL DEFAULT 0 CHECK (application_crypto IN (0, 1, 17)),
    session_context BLOB NOT NULL,
    attach_counter BIGINT NOT NULL DEFAULT -1,
    last_packet_counter BIGINT NOT NULL DEFAULT -1,
    last_downlink_counter BIGINT NOT NULL DEFAULT -1,
    pre_attach BOOLEAN NOT NULL DEFAULT FALSE,
    attached BOOLEAN NOT NULL DEFAULT FALSE,
    radio_flags SMALLINT NOT NULL DEFAULT 0,
    serving_gateway BLOB REFERENCES gateway(gateway_id) ON DELETE SET NULL
);
INSERT INTO mioty_device_new SELECT * FROM mioty_device;
DROP TABLE mioty_device;
ALTER TABLE mioty_device_new RENAME TO mioty_device;

CREATE TABLE mioty_data_key (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id > 0),
    wrapped_key BLOB NOT NULL,
    master_key_fingerprint BLOB NOT NULL,
    active BOOLEAN NOT NULL DEFAULT FALSE,
    created_at DATETIME NOT NULL
);
CREATE UNIQUE INDEX mioty_data_key_one_active ON mioty_data_key (active) WHERE active;
