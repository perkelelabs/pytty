//! `pytty-web-bindgen <input.wasm> <output folder>` writes the JavaScript of the renderer, and
//! `pytty-web-bindgen pack <folder>` finishes the folder of the page.

mod pack;

use std::path::Path;
use std::process::ExitCode;

use wasm_bindgen_cli_support::Bindgen;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, folder] = args.as_slice() else {
        eprintln!("pytty-web-bindgen <input.wasm> <output folder>");
        return ExitCode::from(2);
    };
    if input == "pack" {
        return match pack::pack(Path::new(folder)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{folder}: {err}");
                ExitCode::FAILURE
            }
        };
    }
    let mut bindgen = Bindgen::new();
    let made = bindgen.input_path(input).typescript(false).web(true);
    match made.and_then(|bindgen| bindgen.generate(folder)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{input}: {err:?}");
            ExitCode::FAILURE
        }
    }
}
