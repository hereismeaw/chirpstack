-- mioty End Point keys may be stored sealed (AES-256-GCM, 49 bytes) under a
-- data key. Data keys are stored wrapped by the master key file of the server.
ALTER TABLE mioty_device DROP CONSTRAINT mioty_device_network_key_check;
ALTER TABLE mioty_device DROP CONSTRAINT mioty_device_application_key_check;
ALTER TABLE mioty_device DROP CONSTRAINT mioty_device_session_key_check;
ALTER TABLE mioty_device ADD CONSTRAINT mioty_device_network_key_check CHECK (length(network_key) IN (16, 49));
ALTER TABLE mioty_device ADD CONSTRAINT mioty_device_application_key_check CHECK (length(application_key) IN (0, 16, 49));
ALTER TABLE mioty_device ADD CONSTRAINT mioty_device_session_key_check CHECK (length(session_key) IN (16, 49));

CREATE TABLE mioty_data_key (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id > 0),
    wrapped_key BYTEA NOT NULL,
    master_key_fingerprint BYTEA NOT NULL,
    active BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL
);
CREATE UNIQUE INDEX mioty_data_key_one_active ON mioty_data_key (active) WHERE active;
