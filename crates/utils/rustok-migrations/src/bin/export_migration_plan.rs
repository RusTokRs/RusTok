#![allow(clippy::print_stdout)]

use rustok_migrations::InstallationSchema;
use std::env;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let (output, schema) = parse_arguments()?;
    let plan = schema.inventory()?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(
        &output,
        rustok_migrations::execution::restored_inventory_json(&plan)?,
    )?;
    println!("exported migration plan to {}", output.display());
    Ok(())
}

fn parse_arguments() -> Result<(PathBuf, InstallationSchema), Box<dyn Error>> {
    let mut arguments = env::args().skip(1);
    let mut output = PathBuf::from("target/migration-plan.json");
    let mut schema = InstallationSchema::Standard;

    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--output" => {
                output = PathBuf::from(arguments.next().ok_or("--output requires a file path")?);
            }
            "--schema" => {
                if arguments.next().as_deref() != Some("iggy") {
                    return Err("--schema requires iggy".into());
                }
                schema = InstallationSchema::Iggy;
            }
            "--help" | "-h" => {
                println!("Usage: export-migration-plan [--output FILE] [--schema iggy]");
                std::process::exit(0);
            }
            unknown => return Err(format!("unknown argument: {unknown}").into()),
        }
    }

    Ok((output, schema))
}
