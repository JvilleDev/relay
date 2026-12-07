fn main() {
    println!("cargo:rerun-if-changed=assets/relay.rc");
    println!("cargo:rerun-if-changed=assets/relay.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/relay.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("could not embed the Windows icon");
    }
}
