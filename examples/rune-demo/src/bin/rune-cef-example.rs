//! Standalone Rune desktop browser example & full verification suite.
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
#[path = "../cef_example/mod.rs"]
mod cef_example;

fn main() {
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    {
        use cef_example::model::{ExampleConfig, STANDALONE_USAGE};
        let raw_args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        if raw_args.len() == 1 && raw_args[0] == "--help" {
            println!("{STANDALONE_USAGE}");
            std::process::exit(0);
        }
        let app_args = rune::extra_args().iter().map(std::ffi::OsString::from);
        std::process::exit(match ExampleConfig::parse_standalone_args(app_args) {
            Ok(Some(config)) => cef_example::run(config),
            Ok(None) => {
                println!("{STANDALONE_USAGE}");
                0
            }
            Err(err) => {
                eprintln!("{err}\n{STANDALONE_USAGE}");
                2
            }
        });
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    {
        eprintln!("rune-cef-example requires Windows x64 MSVC");
        std::process::exit(2);
    }
}
