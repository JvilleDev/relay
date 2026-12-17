fn main() {
    println!("cargo:rerun-if-changed=assets/relay.rc");
    println!("cargo:rerun-if-changed=assets/relay.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = env!("CARGO_PKG_VERSION").replace('.', ",");
        embed_resource::compile("assets/relay.rc", [format!("RELAY_VERSION={version},0")])
            .manifest_optional()
            .expect("could not embed the Windows icon");
    }
}
