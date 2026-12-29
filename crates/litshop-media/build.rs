fn main() {
    if let Err(error) =
        litshop_native_runtime_build::cargo_provision(litshop_native_runtime_build::Runtime::Mpv)
    {
        panic!("Native runtime provisioning failed: {error:#}");
    }
}
