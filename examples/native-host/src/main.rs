fn main() -> std::process::ExitCode {
    fugue_host::Host::new()
        .with_module(fugue_semver_native::module())
        .run(std::env::args().skip(1))
}
