// Embeds deck-agentw.manifest into the windowless exe, so that a registered
// sparse package (packaging/) gives it identity (needed to read notifications).
fn main() {
    let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("deck-agentw.manifest");
    println!("cargo:rerun-if-changed=deck-agentw.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=deck-agentw=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=deck-agentw=/MANIFESTINPUT:{}", manifest.display());
    }
}
