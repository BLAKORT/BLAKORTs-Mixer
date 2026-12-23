fn main() {
    let built_in = std::env::var("CARGO_CFG_TARGET_FEATURE").is_ok_and(|f| f.split(',').any(|f| f == "crt-static"));
    assert!(built_in, "build in the rust folder, where .cargo/config.toml is: else the program does not start on every PC");
    winresource::WindowsResource::new().set_icon("app.ico").compile().expect("the Windows resource compiler comes with the MSVC build tools");
}
