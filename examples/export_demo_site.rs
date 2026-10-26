//! Regenerate the standalone browser page from the same synthetic replay as the TUI.
use std::path::Path;

use context_yield::demo::web;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let check = match args.as_slice() {
        [] => false,
        [flag] if flag == "--check" => true,
        _ => return Err("usage: export_demo_site [--check]".into()),
    };
    let prototype = include_str!("../assets/demo/prototype.html");
    let css = prototype
        .split_once("<style>")
        .and_then(|(_, rest)| rest.split_once("</style>"))
        .map(|(css, _)| css)
        .ok_or("prototype style block missing")?;
    let template = include_str!("../assets/demo/template.html");
    if template.matches("__APPROVED_STYLES__").count() != 1 {
        return Err("template style slot missing or duplicated".into());
    }
    let template = template.replacen("__APPROVED_STYLES__", css, 1);
    let html = web::render(&template, &web::data(42)?)?;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/index.html");
    if check {
        if std::fs::read_to_string(&path)? != html {
            return Err("browser demo is stale; regenerate it".into());
        }
        println!("Browser demo matches its nine calculated synthetic cases.");
    } else {
        std::fs::write(path, html)?;
        println!("Generated assets/demo/index.html (synthetic data only).");
    }
    Ok(())
}
