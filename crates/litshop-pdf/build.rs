fn main() {
    if let Err(error) =
        litshop_native_runtime_build::cargo_provision(litshop_native_runtime_build::Runtime::Pdfium)
    {
        panic!("Native runtime provisioning failed: {error:#}");
    }
}
