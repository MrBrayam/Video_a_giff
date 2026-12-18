mod cli;
mod converter;
mod gui;

use anyhow::Result;
use clap::Parser;
use cli::CliArgs;

fn main() -> Result<()> {
    let args = CliArgs::parse();

    if args.gui || args.input.is_none() {
        gui::run_gui(args.input)
    } else {
        cli::run_cli(args)
    }
}
