-- Fails while sealed keys are stored: disable encryption first is not supported.
DROP TABLE mioty_data_key;
ALTER TABLE mioty_device DROP CONSTRAINT mioty_device_network_key_check;
ALTER TABLE mioty_device DROP CONSTRAINT mioty_device_application_key_check;
ALTER TABLE mioty_device DROP CONSTRAINT mioty_device_session_key_check;
ALTER TABLE mioty_device ADD CONSTRAINT mioty_device_network_key_check CHECK (length(network_key) = 16);
ALTER TABLE mioty_device ADD CONSTRAINT mioty_device_application_key_check CHECK (length(application_key) IN (0, 16));
ALTER TABLE mioty_device ADD CONSTRAINT mioty_device_session_key_check CHECK (length(session_key) = 16);
