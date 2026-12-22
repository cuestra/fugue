fn main() -> std::process::ExitCode {
    eprintln!("fugue-host is a library; use `fugue` for the built-in command host");
    std::process::ExitCode::from(2)
}
