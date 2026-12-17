//! Reports which CPU instruction-set extensions this binary uses.
//!
//! `compiled` lists the extensions the compiler was allowed to use everywhere
//! (set with `-C target-cpu=...`). `detected` lists the extensions this CPU has;
//! the AES (`aes`), SHA-2 (`sha2`), rustls/ring and `memchr` crates select those
//! at runtime, so they use AES-NI, SHA-NI and AVX2 even in a baseline build.

macro_rules! features {
    ($check:ident; $($name:tt),* $(,)?) => {{
        let mut out: Vec<&'static str> = Vec::new();
        $(if $check!($name) { out.push($name); })*
        out
    }};
}

macro_rules! compiled {
    ($name:tt) => {
        cfg!(target_feature = $name)
    };
}

#[cfg(target_arch = "x86_64")]
macro_rules! detected {
    ($name:tt) => {
        std::arch::is_x86_feature_detected!($name)
    };
}

#[cfg(target_arch = "aarch64")]
macro_rules! detected {
    ($name:tt) => {
        std::arch::is_aarch64_feature_detected!($name)
    };
}

#[cfg(target_arch = "x86_64")]
fn lists() -> (Vec<&'static str>, Vec<&'static str>) {
    (
        features!(compiled; "sse4.2", "popcnt", "avx", "avx2", "fma", "bmi2", "aes", "sha", "vaes", "avx512f", "avx512bw", "avx512vl"),
        features!(detected; "sse4.2", "popcnt", "avx", "avx2", "fma", "bmi2", "aes", "pclmulqdq", "sha", "vaes", "vpclmulqdq", "avx512f", "avx512bw", "avx512vl"),
    )
}

#[cfg(target_arch = "aarch64")]
fn lists() -> (Vec<&'static str>, Vec<&'static str>) {
    (
        features!(compiled; "neon", "aes", "sha2", "crc", "lse", "sve"),
        features!(detected; "neon", "aes", "pmull", "sha2", "sha3", "crc", "lse", "sve", "sve2"),
    )
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn lists() -> (Vec<&'static str>, Vec<&'static str>) {
    (features!(compiled; "neon", "vfp3", "thumb2"), Vec::new())
}

/// Logs the compile-time and runtime CPU features once at startup.
pub fn log_features() {
    let (compiled, detected) = lists();
    tracing::info!(
        arch = std::env::consts::ARCH,
        compiled = compiled.join(","),
        detected = detected.join(","),
        "CPU instruction-set extensions"
    );
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn compiled_features_are_detected() {
        // Anything the binary was compiled for must also be present at runtime.
        let (compiled, detected) = lists();
        if detected.is_empty() {
            return;
        }
        for f in compiled {
            assert!(detected.contains(&f), "{f} compiled in but not detected");
        }
    }
}
