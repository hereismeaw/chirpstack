# Handover: Native Mioty support in ChirpStack

## เข้ารหัส key ของ mioty ใน DB — 9 ธันวาคม 2026 (ตรวจแล้ว)

สถานะ: เขียนครบทั้ง backend, API และ UI แล้ว และตรวจบน Rust 1.100.1 แล้ว
- รอบ clippy ก่อนหน้าคอมไพล์ไม่ผ่าน (E0373: closure alias `dyn Fn + Sync` ถูกตีความเป็น `'static`) แก้แล้วโดยเพิ่ม lifetime `RewriteFn<'a>`/`ResealFn<'a>`/`RewrapFn<'a>` และ build ซ้ำผ่าน
- เทส Postgres พัง 3 ตัวตอน `reset_db` ย้อน migration: เทสใช้ฐานเดียวกัน และ down migration คืน check 16 ไบต์ไม่ได้ถ้ายังมี key ที่ปิดผนึก (49 ไบต์) แก้โดยให้ `reset_db` ลบแถวที่ปิดผนึกก่อนย้อน สคีมาจริงยังปฏิเสธการย้อนถ้า ciphertext ค้างอยู่
- UI: test ใหม่ + Menu test ผ่าน (12/12), `tsc` ผ่าน, eslint ของไฟล์ที่แก้ผ่าน (eslint บน Windows ฟ้อง `set-state-in-effect` ใน `Menu.tsx` บรรทัด ~290 ซึ่งมีอยู่แล้วใน HEAD ไม่ได้มาจากงานนี้)
- ผลตรวจรอบนี้ (WSL, Rust 1.100.1): fmt ผ่าน, clippy sqlite/postgres 0 error (warning 14 = dead code ของ upstream), SQLite 298/298, PostgreSQL 297/297, lrwn 174, lrwn-filters 3, backend 6 ยังไม่ได้ commit
- ข้อความ `hstore.so: undefined symbol` ตอน `create extension` ใน PG test DB เคยเกิดตอนรอบที่ผ่าน 293/293 เหมือนกัน (ไม่ได้ทำให้ test fail)

การออกแบบ (envelope encryption):
- **master key** = ไฟล์บน server ตาม `mioty.master_key_file` (hex 32 bytes, mode 0600)
  - ถ้าไฟล์ไม่มีและ DB ยังไม่มี key ที่เข้ารหัส → สร้างให้ใหม่ พร้อม log เตือนให้ backup
  - ถ้า DB มี key เข้ารหัสอยู่แล้วแต่ไม่มีไฟล์ หรือ key ไม่ตรง → ไม่ยอม start
  - ถ้าตั้งค่าเป็นค่าว่าง → เก็บแบบ plaintext (พฤติกรรมเดิม) และ log เตือน; แต่ถ้า DB มี key เข้ารหัสอยู่แล้ว → error
- **data key** = ตาราง `mioty_data_key` (wrap ด้วย master key โดยใช้ AES-256-GCM, AAD = id) มี active ได้ทีละตัว (unique index)
- **ค่าที่เก็บใน column** `mioty_device.{network,application,session}_key`: `0x01 | data key id (u32 BE) | nonce 12 | ct 16 | tag 16` = 49 bytes, AES-256-GCM, AAD = `"mioty" | dev_eui | column` (สลับค่าข้ามอุปกรณ์หรือข้าม column ไม่ได้)
  - ค่าแบบเดิม 16 bytes ยังอ่านได้ และตอน startup จะเข้ารหัสให้อัตโนมัติ (`seal_plaintext_keys`)
  - `session_context` ไม่ได้เข้ารหัส (เป็น nonce/signature ไม่ใช่ความลับ)
- migration `2026-12-09-000000_mioty_key_encryption`:
  - PostgreSQL: เปลี่ยน CHECK ให้ยอมรับความยาว 16/49 (application 0/16/49) และสร้าง `mioty_data_key`
  - SQLite: rebuild `mioty_device` (migration รันโดยปิด FK อยู่แล้ว จึงไม่ cascade ลบ `mioty_downlink`)
  - down migration จะ fail ถ้ายังมี key ที่เข้ารหัสอยู่ (ตั้งใจ) เทสลบแถวที่ปิดผนึกก่อนย้อนใน `storage::reset_db`
- ฝั่ง storage:
  - `storage/mioty.rs` แยก `EndpointRow` (ข้อมูลดิบใน DB) ออกจาก `Endpoint` (key แบบ plain)
  - guard เดิมที่ filter ด้วย `session_key`/`application_key` ใน SQL ของ `accept_event_with_lease`/`reserve_downlink_with_lease` เปลี่ยนเป็น `keys_unchanged()`: lock แถว (FOR UPDATE บน PG) → decrypt → เทียบ plain key ใน transaction
    - เหตุผล: หลัง rotate data key ค่า ciphertext จะเปลี่ยนแต่ key จริงเท่าเดิม
    - ใน transaction ใช้ `open_cached` เท่านั้น (SQLite test ใช้ pool เดียว ถ้าดึง connection ใหม่จะ deadlock)
- `mioty/keyring.rs`:
  - `seal`, `open` (ถ้าเจอ data key id ที่ไม่รู้จัก → reload จาก DB), `open_cached`
  - `setup` ถูกเรียกใน `mioty::setup` ก่อน `server::start`
  - refresh ทุก 60 วินาที
  - `rotate_master`: เขียน `<file>.new` → rewrap ใน transaction → copy ไฟล์เก่าเป็น `<file>.<time>.bak` → rename ทับ; ถ้า crash กลางทาง startup/refresh จะ promote `.new` ให้
  - `rotate_data_key`: re-encrypt ทุกแถวใน transaction เดียว เก็บ data key ตัวก่อนหน้าไว้ให้ instance อื่นที่ยังไม่ reload อ่านได้ และลบตัวที่เก่ากว่านั้น
  - `export_master`
- API (GatewayService, global admin เท่านั้น):
  - `GetMiotyKeyStatus` (`GET /api/mioty/keys`)
  - `RotateMiotyMasterKey`
  - `ExportMiotyMasterKey` (log warn พร้อม subject)
  - `RotateMiotyDataKey`
  - proto ทั้งสองชุด (`api/proto` และ `api/rust/proto`) เหมือนกัน; regenerate Go และ grpc-web แล้ว
- UI: หน้า `/mioty/keys` "mioty Key Management" (เมนู System, admin เท่านั้น)
  - แสดง fingerprint, จำนวน End Point ที่ยังไม่เข้ารหัส / ยังอยู่บน data key ตัวเก่า
  - ปุ่ม Back up (แสดงหลังกด confirm, copy ได้, ดาวน์โหลดเป็นไฟล์ได้), Rotate master, Rotate data key
- test ที่เพิ่ม:
  - `keyring::test::*`: round-trip, ผูกกับ column/EUI, ตรวจจับการแก้ไขข้อมูล, wrap, ไฟล์ 0600
  - `storage::mioty::tests::keys_are_encrypted_at_rest_and_rotated`: เปิดใช้บน DB เดิม, uplink ที่โหลดไว้ก่อนเข้ารหัส, rotate ทั้งสองแบบ, update, restart, ใช้ไฟล์ผิด/ไม่มีไฟล์/ไม่ตั้งค่า แล้ว restore จาก export
  - `MiotyKeyManagement.test.tsx` (4 test) และ Menu test
- ข้อจำกัดที่ควรรู้:
  - กรณีมีหลาย instance: หลัง rotate master ต้อง copy ไฟล์ key ใหม่ไปทุกเครื่องเอง ระหว่างนั้น instance อื่นยังใช้ data key ที่โหลดไว้ได้ แต่จะ restart ไม่ได้จนกว่าจะได้ไฟล์ใหม่
  - ค่าในฐานข้อมูลที่ backup ไว้ก่อน rotate ยังเปิดได้ด้วย master key เก่า (ไฟล์ `.bak`)
  - key ของ LoRaWAN (`device_keys`) ยังเป็น plaintext เหมือนเดิม (อยู่นอกขอบเขตงานนี้)

ไฟล์หลัก: `chirpstack/src/mioty/keyring.rs`, `chirpstack/src/storage/mioty_key.rs`, `chirpstack/src/storage/mioty.rs`, `migrations_*/2026-12-09-000000_mioty_key_encryption`, `api/proto/api/gateway.proto`, `ui/src/views/mioty/MiotyKeyManagement.tsx`

หาบั๊ก (แก้แล้ว 9 ธันวาคม 2026):
- outbox เก็บจำนวนครั้งที่ส่งไม่สำเร็จใน `mioty_event.attempts` และทิ้ง event หลังครบ 8 ครั้ง (metric `result="dead"`) event ที่แก้ payload ได้ยังส่งได้ในครั้งถัดไป
- ตอนส่ง uplink อ่าน Redis แล้วเขียน `rx_info` ที่รวมทุก gateway กลับลงแถว event ก่อนเรียก integration คีย์ Redis อยู่อย่างน้อย 90 วินาที และยาวขึ้นตาม `deduplication_delay` ถ้าคีย์หมดอายุก่อนอ่านครั้งแรก ยังใช้ `rx_info` ที่อยู่ใน payload
- mesh `handle_events` log error ของ event ที่พัง แล้วทำ event ที่เหลือใน batch ต่อ

## เก็บงาน + dist opt-level 3 + fuzz — 8–9 ธันวาคม 2026 (ทำระหว่างผู้ใช้นอน)

- ลบ dependency ที่ไม่ได้ใช้: `async-recursion`, `serde_yaml`, `tokio-executor-trait`, `tokio-reactor-trait`
- test mutex (`test::prepare`) เปลี่ยนเป็น `tokio::sync::Mutex`: แก้ `await_holding_lock` ~160 จุด และ test ที่ fail ตัวเดียวไม่ทำให้ ~116 ตัวอื่น fail ตาม (PoisonError) อีก
- clippy: `cargo clippy --fix` + แก้มือ (`if let` แทน unwrap หลัง is_some ใน downlink/roaming, backend/roaming, mqtt, integration, internal; ลบ needless `..Default::default()` 23 จุด); เหลือ 14 warnings = dead code ของ upstream (จงใจไม่ลบเพื่อไม่ให้ merge upstream ชน)
- ระวัง: ระหว่างแก้ `api/internal.rs` (GetDevicesSummary/GetGatewaysSummary) เคยตัด branch `ValidateIsAdmin` หลุด — แก้คืนแล้ว และเพิ่ม test `test_summaries_require_admin_without_tenant` กันไว้
- mioty: เพิ่ม `fuzz_frames_never_panic` (seeded, 20,000 เคส: random/bit-flip/truncate/splice ทั้ง JSON และ MessagePack) — ไม่พบ panic; metrics TLS/session/delivery มีอยู่แล้ว (`mioty_bssci_connections`, `mioty_bssci_sessions_ended`, `mioty_event_delivery`)
- ขนาด binary (x86_64, sqlite, stripped): z 48.2 MB, opt-level 3 59.4 MB (+23%), gzip 15.1→19.4 MB
- `make dist`/`release-amd64`: amd64 + arm64 ใช้ `--config profile.release.opt-level=3` (binary ยังอยู่ `target/<triple>/release` → deb/rpm/Dockerfile/CI ไม่ต้องแก้); armv7 ยังเป็น z; targets CPU-specific ใช้ `--config target.<triple>.rustflags` แทน env (ตรวจแล้วว่ามีผลจริงกับ cargo 1.100; ยังไม่ได้รัน `cross` เพราะ Docker ไม่ได้เปิด)
- ผลตรวจ: SQLite 294/294, PostgreSQL 293/293, lrwn 174, lrwn-filters/backend ผ่าน, fmt ผ่าน, clippy 0 error
- ไม่ได้ทำ (ต้องการการตัดสินใจ/งานจริง): simd-json, PGO, load test, เข้ารหัส key ของ mioty ใน DB, ตั้งเวลาเช็ก PR upstream; ยังไม่ได้ commit

## Gateway Mesh (relay gateway) — 8 ธันวาคม 2026

- เดิม server ใช้ heartbeat แค่อัปเดต `last_seen_at`; relay path/RSSI/SNR และ proprietary events ถูกทิ้ง และไม่มีทางส่ง mesh command
- ตรวจกับซอร์สจริงของ chirpstack-gateway-mesh v4.1.4 และ chirpstack-mqtt-forwarder: command ไปที่ topic `gateway/<border>/command/mesh` (`gw::MeshCommand`), proprietary type 128–255, payload ≤ 255 bytes; uplink ที่ผ่าน mesh มี metadata `relay_id`/`hop_count`
- เพิ่ม: `storage/relay_mesh.rs` (Redis: heartbeat ล่าสุด + event stream ~100 รายการ, TTL 7 วัน, ลบเมื่อลบ relay); `uplink/mesh.rs` เก็บ path/proprietary events, สร้าง relay พร้อม region (bug เดิมไม่ใส่ region ตอนสร้าง), metrics `gateway_mesh_heartbeat_count`, `gateway_mesh_proprietary_event_count`, `gateway_mesh_relayed_uplink_count`
- API (เพิ่มอย่างเดียว): `GetRelayGatewayResponse.mesh_state`, `SendRelayGatewayCommand`, `ListRelayGatewayEvents`; GatewayBackend มี `send_mesh_command`; lrwn `DevAddr` มี `Deserialize`
- UI: แท็บ Mesh ในหน้า relay gateway (path, ส่ง command แบบ HEX, ตาราง events)
- regenerate Go (`api/go/api/gateway*.pb.go`, protoc 3.19.1 จาก grpc-tools + plugins ใน `.mioty-pr/bin`) และ grpc-web (gitignored)
- ผลตรวจ: SQLite 292/292, PostgreSQL 291/291, lrwn 174, UI 114/114 + type-check/lint/build ผ่าน; ยังไม่ได้ทดสอบกับ Gateway Mesh จริง

## Rust 1.100.1 + upstream PRs + CPU builds — 8 ธันวาคม 2026

- ผู้ใช้ตัดสินใจ: ใช้ Rust ล่าสุด ไม่ต้องรักษาความเข้ากันได้กับ toolchain ของ upstream; `rust-toolchain.toml` = 1.100.1, `rust-version = "1.100"` ใน workspace
- merge `upstream/master` (4.20.2, รวม security fixes auth/tenant/fuota และ sqlite bundled) แบบ `--no-commit` — ยังไม่ commit
- นำ PR upstream ที่ยังเปิดอยู่เข้ามา: #1085 (config `$NAME`), #1084 (gateway downlink_priority), #1077 (dedup TTL / frame log), #1036 (join-accept ซ้ำผ่าน relay), #1095 (ACK ที่ uplink แรก), #1067 (OIDC back-channel logout, opt-in); ปรับ test ของ #1067 ให้เข้ากับ rsa 0.10 / jsonwebtoken 12 และย้าย test ของ #1077 ไป `mod dedup_test`
- ไม่ได้นำเข้า: #1091 (catalog API ใหญ่), #1020 (mTLS, ผู้เขียนบอกยังทดสอบไม่ครบ), #1083 (มี responsive UI แล้ว), #578 (เก่า)
- CPU: เพิ่ม `[profile.release-perf]` (opt-level 3) และ make targets `release-native`, `release-amd64-v3`, `release-amd64-v4`, `release-arm64-cpu`; `dist` ยังเป็น baseline; log CPU features ตอนเริ่ม (`helpers/cpu.rs`)
- benchmark (i9-12900H): opt-level z→3 เร็วขึ้น 2–4x; v3+AES-NI ทำ CMAC 2x; `+sha` ร่วมกับ AVX2 ตอน compile ทำ sha2 ช้าลง ~90x จึงใส่ `-sha` ใน release-native; v4 SIGILL บน Alder Lake
- ผลตรวจ Rust 1.100.1: SQLite 288/288, PostgreSQL 287/287, lrwn 173, lrwn-filters 3, backend 6; fmt ผ่าน; clippy 0 error (warnings ส่วนใหญ่เป็น `await_holding_lock` ใน test ของ upstream)

## ข้อ 2 (upstream SQLite transaction) — 23 พฤศจิกายน 2026

- branch มี upstream/master ล่าสุด (`3f8dad84`) แล้ว รวม commit `62b1eb99` (#1065, `write_transaction!` / BEGIN IMMEDIATE); `git log` ไม่มี upstream commit ค้าง
- storage ของ mioty (`mioty.rs`, `mioty_rf.rs`, `mioty_session.rs`, device/gateway) ใช้ `write_transaction!` ครบ; `.transaction(` ที่เหลือเป็นโค้ด upstream เดิมทั้งหมด
- ตรวจบน WSL ด้วย Rust 1.89.0 (pinned) + env แบบ CI `RUST_MIN_STACK=8388608 TZ=UTC`: SQLite `cargo test` 279/279 ผ่าน, `fmt --check` ผ่าน, `clippy --no-deps` ผ่าน (มี warning เดิม); log อยู่ที่ `~/chirpstack-validation/item2-*.log`
- หมายเหตุ: ถ้าไม่ตั้ง `RUST_MIN_STACK` test `mioty::wire::...deeply_nested_payloads...` จะ stack overflow และไม่ตั้ง `TZ=UTC` `codec::js::test_decode` จะ fail — เป็นเรื่อง env ไม่ใช่ bug
- ยังเหลือของข้อ 3: PostgreSQL บน 1.89.0 และรันใน nix-shell จริง

## เตรียม upstream PR ข้อ 4/5/6 — 12 พฤศจิกายน 2026

- จัดเอกสารหลักใหม่เป็นภาษาอังกฤษสำหรับผู้ใช้/reviewer; handover, session history, JSON reports เก่า และภาพเดโม 14 ไฟล์ยังเก็บไว้ใน workspace แต่ถูกแยกออกจาก export
- `tools/mioty/prepare_pr.py` export 5 review patches ไป `.mioty-pr/review` พร้อม manifest, ตรวจ apply ตามลำดับกับ merge-base และตรวจว่า index จริงไม่เปลี่ยน ไม่มี commit/push
- เพิ่ม `check_api_compat.py`: ตรวจ descriptors เดิม 448 messages / 1536 fields / 43 enums / 157 RPCs, 6 wire cases, 18 Rust copies ผ่าน; negative controls 6 แบบถูกปฏิเสธ
- เพิ่ม `check_migrations.py`: populated upstream SQLite (14 migrations) / PostgreSQL (31 migrations) + 5 migrations ใหม่ ผ่าน upgrade/defaults/constraints/outbox/rollback/reapply โดยรักษา LoRaWAN เดิมทั้ง 7 ตาราง
- Go/grpc-web regenerate เฉพาะ 5 protos ที่เปลี่ยน; ลบ noise ของ generated Go ที่ไม่เกี่ยวข้องหลังเก็บสำเนาไว้ `.mioty-pr/original-go`; Go packages compile ผ่าน
- mioty tests 44 + profile protocol 1 ผ่านต่อ backend; UI 110 tests, type-check/build ผ่าน มี bundle warning เดิม
- คง RF behavior ล่าสุด: tx_enabled=false บล็อก downlink; true ยอมให้ schedule แม้ channels/power ว่าง โดยไม่ configure/verify hardware หรือรับรอง NBTC แก้ proto comments, API contract, docs, RF editor confirmation, Queue และ Network UI ให้ตรงกัน
- ข้อ 2 (integrate upstream SQLite commit), ข้อ 3 (pinned Rust/Nix CI) และ hardware verification ยังไม่อยู่ในงานรอบนี้ ดู `docs/mioty/PR_REVIEW.md`

## ปรับเดโมตามผู้ใช้ — รวม tenant เดียว

ผู้ใช้ยืนยันให้รวมเดโมเป็น tenant เดียวสำหรับ LoRaWAN และ mioty:
`ChirpStack Demo` / `Demo Application` ใช้ร่วมกันทั้งสองโปรโตคอล
เพิ่มรายการ LoRaWAN ตัวอย่าง (ไม่มีวิทยุเชื่อมต่อ) คู่กับ mioty simulator ที่ส่ง uplink จริงผ่าน TLS
ชุดทดสอบยังตรวจ isolation ก่อน แล้วลบ tenant ทดสอบและ tenant ว่างเริ่มต้นก่อนเปิด UI
เดโมถูก recreate ดังนั้น ID ในบันทึกรอบก่อนด้านล่างไม่ใช่ ID ปัจจุบัน ให้ดู `/data/current.json`
ผลตรวจหลัง rebuild: smoke ผ่าน 8/8 รวมยืนยัน tenant เดียวและรายการทั้งสองโปรโตคอลใน tenant/application เดียวกัน พร้อม MQTT counters 7 → 8

## ทำต่อโดย Codex — 12 พฤศจิกายน 2026 ช่วงบ่าย

- เปิด Docker Desktop และ rebuild UI + SQLite binary แบบ embedded assets จาก working tree ปัจจุบัน แล้ว rebuild image / recreate เดโมแล้ว สถานะ healthy, Windows HTTP 200
- หน้า Service Center ใช้ได้ผ่าน API ใน image ใหม่แล้ว; Docker smoke ผ่าน 7/7 รวม Live Events และ decoded MQTT counters 13 → 14 รายงานอยู่ที่ `docs/mioty/DOCKER_DEMO_SMOKE_REPORT.json`
- เปิดเดโมที่ http://127.0.0.1:8080/ ด้วย `admin` / `admin`; tenant รอบนี้ `cdf90fd4-455c-4069-9c91-b0b38b59fe72` (เปลี่ยนเมื่อเริ่มใหม่)
- ตรวจซอร์สปัจจุบัน: SQLite 270/270, PostgreSQL 270/270; UI tests 109/109, type-check และ production build ผ่าน ตัวเลขเดิมด้านล่างเป็นผลก่อนหน้า
- แก้ Rust formatting ที่ค้างใน working tree แล้ว; ไม่มี browser surface ให้ computer-use เชื่อมต่อในรอบนี้ จึงยังไม่ได้ตรวจภาพหน้าเว็บซ้ำ
- `cargo fmt --check`, `git diff --check` และ clippy ทั้ง SQLite/PostgreSQL ผ่าน; clippy ยังมี 32 warnings ของโปรเจกต์ต่อ backend ไม่ได้ใช้ `-D warnings`
- ตรวจ diff ของ generated Go แล้ว: หลายไฟล์เป็นความต่าง line ending, แต่ device/profile/gateway/internal/integration มีการเปลี่ยน API จริง จึงเก็บงานเดิมทั้งหมดไว้ ไม่มี commit/push
- Backlog เรื่อง transaction device + mioty_device และ guard multicast/FUOTA ในคำแนะนำเดิมด้านล่างเป็นข้อมูลเก่า: มี implementation แล้ว ให้ยึดซอร์สและการทดสอบปัจจุบัน ส่วน OTA/PFS/การทดสอบ hardware จริงยังค้าง

## 👉 Codex: เริ่มตรงนี้ (เขียนโดย Claude, 12 พ.ย. 2026 ก่อน session limit หมด)

**สถานะ:** งาน Service Center (API `GetMiotyServiceCenter` + หน้า `/tenants/:id/mioty/service-center` + log สาเหตุ session จบ + เดโม reconnect) **เสร็จและผ่านการตรวจแล้ว** (ผลตรวจอยู่ในหัวข้อถัดไป) แต่ **ยังไม่ได้ commit** อยู่บน branch `master` (main branch คือ `cnis`) ไฟล์ใหม่ที่ยังไม่ track: `ui/src/views/mioty/MiotyServiceCenter.tsx`, `MiotyServiceCenter.test.tsx`, `ui/src/views/tenants/NetworkHealth.test.tsx`, `docs/mioty/SERVICE_CENTER_E2E_REPORT.json`, `docs/mioty/images/service-center.png`

**ลำดับงานถัดไป (แนะนำ):**
1. ถามผู้ใช้ก่อน commit/สร้าง branch — ห้าม commit/push เองโดยไม่ได้รับอนุญาต ไฟล์ `api/go/**/*.pb.go` ถูก regenerate ทั้งชุด (diff ใหญ่ ส่วนมากเป็น header/CRLF) ตรวจว่าตั้งใจก่อนรวมเข้า commit
2. ตรวจซ้ำแบบเร็วก่อนทำต่อ: `cargo test` (SQLite + PostgreSQL), `cargo clippy`, `cargo fmt --check`, ใน `ui/`: type-check, build, tests (คาดว่า Rust 258, UI 108)
3. Rebuild image เดโม (`compose.mioty-demo.yml`) เพราะ container ที่รันอยู่ยังเป็น image เก่า ไม่มีหน้า Service Center จากนั้นรัน `tools/mioty/docker_smoke.py` และเปิด UI ที่ `http://127.0.0.1:8080/` (admin/admin) ดูว่าหน้าใหม่ทำงาน
4. ถ้าเดโมกลับไป unhealthy (`FlushQueue … 0 bytes read`) ให้ดู log INFO/WARN ใหม่ของ session ที่จบเพื่อหาสาเหตุ — สาเหตุจริงยังหาไม่เจอ
5. งานค้างระยะยาว (ดูรายละเอียดในส่วนประวัติด้านล่าง และใน `docs/mioty/AI_HANDOFF.md`): OTA attach/detach, PFS/agnosticity, ยังไม่ได้ทำ transaction รวม device + mioty_device ตอน update, ยังไม่ได้ guard ไม่ให้ Mioty เข้า multicast/FUOTA ของ LoRaWAN, และยังไม่เคยทดสอบกับ Gateway/Device จริง

**ข้อห้าม:** อย่าอ้างว่า production-ready หรือว่าผ่าน NBTC ส่วนประวัติที่บอกว่า "ยังไม่มี server.rs" / "build ไม่ผ่าน" เป็นข้อมูลเก่า ไม่ใช่สถานะปัจจุบัน

## สถานะล่าสุด — 12 พฤศจิกายน 2026 ช่วงสาย: หน้า mioty Service Center

**ยังเป็นงานพัฒนา ห้ามใช้ใน production.** ยังไม่ได้ commit งานรอบนี้

เพิ่มแล้ว:

- API อ่านอย่างเดียว `GatewayService.GetMiotyServiceCenter(tenant_id)` (ทั้งสอง proto และ grpc-web): สถานะ listener ของ instance ที่ตอบ, Service Center EUI, port, ค่า config, จำนวน Base Station / End Point / downlink ค้าง และ session ownership ของ tenant จากฐานข้อมูล (สูงสุด 200 แถว) ใช้สิทธิ์ gateway List เดิม รายละเอียดอยู่ที่ `docs/mioty/API_CONTRACT.md`
- หน้า UI `/tenants/:id/mioty/service-center` (`ui/src/views/mioty/MiotyServiceCenter.tsx`) มีในเมนูและปุ่มจากหน้า mioty Network รีเฟรชทุก 10 วินาที และหยุดรีเฟรชเมื่อเรียก API ไม่สำเร็จ ภาพอยู่ที่ `docs/mioty/images/service-center.png`
- Log: เมื่อ session ของ Base Station ที่ยืนยันตัวตนแล้วจบลง จะบันทึกเป็น INFO หรือ WARN พร้อมสาเหตุ (เดิมเป็น debug ทำให้ไม่เห็นสาเหตุ)
- เดโม: ลูปส่ง uplink ต่อสายใหม่เองเมื่อ session หลุด (บันทึก `ui_session_error`) แทนการปิดทั้ง fixture และ `docker_demo.py` ปิด relay ได้แม้ยังมีเบราว์เซอร์เปิดค้าง

ผลตรวจรอบนี้: Rust 258/258 ผ่านทั้ง SQLite และ PostgreSQL, clippy ผ่าน (ไม่มี warning ใหม่ในบรรทัดที่แก้), fmt ผ่าน, UI type-check/build ผ่าน, UI tests 108/108, real-process E2E 14/14 (`docs/mioty/SERVICE_CENTER_E2E_REPORT.json`), Docker smoke 7/7 และตรวจหน้าจริงใน headless Edge ไม่พบ error

สาเหตุที่เดโมเคย unhealthy (`FlushQueue … 0 bytes read`): ตรวจจากข้อมูลที่เหลือในวอลุ่มแล้ว **ยังหาสาเหตุไม่ได้แน่ชัด** หลักฐานบ่งว่า simulator หลุดจาก session (ไม่มีแถว session ใน DB) และ gRPC ล้มพร้อมกันตอนเครื่อง host หยุดทำงาน (sleep) ระหว่างรอ เดิมมองไม่เห็นเพราะ log ระดับ WARN ไม่บันทึกสาเหตุ ตอนนี้ log ใหม่จะบันทึกสาเหตุไว้ และเดโมต่อสายใหม่ได้เอง

## สถานะก่อนหน้า — 12 พฤศจิกายน 2026 (Asia/Bangkok), หลังตรวจบน UI

**ยังเป็นงานพัฒนา ห้ามใช้ใน production.** ไม่มีการรับรอง NBTC, ไม่มีเฟิร์มแวร์วิทยุที่ตรวจแล้ว และเดโมเป็นตัวจำลองใน Docker เท่านั้น

ตรวจบน UI ของเดโมแล้ว:

- RF policy ของ Base Station `67bf0079d8b46633` แสดง Transmission supported by server = Yes และเลือก Transmit-enabled ได้ พร้อม power budget (27 dBm, gain 8 dBi, cable loss 0.7 dB, EIRP ceiling 36 dBm, calculated EIRP 34.3 dBm)
- Vendor ที่ตัวจำลองรายงานคือ Test Gateway
- Events ของ End Point `783c4d9a4f2b1ac5` แสดง uplink mioty, packet counter, RSSI/SNR, โปรไฟล์ TH920_925 และ payload ที่ถอดรหัสแล้ว
- Network health แสดง mioty Base Station online 1 และ mioty End Point active 1

ภาพอยู่ใน `docs/mioty/images/`. รายละเอียดเดโมอยู่ที่ `docs/mioty/LOCAL_DEMO.md`. รหัส tenant/gateway/device เปลี่ยนทุกครั้งที่สตาร์ทคอนเทนเนอร์

## สถานะก่อนหน้าในวันเดียวกัน — รีสตาร์ทเดโม

ทำต่อจาก Claude (`5ad32b32-…`, งาน UI หลายโปรโตคอล) และ Codex (`01a1cb35-…`, เดโม Docker) แล้วรีสตาร์ทเซิร์ฟเวอร์เดโม

- เปิดใช้ได้ที่ http://127.0.0.1:8080/ ล็อกอิน `admin` / `admin` คอนเทนเนอร์ `chirpstack-mioty-demo-demo-1` สถานะ **healthy** และ HTTP 200
- รอบก่อนค้าง unhealthy เพราะชุดทดสอบในคอนเทนเนอร์ล้มที่ `device.FlushQueue` (`0 bytes read on a total of 12 expected bytes`) ก่อนเปิด UI ค้างไว้ รอบนี้รีสตาร์ทแล้วได้ fixture ใหม่
- Tenant รอบนี้ `4270292b-2ed9-4f98-9a1c-a67b2204904e` ชื่อใน UI คือ **Mioty E2E A** — รหัสเปลี่ยนทุกครั้งที่สตาร์ท ดูของจริงที่ `docker compose -f compose.mioty-demo.yml exec demo cat /data/current.json`
- หน้า Service Center แยก (สถานะ listener, EUI, เซสชัน Base Station) ที่ Codex กำลังจะทำ **ยังไม่ได้เขียนในซอร์ส** หน้าที่มีคือ `/mioty` (`MiotyNetwork.tsx`)
- อิมเมจไม่ได้ build ใหม่ งานในซอร์สหลังอิมเมจนี้ไม่ได้อยู่ใน UI ที่รัน ไม่ได้ commit หรือ deploy
- รายละเอียดภาษาอังกฤษอยู่ที่ `docs/mioty/AI_HANDOFF.md` ส่วนด้านล่างของไฟล์นี้เป็นประวัติเก่า อย่าใช้จุด “ยังไม่มี server.rs” เป็นสถานะปัจจุบัน

## สถานะล่าสุด — 5 พฤศจิกายน 2026 (Asia/Bangkok)

ผู้ใช้สั่งให้ทำต่อแล้ว และยืนยันว่า **ยังไม่มี Gateway / Device จริง** สำหรับทดสอบ
ส่วนที่ 1–10 ด้านล่างเป็นบันทึกประวัติวันที่ 4 พฤศจิกายน ให้ใช้สถานะส่วนนี้เป็นหลัก

- เพิ่ม `chirpstack/src/mioty/server.rs` แล้ว: native mTLS listener, certificate binding กับ gateway ที่ลงทะเบียน, BSSCI connect/status/ping, operation IDs/deadlines, attach/detach propagation และ uplink/downlink สำหรับ preattached Class A/Z
- เพิ่ม SQL outbox ให้ uplink event กับ counter commit พร้อมกัน และ retry integrations ด้วย deduplication ID เดิม
- รอบทำต่อเพิ่ม `mioty/events.rs`: TX result และ failure log ใช้ outbox ด้วย โดย commit พร้อมการเปลี่ยนคิว; event ที่ส่งไม่ผ่านไม่ขวางรายการถัดไป และบันทึก RX aggregation key ตอนรับ event เพื่อไม่ lookup session ผิดภายหลัง
- เพิ่ม migration `2026-11-05-000000_mioty_delivery` ทั้ง PostgreSQL/SQLite สำหรับชนิด event และ RX key โดย event เดิม default เป็น uplink
- เพิ่ม persistent downlink correlation / atomic reservation / last-downlink counter ป้องกันจอง receive window ซ้ำ และเก็บคิวเมื่อ socket หลุด
- เมื่อ reconnect ใช้ session ใหม่ (`snResume=false`) และ retry ได้ใน counter ถัดไป จึงยังมีโอกาสส่งคำสั่งซ้ำเมื่อผลส่งเดิมไม่แน่นอน
- Device create และ settings update รวมใน transaction เดียวกัน; settings ไม่เขียนทับ runtime counters ที่อ่านเก่ามา และ blank keys preserve ค่าปัจจุบันภายใน transaction
- Flush queue ตรวจ pending ใน transaction; gateway delete ปฏิเสธเมื่อมี downlink ค้าง
- เพิ่มตัวกรอง Mioty ออกจาก LoRaWAN scheduler, multicast และ FUOTA
- UI มี crypto modes / radio flags ครบตาม proto และ regenerate grpc-web แล้ว; application key optional เมื่อ crypto=0
- เพิ่ม config template และคู่มือ `MIOTY.md`; ปรับ tokio-rustls ใช้ ring และ regenerate Cargo.lock แล้ว
- ลบเฉพาะ google proto ที่ copy ซ้ำ หลังตรวจว่าเนื้อหาตรงกับ canonical file
- แก้ test setup ของ SQLite `:memory:` ให้ใช้ connection เดียว แทนเปิดหลายฐานข้อมูลโดยไม่ตั้งใจ
- รอบ simulator เพิ่ม `tools/mioty/simulator.py` และคู่มือ `tools/mioty/README.md`: CLI Python ที่เชื่อม mTLS จริง, JSON/MessagePack, preattached Device crypto=0, ส่ง uplink/ผล downlink, reconnect และใช้ไฟล์ counter แบบ atomic พร้อม process lock
- เพิ่ม Rust test เรียก CLI เป็นโปรเซสแยกกับ native listener จริง ตรวจ restart/counter persistence, queue retirement, integration events และปฏิเสธ hostname ที่ไม่ตรง certificate; listener คืน bound address เพื่อทดสอบด้วย port 0 ได้

ผลตรวจที่ผ่านจริงในรอบนี้:

- Mioty tests บน WSL ผ่าน **16 รายการต่อ backend** ทั้ง SQLite และ PostgreSQL 18 จริง รวม live local mTLS handshake, certificate binding, protocol simulator JSON/MessagePack, tenant isolation, crypto vector, replay/outbox/queue lifecycle, atomic rollback, recovery ของ failed event และ concurrent Gateway reservation
- Existing storage device tests **11 ผ่าน** และ LoRaWAN Class A tests **16 ผ่าน**
- UI type-check และ production build ผ่าน
- Migration compatibility / constraints / rollback ผ่านทั้ง SQLite และ PostgreSQL โดยตรวจว่า event เดิมไม่หายเมื่อเพิ่ม/ถอดชนิด event
- `cargo +1.98.1 fmt --all -- --check` และ `git diff --check` ผ่าน
- Rust SQLite backend compile ผ่าน (รวมใน test build)
- PostgreSQL ผ่านทั้ง compile และ database tests จริงแล้ว; ฐานข้อมูลทดสอบแยกถูกลบหลังใช้งาน และหยุดบริการทดสอบที่เริ่มไว้แล้ว (ติดตั้ง PostgreSQL 18 ใน WSL สำหรับรอบนี้)
- รอบ simulator ล่าสุด: native Mioty tests **17 ผ่านบน SQLite**, live CLI ผ่านแยกอีกครั้งด้วย MessagePack; Python tests **7 ผ่านบน WSL**, Windows ผ่าน 6 และ skip optional MessagePack 1 (ยังไม่ได้ติดตั้ง package บน Windows)
- PostgreSQL 16 tests ด้านบนเป็นผลรอบก่อน simulator; รอบนี้ไม่ได้แก้ SQL และไม่ได้รัน PostgreSQL ซ้ำ

ข้อจำกัดที่ยังเหลือ:

- OTA attach/detach authentication ยังไม่ implement; Class A ต้อง pre-attach และ unsupported BSSCI operations ตอบ error
- ยังไม่รองรับ session resume, PFS, agnosticity, optional subchannels และ multi-process gateway session ownership / configuration notification
- การส่ง integrations เป็น at-least-once ทั้ง uplink/TX/failure logs; ต้อง deduplicate ที่ consumer ตามรายละเอียดใน `MIOTY.md`
- ยังไม่มีการทดสอบ radio / firmware / Gateway / Device จริง; **อย่าอ้างว่า production-ready**
- ไม่ได้ deploy, apply migrations ในฐานข้อมูลผู้ใช้ หรือ commit งาน

รายละเอียดการตั้งค่าและ semantics ล่าสุดอยู่ใน `MIOTY.md`

---

บันทึกวันที่ 4 พฤศจิกายน 2026 (Asia/Bangkok) ตามคำขอผู้ใช้ให้หยุดงานและส่งต่อให้ Grok

## 1. ข้อกำหนดล่าสุดของผู้ใช้ — ยึดส่วนนี้เป็นหลัก

- งานหลักคือ **เพิ่มการรองรับทั้ง Mioty Gateway และ Mioty Device บน ChirpStack**
- Mioty Gateway ต้องอยู่ในเมนู Gateways เดิม
- ตอนเพิ่ม Gateway ต้องเลือกได้ระหว่าง `LoRaWAN Gateway` และ `Mioty Gateway`
- Mioty Device ต้องจัดการใน Applications / Devices เดิม และส่ง Downlink ได้
- ใช้ Tenant / User / authorization ของ ChirpStack และส่งข้อมูลเข้า MQTT / integrations เดิม
- **ไม่ใช้ KiloCenter เลย ต้องทำ Mioty backend ภายใน ChirpStack** ไม่ใช่แค่ซ่อนชื่อหรือเปลี่ยนแบรนด์
- ไม่ต้องสร้างหน้าเว็บหรือระบบบัญชีแยก ไม่ต้องสร้าง dependency ไปยัง service center ภายนอก
- ผู้ใช้ขอให้บันทึก handover และหยุดไว้ก่อน ยังไม่ได้ขอให้พัฒนาต่อหลัง handover

เดิมเริ่มทำ external adapter ตาม repository ที่ผู้ใช้ให้ แต่ผู้ใช้แก้ข้อกำหนดภายหลัง จึงถอด adapter และกำลังเปลี่ยนเป็น native implementation อย่าย้อนกลับไป external adapter

## 2. สถานะสำคัญ

**งานยังไม่เสร็จ และ backend ปัจจุบันยัง build ไม่ได้**

จุดค้างที่ชัดเจนที่สุด: `chirpstack/src/mioty/mod.rs` ประกาศ `mod server;` และเรียกหลายฟังก์ชันใน `server` แต่ **ยังไม่มีไฟล์ `chirpstack/src/mioty/server.rs`** ผู้ใช้สั่งทำ handover ก่อนเริ่มเขียนไฟล์นี้

มี UI / API / schema และโครง native protocol บางส่วนแล้ว แต่ยังไม่มี native TLS listener, session engine หรือการทดสอบกับ Gateway จริง อย่ารายงานว่าใช้งาน Mioty end-to-end ได้แล้ว

## 3. Repository และ working tree

- Workspace: `C:\Users\meawk\Desktop\chirpstack`
- Shell: PowerShell
- Git branch: `master`
- Base commit: `6b7ac904` — `Bump version to 4.20.1-test.2`
- ตอนเริ่มงาน working tree สะอาด การเปลี่ยนแปลงในรอบนี้ยัง **ไม่ได้ commit**
- ไม่พบ `AGENTS.md` จากการค้นหาเริ่มต้น
- ไม่มีการ deploy และไม่ได้ apply migrations ไปยังฐานข้อมูลของผู้ใช้
- ดูรายการจริงด้วย `git status --short -uall` รวมไฟล์ใหม่ที่ยัง untracked ด้วย

### ไฟล์ชั่วคราวที่ต้องระวัง

- `.references/kilo-service-center/`: clone ไว้เพื่ออ่านอ้างอิงก่อนเปลี่ยน requirement เป็น native อยู่ใน hidden directory ที่ gitignore ไม่ใช่ runtime dependency
- `.mioty-edit.py`, `.mioty-device-edit.py`, `.mioty-ui-edit.py`, `.mioty-native-storage.py`: สคริปต์แก้ไฟล์ที่รันไปแล้ว อยู่ใน hidden files ที่ถูก ignore **ห้ามรันซ้ำ** โดยเฉพาะสคริปต์เก่าที่สร้าง external adapter
- มีไฟล์ untracked ที่เกิดจาก copy proto เกินมา:
  - `api/rust/proto/chirpstack/google/api/annotations.proto`
  - `api/rust/proto/chirpstack/google/api/http.proto`
  ทั้งสองไม่ใช่งาน feature ควรเอาออกอย่างระมัดระวังเมื่อจัด working tree
- Generated JS / TS ใน `api/grpc-web/` และ `node_modules` ถูก ignore ตามรูปแบบ repo ต้อง regenerate จาก proto ก่อน build

## 4. ส่วนที่แก้ไว้แล้ว

### API / protobuf

Canonical proto และสำเนาที่ใช้ Rust build ถูกแก้คู่กัน:

- `api/proto/api/gateway.proto`
- `api/rust/proto/chirpstack/api/gateway.proto`
  - เพิ่ม `GatewayType`: `LORAWAN = 0`, `MIOTY = 1`
  - `Gateway.gateway_type = 10`
  - `GatewayListItem.gateway_type = 12`
- `api/proto/api/device.proto`
- `api/rust/proto/chirpstack/api/device.proto`
  - เพิ่ม `DeviceType`: `LORAWAN_DEVICE = 0`, `MIOTY_DEVICE = 1`
  - `Device.device_type = 11`, `Device.mioty = 12`
  - `DeviceListItem.device_type = 11`
  - เพิ่ม `MiotyDevice`: class A/Z, short address, write-only network/application keys, pre-attach, radio flags, application crypto mode
  - Application crypto ที่โครง native รองรับ: 0 = none, 1 = confidentiality, 17 = authenticity

ค่า enum 0 ทำให้ข้อมูลและ clients เดิมยัง default เป็น LoRaWAN

**Generated grpc-web ล่าสุดยังไม่ตรงกับ proto รอบ native**: มี radio flags / application_crypto เพิ่มหลัง UI build ที่ผ่าน ต้อง regenerate อีกครั้ง

### Database / storage

- เพิ่ม migrations ทั้ง PostgreSQL และ SQLite:
  - `chirpstack/migrations_postgres/2026-11-04-000000_add_mioty/{up,down}.sql`
  - `chirpstack/migrations_sqlite/2026-11-04-000000_add_mioty/{up,down}.sql`
- เพิ่ม `gateway.gateway_type` และ `device.device_type` เป็น SMALLINT default 0 พร้อม CHECK
- เพิ่ม table `mioty_device` สำหรับ native endpoint state โดย FK ไป device และ cascade delete:
  - class / short address / network key / application key / network session key
  - application crypto mode / session context (nonce + signature)
  - attach counter / packet counter / pre-attach / attached / radio flags / serving gateway
- แก้ Diesel schemas ทั้งสอง backend และเพิ่ม `chirpstack/src/storage/mioty.rs`
- `storage/mioty.rs` มี CRUD, query ตาม tenant และ conditional UPDATE สำหรับ accept uplink / attach เพื่อกัน duplicate/replay แบบ atomic
- `storage/device_queue.rs` เริ่มอนุญาต FPort 0 สำหรับ Mioty โดยไม่ใช้ LoRaWAN encryption / confirmed flags
- Gateway `get_meta` กรองเฉพาะ LoRaWAN เพื่อไม่เลือก Mioty เป็น LoRaWAN downlink gateway
- LoRaWAN PHY payload lookup กรอง `device_type = 0`

### Backend API / authorization

- `chirpstack/src/api/gateway.rs`
  - เก็บ/คืน gateway type ใน create/get/list
  - ป้องกันเปลี่ยน type ของ gateway ที่สร้างไปแล้ว
  - ใช้ authorization เดิมของ ChirpStack
  - Gateway certificate กลับมาใช้ `certificate::client_cert_for_gateway_id` เดิมแล้ว ไม่เรียก external certificate API
  - ยังมี calls ไป `mioty::create_gateway/update_gateway/delete_gateway` ซึ่ง native module รับไว้เป็น validation / session notification
- `chirpstack/src/api/device.rs`
  - เก็บ/คืน device type และ native endpoint config
  - CRUD เรียก native `mioty` module
  - ป้องกันเปลี่ยน device type และย้าย Mioty ข้าม tenant
  - dispatch queue enqueue/get/flush สำหรับ Mioty
  - ปฏิเสธ LoRaWAN-only key / activation operations สำหรับ Mioty
  - หลัง update เรียก `mioty::device_updated` เพื่อ reconcile gateway state
- `chirpstack/src/integration/mod.rs`
  - MQTT down command ของ Mioty ส่งเข้า `mioty::send_downlink`
  - ใช้ topic / payload application ownership check เดิมก่อน dispatch
  - Mioty down command ปัจจุบันต้อง fPort=0, confirmed=false, ไม่มี expiry / caller-supplied ID
- `chirpstack/src/uplink/join.rs`: ป้องกัน LoRaWAN join สำหรับ Mioty Device
- `chirpstack/src/uplink/stats.rs`: ป้องกัน LoRaWAN stats สำหรับ Mioty Gateway

### Native module ที่มีแล้ว แต่ยังไม่ verify compile

`chirpstack/src/mioty/mod.rs`

- local management wrapper ใช้ `storage::mioty` ไม่เรียก external service
- ตรวจ keys / class / short address / crypto mode
- create/get/update native endpoint settings โดยไม่คืน secrets ผ่าน read API
- native downlink เข้า device queue เดิม พร้อม reject Class Z
- flush ปฏิเสธหากมี pending radio downlink แทนลบ local row แล้วทำเหมือน revoke สำเร็จ
- อ้างถึง `server::start`, `server::disconnect`, `server::reconcile`, `server::detach` ซึ่งยังไม่ได้เขียน

`chirpstack/src/mioty/wire.rs`

- BSSCI framing: magic `MIOTYB01` 8 bytes + payload length LE32 4 bytes
- JSON และ MessagePack โดยรักษา full-range unsigned EUI64
- จำกัด frame size ก่อน allocate
- helpers สำหรับอ่าน field uint/int/bool/byte arrays
- มี unit tests roundtrip / EUI u64::MAX / header / oversized frames แต่ **ยังไม่ได้รัน**

`chirpstack/src/mioty/crypto.rs`

- AES block, truncated AES-CMAC, signature comparison, IV helper, session key derivation
- application encryption/decryption modes 0 / 1 / 17
- มี test vector จาก mioty Application Layer Specification annex 6.4 แต่ **ยังไม่ได้รัน**
- PFS / agnosticity modes ยังไม่ implement อย่าเปิดเป็นตัวเลือกหรืออ้างว่ารองรับครบทุก crypto mode

`chirpstack/src/mioty/uplink.rs`

- ตรวจว่า gateway กับ endpoint อยู่ tenant เดียวกัน / endpoint เป็น Mioty และไม่ disabled
- อ่าน BSSCI ulData, decrypt app payload, เช็ก packet counter, รวม RX info ผ่าน Redis ช่วง deduplication delay
- ส่งต่อ `integration::uplink_event` เดิม → MQTT / Redis event stream / integrations อื่น
- ใส่ tag `protocol=mioty`, FPort=0 และ format/profile/mode ใน RX metadata
- ฟังก์ชัน `receive` คืน endpoint/counter/dlOpen ให้ session engine ใช้ส่ง downlink
- **ยังต้อง review reliability**: counter ถูก advance ก่อนบางขั้นตอนที่อาจ fail จึงอาจสูญเสีย event เมื่อ retry; ควรทำ durable inbox/outbox หรือจัด transaction/acceptance boundary ให้ถูกต้อง

### Config / startup

- `config::Configuration` มี `mioty: Mioty`
- Native config มี enabled, bind, service_center_eui, server_cert, server_key, max_frame_size, max_connections, idle_timeout_secs
- default disabled; bind `0.0.0.0:5000`; SC EUI default zero ต้อง validate เมื่อ enable
- `cmd/root.rs` เรียก `mioty::setup()` หลัง integrations พร้อมแล้ว
- ยังไม่ได้เพิ่ม config template ใน `cmd/configfile.rs` และยังไม่มี example config / deployment docs
- เพิ่ม dependencies ใน `chirpstack/Cargo.toml`: `rmp-serde`, `rmpv`, `tokio-rustls`, `cmac`
- Cargo.lock ปัจจุบันยังมีผลจาก external adapter TLS feature รอบก่อน และยังไม่ได้ resolve native dependencies ใหม่ ตรวจและ regenerate
- ควรตั้ง `tokio-rustls` features ให้สอดคล้องกับ repo ที่ใช้ rustls ring เพื่อไม่ดึง provider ซ้ำโดยไม่ตั้งใจ

### UI

- GatewayForm เลือก LoRaWAN/Mioty, type แก้ไม่ได้หลัง create, ซ่อน LoRaWAN downlink priority เมื่อเป็น Mioty
- ListGateways แสดง gateway type
- GatewayLayout เลือก native Mioty dashboard และซ่อน LoRaWAN frames
- มี `MiotyGatewayDashboard.tsx` แสดง status / last seen / Service Center URL / RX metric / map
- DeviceForm เลือก LoRaWAN/Mioty, class A/Z, short address, pre-attach และ keys
- ListDevices แสดง device type
- DeviceLayout เลือก Mioty dashboard และซ่อน LoRaWAN keys / activation / frames รวมทั้ง guard direct routes
- CreateDevice ไม่ redirect Mioty ไปหน้า OTAA keys
- DeviceQueue ซ่อน LoRaWAN port / confirmed / encrypted / expiry สำหรับ Mioty
- มี `MiotyDeviceDashboard.tsx`
- **UI ยังไม่ตาม native settings รอบล่าสุด**: ต้องเพิ่ม application crypto selector, radio flags และ setters/getters; application key ต้อง optional เมื่อ crypto=0; key fields read เป็นค่าว่างและ update ค่าว่างต้อง preserve
- ปรับถ้อยคำ `Mioty Endpoint` เป็น `Mioty Device` ได้ตามเป้าหมายผู้ใช้ โดย EUI/class ยังอธิบายเป็น endpoint ได้

## 5. Native session engine ที่ตั้งใจทำต่อ

นี่คือแผนที่ยังไม่ได้ implement ไม่ใช่ความสามารถที่สำเร็จแล้ว:

1. สร้าง `chirpstack/src/mioty/server.rs` ให้มี signatures ตาม callers ใน mod.rs
2. ใช้ TLS TCP listener ภายใน process และ mTLS ผ่าน CA ของ gateway เดิม ตรวจว่า peer certificate ผูกกับ Gateway EUI ที่ register แล้วและ gateway_type=MIOTY
3. ผูก certificate กับ stored `gateway.tls_certificate` (certificate ที่ generate จาก ChirpStack) เพื่อป้องกันใช้ cert ของ gateway หนึ่งอ้างเป็นอีก gateway; อย่าเชื่อ bsEui ใน payload อย่างเดียว
4. กำหนด limits: concurrent connections, handshake/read/write deadlines, frame size, pending operation counts
5. อ่าน frame ใน reader task แยก: **อย่า cancel `read_exact` กลาง frame ด้วย select ที่มี heartbeat/control branch** เพราะ framing จะเสีย
6. Implement con → conRsp → conCmp ก่อนอนุญาต operations อื่น; version negotiation 1.0.x; เริ่มด้วย snResume=false ได้ แต่ต้องจัดการ reset/reconcile ของ session ให้ถูกต้อง
7. BS op IDs positive increasing; SC IDs negative decreasing; con opId=0; ตรวจ pending response/completion และรองรับ retransmission อย่าง idempotent
8. ping / pingRsp / pingCmp, status request-response-complete, error / errorAck
9. หลัง conCmp propagate endpoint ที่ attached/pre-attached ของ tenant เดียวกันด้วย attPrp → attPrpRsp → attPrpCmp; reconcile เมื่อ create/update/disable/delete
10. OTA att: ตรวจ signature ด้วย network key, ป้องกัน attach-counter replay, derive network session key, ตอบ attRsp, จบ attCmp แล้ว propagate สู่ gateways อื่นใน tenant
11. ulData: เรียก uplink::receive, ตอบ ulDataRsp และรับ ulDataCmp; เรียก queue dispatch เมื่อ dlOpen=true
12. Native downlink: atomic reserve queue item เดียวต่อ endpoint / receive window, เลือก gateway ที่รับ uplink, ส่ง dlDataQue, ตรวจ response และ dlDataRes, ส่งผลเข้า integration เดิม และ retire/retry queue อย่างถูกต้อง
13. App crypto downlink ต้องใช้ counter ที่ตรง receive window และห้าม reuse counter สำหรับ payload ต่างกัน; set cntDepend และ packetCnt เมื่อจำเป็น
14. อย่าลบ pending queue เพียงเพราะ socket หลุด ต้องกำหนด reconnect/session reset/revoke semantics และจัดเก็บ correlation ระหว่าง local UUID / BSSCI queId / gateway / endpoint
15. อัปเดต gateway online/offline/last_seen และ metadata จาก native session เพื่อให้ dashboard และ counts เดิมทำงาน

## 6. Known gaps / จุดต้อง review ก่อนอ้างว่าเสร็จ

- ไม่มี `server.rs` จึง compile ไม่ผ่านแน่นอน
- Native module ใหม่อาจมี Rust type/API errors อื่น ต้อง compile จริงและแก้จาก diagnostics
- Device และ mioty_device update ยังไม่รวม transaction เดียว; create มี compensating delete แต่ update อาจ partial
- `storage::mioty::update` เป็น full changeset อาจ overwrite counters เมื่อ config update แข่งกับ uplink; ต้องแยก settings changeset กับ runtime state updates
- การเปลี่ยน network key / pre-attach / class ต้องนิยาม session reset และ counter behavior ให้ปลอดภัย
- Atomic accept_uplink เริ่มมี แต่ event delivery กับ counter advancement ยังไม่เป็น durable transaction
- การรวมหลาย gateway / RX metrics / duplicate handling ยังต้อง integration tests
- Gateway CRUD ยังมีชื่อ helper รูปแบบ adapter เก่า แม้ body เป็น native แล้ว ปรับโครงให้ตรง final architecture
- ยังไม่ได้ guard Mioty จาก LoRaWAN multicast / FUOTA API ทั้งหมด; ห้ามส่ง Mioty เข้า LoRaWAN-only radio flows
- LoRaWAN scheduler query ยังต้องตรวจและกรอง device_type=0 โดยเฉพาะ raw SQL
- Device-profile เดิมยังบังคับเลือกอยู่เพื่อใช้ codecs/integrations; ยังไม่ออกแบบ profile สำหรับ Mioty โดยเฉพาะ
- Crypto modes ที่ไม่รองรับต้อง reject ชัดเจน ห้าม silently decrypt ผิดหรือ expose key ใน tags / metadata / logs
- ยังไม่มี certificate/server config ตัวอย่าง, simulator หรือ hardware interoperability tests
- รูปแบบโค้ดยังไม่จัด format ครบ

## 7. ผลตรวจที่ทำไปจริง

ผลต่อไปนี้ **ส่วนใหญ่เป็นก่อน pivot เป็น native** จึงไม่ใช่หลักฐานว่า native backend ผ่าน:

- `npm run type-check --prefix ui` ผ่าน หลัง generate grpc-web และแก้ menu filter ที่เคยไปติด breadcrumb
- `npm run build --prefix ui` ผ่าน (Vite build สำเร็จ มี bundle size warning ของ app)
- `cargo +1.98.1 check -p chirpstack_api` ผ่านก่อนลบ external interoperability proto และก่อนเพิ่ม fields native รอบล่าสุด
- Python in-memory SQLite migration test ผ่านสำหรับสอง type columns: legacy defaults, Mioty values, CHECK invalid values, down migration **ก่อนเพิ่ม table mioty_device**
- Native Windows `cargo check -p chirpstack --no-default-features --features sqlite` ติด dependency `signal-hook-tokio` ที่ต้องใช้ UnixStream — เป็นข้อจำกัด Windows ของ repo ใช้ WSL/Linux build
- `cargo +1.98.1 fmt --all -- --check` ไม่ผ่านเพราะ formatting diffs; หลัง native ยังขาด server.rs ด้วย
- เคยเริ่ม WSL check แต่ session จบ exit 1 ไม่มี final diagnostics ที่ใช้ได้; `/tmp/chirpstack-native-check.log` ไม่อยู่แล้วเมื่อตรวจตอน handover จึง **ไม่มี native backend check ที่ผ่าน**
- Tests ใน wire.rs / crypto.rs / native storage ยังไม่รัน
- ไม่ได้ทดสอบ Gateway/Device จริง

## 8. Environment และคำสั่งที่ใช้ต่อได้

### Windows

- มี Node / npm, protoc 25.3, cargo/rustup, Python 3.13
- `cargo +1.98.1 --version` ใช้งานได้
- repo pin Rust 1.89.0 แต่ initial rustup download ของ 1.89 ล้มเหลว อย่าเสียเวลา sync ซ้ำถ้าใช้ installed 1.98.1 ได้
- Docker CLI มี แต่ Docker Desktop Linux engine ไม่ได้รัน ณ ตอนตรวจ
- `ui/node_modules` ติดตั้งแล้วด้วย `npm install --ignore-scripts --package-lock=false --legacy-peer-deps`
  ต้องใช้ legacy-peer-deps เพราะ upstream eslint 10 กับ eslint-plugin-react peer range ขัดกัน ไม่ได้แก้ package versions ของ repo
- `api/grpc-web/node_modules` ติดตั้งแล้ว และมี `protoc-gen-grpc-web` ที่ลง `--no-save --package-lock=false` เพื่อ generate บน Windows

ตัวอย่าง regenerate เฉพาะ device proto บน PowerShell (ใช้ **absolute paths ทั้ง input และ include**):

```powershell
$protoRoot = (Resolve-Path api/proto).Path
$grpcPlugin = (Resolve-Path api/grpc-web/node_modules/protoc-gen-grpc-web/bin/protoc-gen-grpc-web.exe).Path
$deviceProto = (Resolve-Path api/proto/api/device.proto).Path
& api/grpc-web/node_modules/grpc-tools/bin/protoc.exe "-I=$protoRoot" --js_out=import_style=commonjs:api/grpc-web --plugin="protoc-gen-grpc-web=$grpcPlugin" --grpc-web_out=import_style=commonjs+dts,mode=grpcwebtext:api/grpc-web $deviceProto
npm run type-check --prefix ui
npm run build --prefix ui
```

ถ้าต้อง generate ทั้งหมด ให้ loop proto ใน api/common/gw/integration/google/api ตาม Makefile เดิม และตรวจ exit code ทุกครั้ง

การเตรียม Rust proto ต้องทำตาม `api/rust/Makefile` ซึ่งวาง google protos แยกใน `proto/google/google/...` อย่า copy wildcard จนได้ duplicate google tree อีก

### WSL

- distro `Ubuntu-26.04`; workspace path `/mnt/c/Users/meawk/Desktop/chirpstack`
- ตรวจพบ `/root/.cargo/bin/cargo +1.98.1` ใช้งานได้
- รัน apt install dependencies สำหรับ build ไปแล้ว: build-essential, pkg-config, libssl-dev, libpq-dev, libsqlite3-dev, protobuf-compiler, cmake, clang, curl, ca-certificates; ตรวจสถานะจริงอีกครั้ง
- แนะนำ target directory ใน Linux filesystem เพื่อความเร็ว; เก็บ log ใน workspace ที่ ignore แทน /tmp หากต้องการให้อ่านข้าม session ได้

```powershell
wsl -d Ubuntu-26.04 -u root -- bash -lc 'cd /mnt/c/Users/meawk/Desktop/chirpstack && CARGO_TARGET_DIR=/root/chirpstack-target /root/.cargo/bin/cargo +1.98.1 check -p chirpstack --no-default-features --features sqlite'
```

เมื่อ build ผ่าน ให้ตรวจทั้ง postgres/sqlite และรัน tests ที่เหมาะสมกับ native protocol, tenant isolation, migrations, queue lifecycle และ LoRaWAN regression

## 9. Primary specifications ที่อ่านแล้ว

ใช้มาตรฐานเป็น reference สำหรับ native implementation โดยไม่ผูก runtime หรือ copy service implementation จากระบบภายนอก:

- BSSCI 1.0.0 rev1:
  https://developers.mioty-alliance.com/wp-content/uploads/2025/01/BSSCI_specification_v1.0.0_rev1.pdf
- Application Layer 1.1.0 (รวม annex test vectors):
  https://mioty-alliance.com/wp-content/uploads/2026/07/MIOTY_Application_Layer_Specification_v1.1.0.pdf
- Developer architecture overview:
  https://developers.mioty-alliance.com/explore/
- MAC and higher layers:
  https://mioty-alliance.com/wp-content/uploads/2025/07/public_Mioty-Mac_and_Higher_Layers.pdf

## 10. ลำดับเริ่มงานต่อที่แนะนำ

1. อ่านข้อกำหนดล่าสุดและ git diff ก่อน อย่าถือว่า native implementation พร้อมใช้
2. ตัดสินใจรายละเอียด native session / persistence จากสเปก แล้วเขียน server.rs ให้ครบเส้นทาง Gateway + Device + uplink/downlink
3. แก้ transaction/counter/queue/security gaps ข้างต้น พร้อม meaningful protocol tests และ simulator
4. ทำ UI ให้ตรง proto ใหม่ และ regenerate clients
5. เพิ่ม config example / TLS provisioning guide / ขอบเขต feature ที่รองรับจริง
6. Build/test บน Linux ทั้ง DB backends และตรวจ LoRaWAN regression
7. ขอข้อมูลยี่ห้อ/รุ่น/firmware Gateway และอุปกรณ์จากผู้ใช้เมื่อต้องทดสอบ interoperability จริง ไม่ต้องขออนุมัติซ้ำสำหรับงานพัฒนาที่ผู้ใช้สั่งไว้แล้ว

อย่า deploy หรืออ้างว่า production-ready ก่อนผ่านการทดสอบ native และ hardware ที่จำเป็น
