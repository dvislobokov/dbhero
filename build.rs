fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/app/windows.rc");
        println!("cargo:rerun-if-changed=assets/app/db-hero.ico");
        let version = [
            concat!("DBHERO_MAJOR=", env!("CARGO_PKG_VERSION_MAJOR")),
            concat!("DBHERO_MINOR=", env!("CARGO_PKG_VERSION_MINOR")),
            concat!("DBHERO_PATCH=", env!("CARGO_PKG_VERSION_PATCH")),
            concat!("DBHERO_VERSION=", env!("CARGO_PKG_VERSION")),
        ];
        embed_resource::compile("assets/app/windows.rc", &version[..])
            .manifest_required()
            .expect("Windows application resources");
    }
}
