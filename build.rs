// The vector executable alone needs llama.cpp. Never fetch a model at build time.
use std::{env, path::PathBuf, process::Command};
fn main() {
    for (name, default) in [
        ("ROCA_BUILD_COMMIT", "none"),
        ("ROCA_BUILD_DATE", "unknown"),
    ] {
        println!("cargo:rerun-if-env-changed={name}");
        println!(
            "cargo:rustc-env={name}={}",
            env::var(name).unwrap_or_else(|_| default.into())
        );
    }

    if env::var_os("CARGO_FEATURE_VECTOR").is_none()
        || env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows"
    {
        return;
    }
    println!("cargo:rerun-if-env-changed=ROCA_LLAMA_DIR");
    println!("cargo:rerun-if-changed=native");
    println!("cargo:rerun-if-env-changed=ROCA_GGML_NATIVE");
    let src =
        PathBuf::from(env::var_os("ROCA_LLAMA_DIR").unwrap_or_else(|| ".scratch/llama.cpp".into()));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    assert!(
        Command::new("sh")
            .arg("native/build.sh")
            .arg(&src)
            .arg(&out)
            .status()
            .unwrap()
            .success(),
        "prepare the pinned llama.cpp source with scripts/prepare-llama"
    );
    let build = out.join("llama");
    let link = |arg: &str| println!("cargo:rustc-link-arg-bin=roca-vector={arg}");
    link(out.join("wrapper.o").to_str().unwrap());
    for lib in [
        "src/libllama.a",
        "ggml/src/libggml.a",
        "ggml/src/libggml-cpu.a",
    ] {
        link(build.join(lib).to_str().unwrap());
    }
    let apple = env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos";
    if apple {
        for name in ["blas", "metal"] {
            link(
                build
                    .join(format!("ggml/src/ggml-{name}/libggml-{name}.a"))
                    .to_str()
                    .unwrap(),
            );
        }
    }
    link(build.join("ggml/src/libggml-base.a").to_str().unwrap());
    if apple {
        for framework in ["Accelerate", "Foundation", "Metal", "MetalKit"] {
            link("-framework");
            link(framework);
        }
        link("-lc++");
    } else {
        for arg in ["-lstdc++", "-lpthread", "-ldl"] {
            link(arg);
        }
    }
    link("-lm");
    // GCC emits out-of-line atomic helpers on AArch64. Resolve them after
    // the static ggml archives, even when rustc links with -nodefaultlibs.
    if !apple && env::var("CARGO_CFG_TARGET_ARCH").unwrap() == "aarch64" {
        link("-lgcc");
    }
}
