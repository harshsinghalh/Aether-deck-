#![forbid(unsafe_code, unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Build-only interoperability vector. Feed output to PcProfileTestKt.
#[path = "../src/importer.rs"]
mod importer;
use std::io::{self, Write};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let export = br#"{"ControlSchemes":[{"Name":"Cross-platform","GameControls":[
        {"$type":"Dpad, BlueStacks","X":20,"Y":75,"Key":"WASD"},
        {"$type":"TapSpot, BlueStacks","X":85,"Y":60,"Key":"Space"},
        {"$type":"Repeat","X":20,"Y":75,"Key":"E"}]}]}"#;
    let scheme = importer::parse(export, "com.dts.freefireth")?
        .pop()
        .ok_or("Missing scheme")?;
    if scheme.name != "Cross-platform" || scheme.skipped != 1 {
        return Err("Incorrect import".into());
    }
    io::stdout().write_all(&scheme.profile.encode()?)?;
    Ok(())
}
