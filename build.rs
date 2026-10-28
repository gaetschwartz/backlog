fn main() -> Result<(), std::env::VarError> {
    println!("cargo::rerun-if-changed=build.rs");
    println!(
        "cargo::rustc-env=BACKLOG_TARGET={}",
        std::env::var("TARGET")?
    );
    Ok(())
}
