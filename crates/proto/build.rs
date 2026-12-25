use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=../../proto/game.proto");
    // protox is a protobuf compiler in Rust, so builds do not need `protoc` installed.
    let files = protox::compile(["game.proto"], ["../../proto"])?;
    prost_build::Config::new()
        // They hold secrets, which must not get into any output.
        .skip_debug(["game.Hello", "game.Welcome"])
        .compile_fds(files)?;
    Ok(())
}
