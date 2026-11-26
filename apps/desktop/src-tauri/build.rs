fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // Library unit-test binaries do not receive tauri-build's Common Controls v6
        // manifest; delay-loading comctl32.dll prevents STATUS_ENTRYPOINT_NOT_FOUND
        // (0xc0000139) on TaskDialogIndirect at test harness startup.
        println!("cargo:rustc-link-lib=delayimp");
        println!("cargo:rustc-link-arg=/DELAYLOAD:comctl32.dll");
    }
    tauri_build::build()
}
