fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/app/windows.rc");
        println!("cargo:rerun-if-changed=assets/app/db-hero.ico");
        embed_resource::compile("assets/app/windows.rc", embed_resource::NONE)
            .manifest_required()
            .expect("Windows application icon");
    }
}
