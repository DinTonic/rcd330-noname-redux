//! 1. For the radio (ARM targets): builds OpenSSL's ARMv7 assembly for the screen re-wrap (ChaCha20 and
//!    Poly1305 with NEON, AES-128-CTR bit-sliced with NEON) from the Perl sources in asm/openssl (OpenSSL 3.5.10,
//!    Apache-2.0, copied unchanged; THIRD-PARTY.md) and links the objects. Needs perl and the cross compiler (the
//!    `rcd330-build` image has both). WCP_NO_ASM=1 leaves it out (portable RustCrypto code only).
//! 2. Links the audio codec libraries when the `codecs` feature is on (docs/translator.md). Nothing
//!    happens without the feature. The libraries come from `scripts/build-all.sh codecs` (host half: WCP_CARGO_TEST=1): build/codecs/arm/lib for the
//! radio (armv7 musl), build/codecs/host/lib for everything else (the build machine's tests); WCP_CODECS_DIR overrides.
fn main() {
    println!("cargo::rustc-check-cfg=cfg(wcp_arm_asm)");
    arm_asm();
    codecs();
}

/// The compiler for the assembly: WCP_ASM_CC, else the target's linker (musl-gcc wrapper in our builds), else the
/// cross gcc.
fn asm_cc(target: &str) -> String {
    let t = target.to_uppercase().replace('-', "_");
    for v in ["WCP_ASM_CC".to_string(), format!("CC_{}", target.replace('-', "_")), format!("CARGO_TARGET_{t}_LINKER")] {
        println!("cargo:rerun-if-env-changed={v}");
        if let Ok(c) = std::env::var(&v) {
            if !c.is_empty() {
                return c;
            }
        }
    }
    "arm-linux-gnueabi-gcc".into()
}

fn arm_asm() {
    println!("cargo:rerun-if-env-changed=WCP_NO_ASM");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.starts_with("arm") || std::env::var_os("WCP_NO_ASM").is_some() {
        return;
    }
    let man = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let src = format!("{man}/asm/openssl");
    let out = std::env::var("OUT_DIR").unwrap();
    println!("cargo:rerun-if-changed={src}");
    println!("cargo:rerun-if-changed={man}/asm/wcp_armcrypto.c");
    let cc = asm_cc(&target);
    let run = |c: &mut std::process::Command, what: &str| {
        let st = c.status().unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(st.success(), "{what} failed ({st})");
    };
    let flags = ["-c", "-marm", "-march=armv7-a", "-mfloat-abi=soft", "-O2", "-fPIC"];
    for name in ["chacha-armv4", "poly1305-armv4", "aes-armv4", "bsaes-armv7"] {
        let s = format!("{out}/{name}.S");
        let o = format!("{out}/{name}.o");
        run(std::process::Command::new("perl").args([format!("{src}/{name}.pl"), "linux32".into(), s.clone()]), &format!("perl {name}.pl"));
        run(std::process::Command::new(&cc).args(flags).arg(format!("-I{src}")).args([&s, "-o", &o]), &format!("{cc} {name}.S"));
        println!("cargo:rustc-link-arg={o}");
    }
    let o = format!("{out}/wcp_armcrypto.o");
    run(std::process::Command::new(&cc).args(flags).args([&format!("{man}/asm/wcp_armcrypto.c"), "-o", &o]), "wcp_armcrypto.c");
    println!("cargo:rustc-link-arg={o}");
    println!("cargo:rustc-cfg=wcp_arm_asm");
}

fn codecs() {
    println!("cargo:rerun-if-env-changed=WCP_CODECS_DIR");
    if std::env::var_os("CARGO_FEATURE_CODECS").is_none() {
        return;
    }
    let target = std::env::var("TARGET").unwrap_or_default();
    let dir = std::env::var("WCP_CODECS_DIR").unwrap_or_else(|_| {
        let which = if target.starts_with("arm") { "arm" } else { "host" };
        format!("{}/../../build/codecs/{which}/lib", std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default())
    });
    for lib in ["wcpcodec", "avcodec", "avutil", "opus"] {
        let f = format!("{dir}/lib{lib}.a");
        if !std::path::Path::new(&f).exists() {
            panic!("feature `codecs`: {f} is missing; run `WCP_CARGO_TEST=1 scripts/build-all.sh codecs` first (or set WCP_CODECS_DIR)");
        }
        println!("cargo:rerun-if-changed={f}");
    }
    println!("cargo:rustc-link-search=native={dir}");
    for lib in ["wcpcodec", "avcodec", "avutil", "opus"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    if !target.contains("musl") {
        println!("cargo:rustc-link-lib=m");
    }
}
