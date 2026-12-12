fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/KeyWeft.ico");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        winresource::WindowsResource::new()
            .set_icon("assets/KeyWeft.ico")
            .compile()?;
    }
    Ok(())
}
