//! BSSCI 1.0.0 framing and encoding (mioty Alliance specification, §5.1).
use anyhow::{Context, Result};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAGIC: &[u8; 8] = b"MIOTYB01";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Encoding {
    Json,
    MessagePack,
}

pub async fn read<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_size: usize,
) -> Result<(Value, Encoding)> {
    let mut header = [0u8; 12];
    reader.read_exact(&mut header).await?;
    anyhow::ensure!(&header[..8] == MAGIC, "invalid BSSCI frame identifier");
    let size = u32::from_le_bytes(header[8..].try_into()?) as usize;
    anyhow::ensure!(size > 0 && size <= max_size, "invalid BSSCI frame size");
    let mut payload = vec![0; size];
    reader.read_exact(&mut payload).await?;
    let encoding = if payload.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
        Encoding::Json
    } else {
        Encoding::MessagePack
    };
    let value = match encoding {
        Encoding::Json => serde_json::from_slice(&payload)?,
        Encoding::MessagePack => {
            let mut cursor = std::io::Cursor::new(&payload);
            let value = rmpv::decode::read_value(&mut cursor)?;
            anyhow::ensure!(cursor.position() == size as u64, "trailing BSSCI payload");
            to_json(value)?
        }
    };
    anyhow::ensure!(value.is_object(), "BSSCI message must be an object");
    Ok((value, encoding))
}

fn to_json(value: rmpv::Value) -> Result<Value> {
    Ok(match value {
        rmpv::Value::Nil => Value::Null,
        rmpv::Value::Boolean(v) => v.into(),
        rmpv::Value::Integer(v) => {
            if let Some(v) = v.as_u64() {
                v.into()
            } else {
                v.as_i64().context("integer outside BSSCI range")?.into()
            }
        }
        rmpv::Value::F32(v) => json!(v),
        rmpv::Value::F64(v) => json!(v),
        rmpv::Value::String(v) => v.as_str().context("invalid BSSCI UTF-8")?.into(),
        rmpv::Value::Binary(v) => json!(v),
        rmpv::Value::Array(v) => Value::Array(v.into_iter().map(to_json).collect::<Result<_>>()?),
        rmpv::Value::Map(v) => Value::Object(
            v.into_iter()
                .map(|(k, v)| {
                    Ok((
                        k.as_str()
                            .context("BSSCI map key must be text")?
                            .to_string(),
                        to_json(v)?,
                    ))
                })
                .collect::<Result<_>>()?,
        ),
        rmpv::Value::Ext(_, _) => anyhow::bail!("BSSCI MessagePack extensions are unsupported"),
    })
}

pub async fn write<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &Value,
    encoding: Encoding,
) -> Result<()> {
    let payload = match encoding {
        Encoding::Json => serde_json::to_vec(value)?,
        Encoding::MessagePack => rmp_serde::to_vec_named(value)?,
    };
    let size = u32::try_from(payload.len())?;
    writer.write_all(MAGIC).await?;
    writer.write_all(&size.to_le_bytes()).await?;
    writer.write_all(&payload).await?;
    writer.flush().await?;
    Ok(())
}

pub fn uint(value: &Value, name: &str) -> Result<u64> {
    value
        .get(name)
        .and_then(Value::as_u64)
        .with_context(|| format!("invalid or missing {name}"))
}
pub fn int(value: &Value, name: &str) -> Result<i64> {
    value
        .get(name)
        .and_then(Value::as_i64)
        .with_context(|| format!("invalid or missing {name}"))
}
pub fn boolean(value: &Value, name: &str) -> Result<bool> {
    value
        .get(name)
        .and_then(Value::as_bool)
        .with_context(|| format!("invalid or missing {name}"))
}
pub fn bytes(value: &Value, name: &str, size: Option<usize>) -> Result<Vec<u8>> {
    let values = value
        .get(name)
        .and_then(Value::as_array)
        .with_context(|| format!("invalid or missing {name}"))?;
    if let Some(size) = size {
        anyhow::ensure!(values.len() == size, "invalid {name} length");
    }
    values
        .iter()
        .map(|v| {
            u8::try_from(v.as_u64().context("BSSCI byte must be unsigned")?)
                .context("BSSCI byte exceeds 255")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn specification_derived_ping_frames() {
        // Synthetic fixtures derived from BSSCI rev1 sections 5.1 and 5.4.1,
        // not captured vendor traffic: exact 12-byte header + standard encodings.
        let json = b"MIOTYB01\x1b\0\0\0{\"command\":\"ping\",\"opId\":1}";
        let msgpack = b"MIOTYB01\x14\0\0\0\x82\xa7command\xa4ping\xa4opId\x01";
        for (frame, encoding) in [
            (json.as_slice(), Encoding::Json),
            (msgpack.as_slice(), Encoding::MessagePack),
        ] {
            let (value, detected) = read(&mut &frame[..], 1024).await.unwrap();
            assert_eq!(value, json!({"command":"ping", "opId":1}));
            assert_eq!(detected, encoding);
            let mut output = Vec::new();
            write(&mut output, &value, encoding).await.unwrap();
            assert_eq!(output, frame);
        }
    }
    #[tokio::test]
    async fn round_trip_encodings_and_full_range_eui() {
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            let input = json!({"command":"con", "opId":0, "bsEui":u64::MAX, "snBsUuid":[0,1,2]});
            let mut buffer = Vec::new();
            write(&mut buffer, &input, encoding).await.unwrap();
            assert_eq!(&buffer[..8], MAGIC);
            assert_eq!(
                u32::from_le_bytes(buffer[8..12].try_into().unwrap()) as usize,
                buffer.len() - 12
            );
            let (decoded, detected) = read(&mut buffer.as_slice(), 4096).await.unwrap();
            assert_eq!(input, decoded);
            assert_eq!(encoding, detected);
        }
    }
    #[tokio::test]
    async fn rejects_bad_headers_and_bounds_before_allocating() {
        let mut oversized = b"MIOTYB01".to_vec();
        oversized.extend(u32::MAX.to_le_bytes());
        assert!(read(&mut oversized.as_slice(), 1024).await.is_err());
        assert!(read(&mut &b"wrongmagic!!"[..], 1024).await.is_err());
    }

    fn frame(payload: &[u8]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend((payload.len() as u32).to_le_bytes());
        out.extend(payload);
        out
    }

    #[tokio::test]
    async fn rejects_malformed_frames_and_payloads() {
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("empty frame", frame(b"")),
            ("header only", MAGIC.to_vec()),
            ("truncated header", b"MIOTYB01\x05\0".to_vec()),
            (
                "truncated payload",
                frame(b"{\"command\":\"ping\"}")[..20].to_vec(),
            ),
            ("invalid JSON", frame(b"{\"command\":")),
            ("JSON array", frame(b"[1,2,3]")),
            ("JSON with trailing data", frame(b"{\"opId\":1} {}")),
            ("JSON top-level string", frame(b"\"ping\"")),
            ("MessagePack array", frame(&[0x91, 0x01])),
            ("MessagePack trailing bytes", frame(&[0x80, 0x00])),
            ("MessagePack integer key", frame(&[0x81, 0x01, 0x01])),
            (
                "MessagePack extension",
                frame(&[0x81, 0xa1, b'x', 0xd4, 0x01, 0x00]),
            ),
            (
                "MessagePack invalid UTF-8",
                frame(&[0x81, 0xa1, b'x', 0xa1, 0xff]),
            ),
            (
                "MessagePack truncated map",
                frame(&[0x82, 0xa1, b'x', 0x01]),
            ),
        ];
        for (name, input) in cases {
            assert!(
                read(&mut input.as_slice(), 1024).await.is_err(),
                "accepted {name}"
            );
        }
    }

    #[tokio::test]
    async fn deeply_nested_payloads_fail_without_exhausting_the_stack() {
        // Fits the default 1 MiB frame limit; must be rejected, not overflow the stack.
        for payload in [
            [b"{\"a\":".as_slice(), &[b'['; 100_000]].concat(),
            [&[0x81, 0xa1, b'a'][..], &[0x91; 100_000]].concat(),
        ] {
            assert!(
                read(&mut frame(&payload).as_slice(), 1024 * 1024)
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn field_helpers_reject_wrong_types_and_ranges() {
        let value = json!({
            "negative": -1, "float": 1.5, "text": "1", "flag": 1,
            "bytes": [1, 256], "signed": [-1], "short": [1, 2],
        });
        assert!(uint(&value, "negative").is_err());
        assert!(uint(&value, "float").is_err());
        assert!(int(&value, "text").is_err());
        assert!(int(&value, "missing").is_err());
        assert!(boolean(&value, "flag").is_err());
        assert!(bytes(&value, "bytes", None).is_err());
        assert!(bytes(&value, "signed", None).is_err());
        assert!(bytes(&value, "short", Some(16)).is_err());
        assert!(bytes(&value, "text", None).is_err());
        assert_eq!(bytes(&value, "short", Some(2)).unwrap(), vec![1, 2]);
    }

    // Seeded fuzzing of the frame parser (reproducible, no nightly toolchain needed):
    // random payloads, and bit flips / truncations / splices of valid JSON and
    // MessagePack frames must return Ok or Err and never panic; valid frames must
    // round-trip; and the field helpers must not panic on whatever was decoded.
    #[tokio::test]
    async fn fuzz_frames_never_panic() {
        use rand::{RngExt, SeedableRng, rngs::StdRng};

        let mut rng = StdRng::seed_from_u64(0x4d494f5459);
        let fields = [
            "command",
            "opId",
            "epEui",
            "bsEui",
            "packetCnt",
            "userData",
            "dlOpen",
        ];

        let check_fields = |v: &Value| {
            for f in fields {
                let _ = uint(v, f);
                let _ = int(v, f);
                let _ = boolean(v, f);
                let _ = bytes(v, f, None);
                let _ = bytes(v, f, Some(16));
            }
        };

        let mut seeds = Vec::new();
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            for value in [
                json!({"command":"ping","opId":1}),
                json!({"command":"ulData","opId":7,"epEui":u64::MAX,"packetCnt":12,
                       "userData":[1,2,3,255],"dlOpen":true,"rssi":-101.5,"snr":3.25,
                       "nested":{"a":[1,{"b":null}]}}),
                json!({"command":"con","opId":0,"bsEui":1,"snBsUuid":vec![0u8; 16],"bidi":false,
                       "vendor":"V\u{e9}ndor","neg":i64::MIN}),
            ] {
                let mut buf = Vec::new();
                write(&mut buf, &value, encoding).await.unwrap();
                let (decoded, detected) = read(&mut buf.as_slice(), 4096).await.unwrap();
                assert_eq!(value, decoded);
                assert_eq!(encoding, detected);
                seeds.push(buf);
            }
        }

        for i in 0..20_000u32 {
            let input: Vec<u8> = match i % 4 {
                // Random payload behind a valid header.
                0 => {
                    let len = rng.random_range(1..64usize);
                    let mut p: Vec<u8> = (0..len).map(|_| rng.random()).collect();
                    if rng.random_bool(0.5) {
                        // Bias towards the JSON / MessagePack map markers.
                        p[0] = if rng.random_bool(0.5) {
                            b'{'
                        } else {
                            0x80 | (p[0] & 0x0f)
                        };
                    }
                    frame(&p)
                }
                // Bit flips in a valid frame (header included).
                1 => {
                    let mut f = seeds[rng.random_range(0..seeds.len())].clone();
                    for _ in 0..rng.random_range(1..4) {
                        let pos = rng.random_range(0..f.len());
                        f[pos] ^= 1 << rng.random_range(0..8);
                    }
                    f
                }
                // Truncated valid frame.
                2 => {
                    let f = &seeds[rng.random_range(0..seeds.len())];
                    f[..rng.random_range(0..f.len())].to_vec()
                }
                // Payload of one frame spliced with random bytes, re-framed.
                _ => {
                    let f = &seeds[rng.random_range(0..seeds.len())];
                    let mut p = f[12..].to_vec();
                    let at = rng.random_range(0..p.len());
                    let extra: Vec<u8> =
                        (0..rng.random_range(1..8)).map(|_| rng.random()).collect();
                    p.splice(at..at, extra);
                    frame(&p)
                }
            };

            if let Ok((value, encoding)) = read(&mut input.as_slice(), 4096).await {
                assert!(value.is_object());
                check_fields(&value);
                // Whatever was accepted must be writable and read back identically.
                let mut out = Vec::new();
                write(&mut out, &value, encoding).await.unwrap();
                let (again, _) = read(&mut out.as_slice(), 1 << 20).await.unwrap();
                assert_eq!(value, again, "case {i}: {input:02x?}");
            }
        }
    }
}
