CREATE ROLE reader NOLOGIN;
CREATE ROLE authenticator LOGIN PASSWORD 'local-benchmark';
GRANT reader TO authenticator;
CREATE SCHEMA api;
CREATE TABLE api.items AS SELECT id, md5(id::text) AS value FROM generate_series(1,10000) AS id;
ALTER TABLE api.items ADD PRIMARY KEY (id);
GRANT USAGE ON SCHEMA api TO reader;
GRANT SELECT ON api.items TO reader;
ANALYZE api.items;
