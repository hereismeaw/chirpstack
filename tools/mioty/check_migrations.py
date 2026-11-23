#!/usr/bin/env python3
"""Upgrade populated upstream schemas and roll back mioty migrations in fresh DBs.

SQLite uses a temporary file. PostgreSQL creates and drops a uniquely named DB;
the configured server must be an isolated development/test server.
"""
import argparse
import getpass
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import uuid

ROOT = Path(__file__).resolve().parents[2]
TENANT = "52f14cd4-c6f1-4fbd-8f87-4025e1d49242"
APP = "11111111-1111-4111-8111-111111111111"
PROFILE = "22222222-2222-4222-8222-222222222222"
QUEUE = "33333333-3333-4333-8333-333333333333"
EVENT = "44444444-4444-4444-8444-444444444444"


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT).decode()


class Database:
    def __init__(self, backend, work, args):
        self.backend = backend
        self.created = False
        if backend == "sqlite":
            self.conn = sqlite3.connect(work / "upgrade.sqlite")
            self.conn.row_factory = sqlite3.Row
            self.conn.execute("PRAGMA foreign_keys=ON")
        else:
            self.name = "mioty_compat_" + uuid.uuid4().hex
            self.options = ["-h", args.pg_host, "-p", str(args.pg_port), "-U", args.pg_user]
            subprocess.run(["createdb", *self.options, self.name], check=True)
            self.created = True
            try:
                self.execute("CREATE EXTENSION IF NOT EXISTS pg_trgm;")
            except Exception:
                self.close()
                raise

    def pg(self, sql):
        result = subprocess.run(["psql", *self.options, "-d", self.name, "-X", "-qAt",
                                 "-v", "ON_ERROR_STOP=1", "-v", "VERBOSITY=verbose"], input=sql, text=True, capture_output=True,
                                env={**os.environ, "PGOPTIONS": "-c client_min_messages=warning"})
        if result.returncode:
            raise RuntimeError(result.stderr.strip())
        return result.stdout.strip()

    def execute(self, sql):
        if self.backend == "sqlite":
            self.conn.executescript(sql)
        else:
            self.pg(sql)

    def rows(self, sql):
        if self.backend == "sqlite":
            rows = [dict(row) for row in self.conn.execute(sql)]
            return [{k: v.hex() if isinstance(v, bytes) else v for k, v in row.items()} for row in rows]
        return json.loads(self.pg(f"SELECT coalesce(json_agg(t), '[]'::json) FROM ({sql}) t;"))

    def columns(self, table):
        if self.backend == "sqlite":
            return [(r["name"], r["type"], bool(r["notnull"] or r["pk"]), r["dflt_value"])
                    for r in self.rows(f'PRAGMA table_info("{table}")')]
        return [(r["column_name"], r["data_type"], r["is_nullable"] == "NO", r["column_default"])
                for r in self.rows("SELECT column_name, data_type, is_nullable, column_default "
                                   f"FROM information_schema.columns WHERE table_schema='public' AND table_name='{table}' ORDER BY ordinal_position")]

    def blob(self, value):
        return f"X'{value}'" if self.backend == "sqlite" else f"decode('{value}', 'hex')"

    def seed(self, table, overrides):
        # Fill required legacy columns using their schema types; supply identity,
        # foreign keys and meaningful LoRaWAN state explicitly at call sites.
        values = dict(overrides)
        for name, kind, required, default in self.columns(table):
            if name in values or not required or default is not None:
                continue
            kind = kind.lower()
            if "time" in kind or "date" in kind:
                value = "'2026-01-01 00:00:00+00'"
            elif kind in ("blob", "bytea"):
                value = self.blob("00" * 16)
            elif any(t in kind for t in ("int", "numeric", "real", "double", "decimal")):
                value = "0"
            elif kind == "boolean":
                value = "FALSE"
            elif kind == "array":
                value = "'{}'"
            elif kind in ("json", "jsonb") or name in ("tags", "variables", "dev_nonces"):
                value = "'{}'"
            else:
                value = "''"
            values[name] = value
        self.execute(f'INSERT INTO "{table}" ({", ".join(values)}) VALUES ({", ".join(values.values())});')

    def rejects(self, sql):
        try:
            self.execute(sql)
        except (sqlite3.IntegrityError, RuntimeError) as error:
            if self.backend == "sqlite":
                self.conn.rollback()
                assert "CHECK constraint failed" in str(error), str(error)
            else:
                assert "23514" in str(error) or "22003" in str(error), str(error)
            return
        raise AssertionError(f"Constraint accepted invalid value: {sql}")

    def close(self):
        if self.backend == "sqlite":
            self.conn.close()
        elif self.created:
            subprocess.run(["dropdb", *self.options, self.name], check=True)


def verify(db, backend, base):
    prefix = f"chirpstack/migrations_{backend}"
    baseline = sorted(p for p in git("ls-tree", "-r", "--name-only", base, prefix).splitlines() if p.endswith("/up.sql"))
    for path in baseline:
        sql = git("show", f"{base}:{path}")
        assert (ROOT / path).read_text() == sql, f"Modified upstream migration: {path}"
        db.execute("BEGIN;\n" + sql + "\nCOMMIT;")
    b = db.blob
    dev_eui, gateway_id = b("0102030405060708"), b("0807060504030201")
    if not db.rows(f"SELECT id FROM tenant WHERE id='{TENANT}'"):
        db.seed("tenant", dict(id=f"'{TENANT}'", name="'Legacy tenant'"))
    db.seed("application", dict(id=f"'{APP}'", tenant_id=f"'{TENANT}'", name="'Legacy application'"))
    db.seed("device_profile", dict(id=f"'{PROFILE}'", tenant_id=f"'{TENANT}'", name="'Legacy LoRaWAN profile'",
                                  region="'EU868'", mac_version="'1.0.3'", reg_params_revision="'A'",
                                  adr_algorithm_id="'default'", payload_codec_runtime="'NONE'"))
    db.seed("gateway", dict(gateway_id=gateway_id, tenant_id=f"'{TENANT}'", name="'Legacy LoRaWAN gateway'"))
    db.seed("device", dict(dev_eui=dev_eui, application_id=f"'{APP}'", device_profile_id=f"'{PROFILE}'",
                          name="'Legacy LoRaWAN device'", enabled_class="'A'", device_session=b("010203")))
    db.seed("device_keys", dict(dev_eui=dev_eui, nwk_key=b("01" * 16), app_key=b("02" * 16)))
    db.seed("device_queue_item", dict(id=f"'{QUEUE}'", dev_eui=dev_eui, f_port="10", data=b("cafeba"), f_cnt_down="42"))
    tables = ("tenant", "application", "device_profile", "gateway", "device", "device_keys", "device_queue_item")
    snapshots = {table: db.rows(f'SELECT * FROM "{table}"') for table in tables}
    columns = {table: [c[0] for c in db.columns(table)] for table in tables}
    additions = sorted(p for p in (ROOT / prefix).glob("*/up.sql") if p.relative_to(ROOT).as_posix() not in baseline)
    assert len(additions) == 5, "Review new migrations and update compatibility coverage"
    delivery_rows = None
    for path in additions:
        db.execute("BEGIN;\n" + path.read_text() + "\nCOMMIT;")
        if path.parent.name.endswith("add_mioty"):
            db.seed("mioty_event", dict(id=f"'{EVENT}'", application_id=f"'{APP}'", payload=b("7b7d"), variables="'{}'"))
            delivery_rows = db.rows("SELECT * FROM mioty_event")
        if path.parent.name.endswith("mioty_delivery"):
            row = db.rows("SELECT * FROM mioty_event")[0]
            assert row["kind"] == "uplink" and row["rx_key"] is None
            db.rejects("UPDATE mioty_event SET kind='unknown'")
            db.execute("BEGIN;\n" + path.with_name("down.sql").read_text() + "\nCOMMIT;")
            assert db.rows("SELECT * FROM mioty_event") == delivery_rows
            db.execute("BEGIN;\n" + path.read_text() + "\nCOMMIT;")
    for table in tables:
        selected = ", ".join('"' + c + '"' for c in columns[table])
        assert db.rows(f'SELECT {selected} FROM "{table}"') == snapshots[table], f"Legacy data changed: {table}"
    for table, field in (("gateway", "gateway_type"), ("device", "device_type"), ("device_profile", "protocol")):
        assert db.rows(f"SELECT {field} FROM {table}")[0][field] == 0
        for invalid in (-1, 2, 65536):
            db.rejects(f"UPDATE {table} SET {field}={invalid}")
        db.execute(f"UPDATE {table} SET {field}=1;")
        assert db.rows(f"SELECT {field} FROM {table}")[0][field] == 1
        db.execute(f"UPDATE {table} SET {field}=0;")
    for path in reversed(additions):
        db.execute("BEGIN;\n" + path.with_name("down.sql").read_text() + "\nCOMMIT;")
    for table in tables:
        assert [c[0] for c in db.columns(table)] == columns[table]
        assert db.rows(f'SELECT * FROM "{table}"') == snapshots[table], f"Rollback changed legacy data: {table}"
    for path in additions:
        db.execute("BEGIN;\n" + path.read_text() + "\nCOMMIT;")
    return dict(passed=True, baseline_migrations=len(baseline), added_migrations=len(additions),
                preserved_legacy_tables=list(tables), checked="upgrade, defaults, enum constraints, outbox compatibility, rollback, reapply")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="upstream/master")
    parser.add_argument("--backend", choices=("sqlite", "postgres", "both"), default="sqlite")
    parser.add_argument("--pg-host", default="127.0.0.1")
    parser.add_argument("--pg-port", type=int, default=15432)
    parser.add_argument("--pg-user", default=os.environ.get("PGUSER") or getpass.getuser())
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    report = {"base": git("rev-parse", args.base).strip()}
    with tempfile.TemporaryDirectory(prefix="mioty-migration-compat-") as work:
        for backend in ("sqlite", "postgres") if args.backend == "both" else (args.backend,):
            db = Database(backend, Path(work), args)
            try:
                report[backend] = verify(db, backend, args.base)
            finally:
                db.close()
    text = json.dumps(report, indent=2) + "\n"
    print(text, end="")
    if args.report:
        args.report.write_text(text)


if __name__ == "__main__":
    main()
