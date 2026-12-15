fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_LAB_HTTPS").is_some() {
        let dir = std::path::Path::new("../build/lab-tls")
            .canonicalize()
            .expect("run scripts/build-lab-tls.sh first");
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static=labtls");
        println!("cargo:rerun-if-changed={}/liblabtls.a", dir.display());
        println!("cargo:rustc-env=LAB_TLS_DIR={}", dir.display());
    }
}
