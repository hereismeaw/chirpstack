#!/usr/bin/env python3
"""Compare protobuf contracts against a Git ref; requires protoc and protobuf."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from google.protobuf import descriptor_pb2, descriptor_pool, message_factory

ROOT = Path(__file__).resolve().parents[2]


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def compile_set(root, output):
    sources = sorted(str(p.relative_to(root)) for p in root.rglob("*.proto"))
    subprocess.run(["protoc", f"-I{root}", "--include_imports",
                    f"--descriptor_set_out={output}", *sources], check=True, cwd=root)
    return descriptor_pb2.FileDescriptorSet.FromString(output.read_bytes())


def contracts(descriptors):
    messages, enums, methods = {}, {}, {}

    def visit(message, prefix):
        name = prefix + "." + message.name
        messages[name] = message
        for enum in message.enum_type:
            enums[name + "." + enum.name] = enum
        for nested in message.nested_type:
            visit(nested, name)

    for file in descriptors.file:
        for message in file.message_type:
            visit(message, file.package)
        for enum in file.enum_type:
            enums[file.package + "." + enum.name] = enum
        for service in file.service:
            for method in service.method:
                methods[f"{file.package}.{service.name}.{method.name}"] = method
    return messages, enums, methods


def check(old, new):
    old_messages, old_enums, old_methods = contracts(old)
    messages, enums, methods = contracts(new)
    errors = []
    fields = 0
    for name, before in old_messages.items():
        after = messages.get(name)
        if after is None:
            errors.append(f"Removed message: {name}")
            continue
        by_number = {f.number: f for f in after.field}
        for field in before.field:
            fields += 1
            actual = by_number.get(field.number)
            attrs = ("name", "type", "type_name", "label", "default_value", "json_name", "proto3_optional")
            if actual is None or any(getattr(field, a) != getattr(actual, a) for a in attrs):
                errors.append(f"Changed field: {name}.{field.name} ({field.number})")
                continue
            # Synthetic optional oneofs may be reordered as fields are added.
            group = lambda m, f: m.oneof_decl[f.oneof_index].name if f.HasField("oneof_index") else None
            if group(before, field) != group(after, actual):
                errors.append(f"Changed oneof: {name}.{field.name}")
        if before.options.map_entry != after.options.map_entry:
            errors.append(f"Changed map-entry semantics: {name}")
        for field in after.field:
            if any(r.start <= field.number < r.end for r in before.reserved_range) or field.name in before.reserved_name:
                errors.append(f"Reused reserved field: {name}.{field.name}")
    for name, before in old_enums.items():
        after = enums.get(name)
        if after is None or not {(v.name, v.number) for v in before.value} <= {(v.name, v.number) for v in after.value}:
            errors.append(f"Changed enum values: {name}")
    for name, before in old_methods.items():
        after = methods.get(name)
        attrs = ("input_type", "output_type", "client_streaming", "server_streaming")
        if after is None or any(getattr(before, a) != getattr(after, a) for a in attrs):
            errors.append(f"Changed RPC: {name}")
        elif before.options.SerializeToString() != after.options.SerializeToString():
            errors.append(f"Changed RPC options/HTTP mapping: {name}")
    assert not errors, "\n".join(errors)
    return dict(existing_messages=len(old_messages), existing_fields=fields,
                existing_enums=len(old_enums), existing_rpcs=len(old_methods))


def pool_for(descriptors):
    pool = descriptor_pool.DescriptorPool()
    pending = list(descriptors.file)
    while pending:
        remaining = []
        for file in pending:
            try:
                pool.Add(file)
            except TypeError:
                remaining.append(file)
        if len(remaining) == len(pending):
            raise AssertionError("Unresolved protobuf imports")
        pending = remaining
    return pool


def wire_checks(old, new):
    old_pool, new_pool = pool_for(old), pool_for(new)
    count = 0
    for name in ("api.Device", "api.DeviceProfile", "api.Gateway"):
        legacy = message_factory.GetMessageClass(old_pool.FindMessageTypeByName(name))()
        legacy.name = "Existing LoRaWAN inventory"
        current = message_factory.GetMessageClass(new_pool.FindMessageTypeByName(name))()
        current.ParseFromString(legacy.SerializeToString())
        field = {"api.Device": "device_type", "api.DeviceProfile": "protocol", "api.Gateway": "gateway_type"}[name]
        assert getattr(current, field) == 0
        assert current.name == legacy.name
        count += 1
    for name, field in (("api.ListDevicesRequest", "device_type"), ("api.ListGatewaysRequest", "gateway_type")):
        cls = message_factory.GetMessageClass(new_pool.FindMessageTypeByName(name))
        absent = cls()
        assert not absent.HasField(field)
        setattr(absent, field, 0)
        decoded = cls.FromString(absent.SerializeToString())
        assert decoded.HasField(field) and getattr(decoded, field) == 0
        count += 1
    config = message_factory.GetMessageClass(new_pool.FindMessageTypeByName("api.MiotyRfConfig"))()
    assert not config.tx_enabled and not config.HasField("conducted_power_mdbm")
    config.conducted_power_mdbm = 0
    assert config.HasField("conducted_power_mdbm")
    return count + 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="upstream/master")
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="mioty-api-compat-") as work:
        work = Path(work)
        baseline = work / "baseline"
        baseline.mkdir()
        paths = git("ls-tree", "-r", "--name-only", args.base, "api/proto").decode().splitlines()
        for path in paths:
            if path.endswith(".proto"):
                target = baseline / Path(path).relative_to("api/proto")
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(git("show", f"{args.base}:{path}"))
        old = compile_set(baseline, work / "old.pb")
        current_root = ROOT / "api/proto"
        new = compile_set(current_root, work / "new.pb")
        report = check(old, new)
        report["wire_checks"] = wire_checks(old, new)
        copies = 0
        for source in current_root.rglob("*.proto"):
            relative = source.relative_to(current_root)
            if relative.parts[0] == "google":
                continue
            copy = ROOT / "api/rust/proto/chirpstack" / relative
            assert copy.read_text() == source.read_text(), f"Stale Rust proto: {relative}"
            copies += 1
        report.update(passed=True, base=git("rev-parse", args.base).decode().strip(), synchronized_rust_protos=copies)
        result = json.dumps(report, indent=2) + "\n"
        print(result, end="")
        if args.report:
            args.report.write_text(result)


if __name__ == "__main__":
    main()
