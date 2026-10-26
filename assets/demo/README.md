# Interactive browser demo

Open `index.html` in a browser to explore nine synthetic cases, including
improvement, regression, checker errors, unsupported coverage and cancellation.
Use the example buttons or the additional-case menu, then play, pause or step
through the selected replay. No login, network connection or installed
context-yield binary is needed.

All observations are scripted. Comparisons are calculated by the terminal
demo's Rust replay and statistics code, but no assistant or checker runs.
These examples do not measure whether real context files help and do not
qualify any test pack. They are not screenshots of a running terminal.

`prototype.html` preserves the original illustrative design with its five
hand-scripted states. It remains available for comparison or a return to that
version. Its displayed values are also synthetic.

## Updating the page

- Edit `template.html` for the page structure and browser controls.
- Edit `src/demo/web.rs` for calculated replay data and JSON embedding.
- The generator reuses the original CSS from `prototype.html`; preserve the
  prototype as the fallback and add style overrides in the template.
- Do not edit the generated `index.html` directly.

From the repository root, regenerate the page with the existing dependencies:

```sh
cargo run --locked --offline --example export_demo_site
```

Check that the committed page matches the template and synthetic data:

```sh
cargo run --locked --offline --example export_demo_site -- --check
```

Generation uses seed 42. The page embeds the calculated frames as JSON;
JavaScript selects and displays frames without implementing verdict rules.
The offline commands require the project dependencies to be cached already.

## Hosting and follow-up

The files can be served as a static site, including through GitHub Pages.
Pages has not been configured or published as part of this change. GitHub's
repository file viewer displays HTML source rather than running the demo.

When the product UI and behavior settle, update the browser demo to match.
Keep synthetic examples labeled and authentic terminal captures separate.
This follow-up is also tracked in the Superpowers project planning notes.
