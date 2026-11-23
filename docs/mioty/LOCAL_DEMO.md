# Disposable Docker mioty demo

The demo exposes one **ChirpStack Demo** tenant and one **Demo Application** for
LoRaWAN and mioty together. Gateway/device lists contain both protocol types.
LoRaWAN entries are labeled inventory examples with no connected radio. The
mioty Base Station simulator sends authenticated uplinks every five seconds.
Temporary authorization-test tenants are removed before the UI is exposed.

The isolated container runs SQLite, Redis, Mosquitto, ChirpStack and a TLS network
peer. It does not connect to an existing deployment or transmit RF. Ports are
published only on loopback. Login is **admin / admin**.

## Build and start

Use the repository's API/UI dependency setup first. On Windows with WSL and
Docker Desktop in Linux-container mode:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/mioty/Start-Demo.ps1
docker compose -f compose.mioty-demo.yml ps
```

On Linux, build the UI, prepare the bundle, then start Compose:

```sh
make build-ui
bash tools/mioty/docker/prepare.sh
docker compose -f compose.mioty-demo.yml up -d --build
```

The helper currently selects Rust 1.98.1 explicitly; it does not change the
repository toolchain pin. Build tools, Python dependencies and generated API
clients are prerequisites. The ignored `.mioty-demo/context` contains the binary,
API protos and fixture scripts, not source trees or host credentials.

Wait for `healthy` or `demo_ready` (startup exercises lease recovery and takes
about two minutes). Open <http://127.0.0.1:8080/>. MQTT is on localhost:1884.
After source changes, rebuild; restarting alone continues to use the old image.

## Inspect and verify

```sh
docker compose -f compose.mioty-demo.yml exec -T demo cat /data/current.json
docker compose -f compose.mioty-demo.yml exec -T demo /opt/venv/bin/python tools/mioty/docker_smoke.py
```

The manifest includes current tenant/application/device IDs and RF/event paths.
The eight smoke checks cover HTTP assets, login, one tenant with both protocols
in shared inventory, write-only endpoint keys, RF policy, Service Center status,
Live Events and two consecutive decoded MQTT uplinks.

The RF policy starts receive-only. The UI can save transmit-enabled when the
server reports support with no blockers. Neither mode retunes hardware. Service
Center shows the answering listener and tenant sessions; Events show mioty
packet counters and decoded payloads. MQTT topic:
`application/+/device/+/event/up` (MQTT v5, no credentials in this local fixture).

## Lifetime

Each container start creates a fresh fixture with new IDs and credentials.
UI edits are not restored on restart. Previous files/logs remain in the dedicated
`demo-data` volume for inspection, not as a supported recovery mechanism.
The simulator reconnects after session loss; changed certificates or keys require
restarting the disposable fixture. Additional endpoints need their own peer.

```sh
docker compose -f compose.mioty-demo.yml down
```

Host ports can be overridden using `MIOTY_DEMO_HTTP_PORT` and
`MIOTY_DEMO_MQTT_PORT`. Keep the demo accounts and anonymous MQTT isolated.
