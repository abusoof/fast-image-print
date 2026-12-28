fn main() {
    #[cfg(feature = "ui")]
    window();
}

#[cfg(feature = "ui")]
fn window() {
    // The tests and `examples/drive.rs` find buttons by their names, which are only kept on request.
    let how = slint_build::CompilerConfiguration::new().with_edition((1, 19)).with_style("fluent".into()).with_debug_info(cfg!(feature = "drive"));
    slint_build::compile_with_config("ui/app.slint", how).unwrap();
    // The icon, the version and what the program needs from Windows.
    for file in ["app.rc", "app.manifest", "icon/app.ico"] {
        println!("cargo:rerun-if-changed=assets/{file}");
    }
    embed_resource::compile_for("assets/app.rc", ["fast-image-print"], embed_resource::NONE).manifest_required().unwrap();
}
